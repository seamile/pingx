use super::{
    AbortOnDrop, ProbePacket, ProbeRequest, ProbeSender, Reply, ReplyKind, TraceProtocol,
    TraceSocket, direct_probe_ttl, prepare_probe, reply_rtt, spawn_receiver, trace_ident,
};
use crate::session::PingStats;
use crate::tui::{TuiEvent, TuiTraceHop, TuiTraceLiveEndpoint, TuiTraceLiveHop, TuiTraceNode};
use anyhow::{Context, Result};
use socket2::Socket;
use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const UPDATE_INTERVAL: Duration = Duration::from_millis(100);
const MAX_NODES_PER_HOP: usize = 8;
const MAX_TERMINAL_MISSES: u8 = 3;
static ICMP_IDENT_OFFSET: AtomicU16 = AtomicU16::new(1);

#[derive(Clone, Copy)]
struct Observation {
    ip: IpAddr,
    rtt: Duration,
    sequence: u64,
}

struct Hop {
    stats: PingStats,
    nodes: Vec<Observation>,
    latest_result: u64,
    dirty: bool,
    unreachable: Option<u8>,
}

impl Hop {
    fn new(target: IpAddr) -> Self {
        Self {
            stats: PingStats::new(String::new(), target),
            nodes: Vec::new(),
            latest_result: 0,
            dirty: false,
            unreachable: None,
        }
    }

    fn record(&mut self, observation: Observation) {
        if let Some(node) = self.nodes.iter_mut().find(|node| node.ip == observation.ip) {
            if observation.sequence > node.sequence {
                *node = observation;
            }
            return;
        }
        if self.nodes.len() == MAX_NODES_PER_HOP {
            let oldest = self
                .nodes
                .iter()
                .enumerate()
                .min_by_key(|(_, node)| node.sequence)
                .map(|(index, _)| index)
                .expect("full hop has observed nodes");
            if observation.sequence < self.nodes[oldest].sequence {
                return;
            }
            self.nodes.remove(oldest);
        }
        self.nodes.push(observation);
    }

    fn snapshot(&self, ttl: u8, terminal: Option<u8>, target: IpAddr) -> TuiTraceLiveHop {
        let mut recent: Vec<_> = self.nodes.iter().collect();
        recent.sort_unstable_by_key(|node| std::cmp::Reverse(node.sequence));
        TuiTraceLiveHop {
            hop: TuiTraceHop {
                ttl,
                nodes: self
                    .nodes
                    .iter()
                    .map(|node| trace_node(node, terminal == Some(ttl) && node.ip == target))
                    .collect(),
            },
            stats: self.stats.tui_stats(),
            settled: self.stats.settled(),
            node_recency: recent.iter().map(|node| node.ip.to_string()).collect(),
        }
    }
}

fn trace_node(observation: &Observation, destination: bool) -> TuiTraceNode {
    TuiTraceNode {
        ip: observation.ip.to_string(),
        rtt_ms: observation.rtt.as_secs_f64() * 1000.0,
        location: None,
        latitude: None,
        longitude: None,
        country: None,
        destination,
    }
}

struct LiveState {
    target: IpAddr,
    hops: Vec<Hop>,
    direct: Hop,
    sent_hops: u8,
    terminal: Option<u8>,
    terminal_misses: u8,
    terminal_confirmation: u64,
    send_error: Option<io::ErrorKind>,
    dirty: bool,
}

impl LiveState {
    fn new(target: IpAddr, max_hops: u8) -> Self {
        Self {
            target,
            hops: (0..max_hops).map(|_| Hop::new(target)).collect(),
            direct: Hop::new(target),
            sent_hops: 0,
            terminal: None,
            terminal_misses: 0,
            terminal_confirmation: 0,
            send_error: None,
            dirty: false,
        }
    }

    fn hop_mut(&mut self, ttl: Option<u8>) -> &mut Hop {
        match ttl {
            Some(ttl) => &mut self.hops[usize::from(ttl - 1)],
            None => &mut self.direct,
        }
    }

    fn sent(&mut self, ttl: Option<u8>, sequence: u64) {
        self.send_error = None;
        if let Some(ttl) = ttl {
            self.sent_hops = self.sent_hops.max(ttl);
        }
        let hop = self.hop_mut(ttl);
        hop.stats.record_sent(sequence);
        hop.dirty = true;
        self.dirty = true;
    }

    fn settle(&mut self, probe: &Pending, reply: Option<Reply>) {
        let destination =
            reply.is_some_and(|reply| reply.kind == ReplyKind::Reached && reply.ip == self.target);
        let sample = reply.filter(|reply| match probe.ttl {
            Some(_) => reply.kind != ReplyKind::Reached || destination,
            None => destination,
        });
        let rtt = sample.map(|reply| reply_rtt(probe.started, reply));
        let hop = self.hop_mut(probe.ttl);
        if !hop.stats.record_trace_result(probe.sequence, rtt) {
            return;
        }
        hop.dirty = true;
        let latest = probe.sequence > hop.latest_result;
        if latest {
            hop.latest_result = probe.sequence;
            hop.unreachable = reply.and_then(|reply| match reply.kind {
                ReplyKind::Unreachable(code) => Some(code),
                _ => None,
            });
        }
        if let Some((reply, rtt)) = sample.zip(rtt) {
            hop.record(Observation {
                ip: reply.ip,
                rtt,
                sequence: probe.sequence,
            });
        }
        self.dirty = true;
        let Some(ttl) = probe.ttl else { return };
        if destination && latest && self.terminal.is_none_or(|terminal| ttl <= terminal) {
            self.set_terminal(Some(ttl));
            self.terminal_misses = 0;
            self.terminal_confirmation = probe.sequence;
            self.direct.nodes.clear();
        } else if !destination {
            self.miss_terminal(ttl, probe.sequence);
        }
    }

    fn miss_terminal(&mut self, ttl: u8, sequence: u64) {
        if self.terminal == Some(ttl) && sequence > self.terminal_confirmation {
            self.terminal_misses += 1;
            if self.terminal_misses == MAX_TERMINAL_MISSES {
                self.set_terminal(None);
                self.terminal_misses = 0;
                self.dirty = true;
            }
        }
    }

    fn set_terminal(&mut self, terminal: Option<u8>) {
        if self.terminal == terminal {
            return;
        }
        for ttl in [self.terminal, terminal].into_iter().flatten() {
            self.hop_mut(Some(ttl)).dirty = true;
        }
        self.terminal = terminal;
    }

    fn snapshot(&mut self) -> TuiEvent {
        self.dirty = false;
        let hops = self
            .hops
            .iter_mut()
            .enumerate()
            .filter_map(|(index, hop)| {
                std::mem::take(&mut hop.dirty)
                    .then(|| hop.snapshot((index + 1) as u8, self.terminal, self.target))
            })
            .collect();
        let endpoint = if self.terminal.is_none() {
            self.direct.nodes.first().map(|node| TuiTraceLiveEndpoint {
                node: trace_node(node, true),
                stats: self.direct.stats.tui_stats(),
                settled: self.direct.stats.settled(),
            })
        } else {
            None
        };
        let settled_hops = self
            .hops
            .iter()
            .take_while(|hop| hop.stats.settled() > 0)
            .count() as u8;
        let status = if self.terminal.is_some() {
            "Reached".into()
        } else if let Some(code) = self.hops.iter().find_map(|hop| hop.unreachable) {
            format!("Unreachable (ICMP {code})")
        } else if let Some(error) = self.send_error {
            error.to_string()
        } else if settled_hops == self.hops.len() as u8 {
            "Target not reached".into()
        } else {
            "Probing".into()
        };
        TuiEvent::TraceLiveUpdate {
            hops,
            sent_hops: self.sent_hops,
            settled_hops,
            terminal_hop: self.terminal,
            endpoint,
            status,
        }
    }
}

struct Pending {
    ttl: Option<u8>,
    sequence: u64,
    tcp_sequence: Option<u32>,
    started: Instant,
    deadline: Instant,
    _reservation: Option<Socket>,
}

impl Pending {
    fn matches(&self, reply: Reply) -> bool {
        reply.tcp_sequence == self.tcp_sequence
            && (self.started..=self.deadline).contains(&reply.received_at)
    }
}

struct LiveTransport {
    _receiver: AbortOnDrop<()>,
    socket: Arc<TraceSocket>,
    replies: mpsc::Receiver<Reply>,
    ident: u16,
    next_wire: u32,
    last_wire: u32,
}

impl LiveTransport {
    fn open(request: &ProbeRequest) -> Result<Self> {
        let socket = Arc::new(TraceSocket::new_with_udp_binding(
            request.local,
            request.target,
            request.protocol,
            request.base_port,
            true,
        )?);
        let ident = trace_ident().wrapping_add(ICMP_IDENT_OFFSET.fetch_add(1, Ordering::Relaxed));
        let (tx, replies) = mpsc::channel(256);
        let receiver = spawn_receiver(
            socket.clone(),
            request.target,
            None,
            None,
            socket.udp_source_port,
            ident,
            tx,
        );
        let last_wire = match request.protocol {
            TraceProtocol::Udp => u32::from(u16::MAX - request.base_port) + 1,
            _ => u32::from(u16::MAX),
        };
        Ok(Self {
            _receiver: AbortOnDrop(receiver),
            socket,
            replies,
            ident,
            next_wire: 1,
            last_wire,
        })
    }

    fn exhausted(&self, protocol: TraceProtocol) -> bool {
        protocol != TraceProtocol::Tcp && self.next_wire > self.last_wire
    }

    async fn send(
        &mut self,
        request: &ProbeRequest,
        ttl: Option<u8>,
        sequence: u64,
    ) -> Result<(u16, Pending)> {
        let wire_sequence = self.next_wire as u16;
        let (token, mut packet, reservation) = prepare_probe(
            request.target,
            request.local,
            self.ident,
            request.tcp_seed,
            request.protocol,
            wire_sequence,
            request.base_port,
            request.payload_size,
            None,
        )?;
        let tcp_sequence = match &mut packet {
            ProbePacket::Tcp(_, _, tcp_sequence) => Some(*tcp_sequence),
            _ => {
                self.next_wire += 1;
                None
            }
        };
        let started = Instant::now();
        let direct_ttl = || direct_probe_ttl(request.max_hops).expect("direct slot is valid");
        self.socket
            .send_probe(packet, request.target, ttl.unwrap_or_else(direct_ttl))
            .await
            .context("send traceroute probe")?;
        let deadline = started
            .checked_add(request.timeout)
            .context("traceroute timeout is too large")?;
        Ok((
            token,
            Pending {
                ttl,
                sequence,
                tcp_sequence,
                started,
                deadline,
                _reservation: reservation,
            },
        ))
    }
}

struct Sweep {
    next: u16,
    limit: u8,
    direct: bool,
    interval: Duration,
}

impl Sweep {
    fn new(limit: u8, direct: bool, interval: Duration) -> Self {
        Self {
            next: 1,
            limit,
            direct,
            interval,
        }
    }

    fn step(&mut self) -> Option<Option<u8>> {
        let ttl = self.next;
        self.next += 1;
        if ttl <= u16::from(self.limit) {
            Some(Some(ttl as u8))
        } else if self.direct && ttl == u16::from(self.limit) + 1 {
            Some(None)
        } else {
            None
        }
    }

    fn spacing(&self) -> Duration {
        (self.interval / (u32::from(self.limit) + u32::from(self.direct)))
            .max(Duration::from_nanos(1))
    }
}

async fn handle_reply(
    request: &ProbeRequest,
    transport: &LiveTransport,
    pending: &mut HashMap<u16, Pending>,
    state: &mut LiveState,
    reply: Reply,
) {
    let token = if request.protocol == TraceProtocol::Icmp {
        reply.sequence
    } else {
        reply.token
    };
    if !pending
        .get(&token)
        .is_some_and(|probe| probe.matches(reply))
    {
        return;
    }
    let probe = pending.remove(&token).expect("matching probe is pending");
    state.settle(&probe, Some(reply));
    if let Some(ack) = reply.tcp_reset_ack {
        let _ = transport
            .socket
            .send_tcp_reset(request.target, token, request.base_port, ack)
            .await;
    }
}

pub(super) async fn run_live_trace(
    request: ProbeRequest,
    updates: &mpsc::Sender<TuiEvent>,
    interval: Duration,
) -> Result<()> {
    let mut transport = LiveTransport::open(&request)?;
    let mut state = LiveState::new(request.target, request.max_hops);
    let mut pending = HashMap::<u16, Pending>::new();
    let mut sequence = 0;
    let mut next_update = Instant::now();
    let direct_available =
        request.enable_direct_probe && direct_probe_ttl(request.max_hops).is_some();
    let mut sweep = Sweep::new(request.max_hops, direct_available, interval);
    let mut send_spacing = sweep.spacing();
    let mut send_timer = tokio::time::interval(send_spacing);
    send_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        while let Ok(reply) = transport.replies.try_recv() {
            handle_reply(&request, &transport, &mut pending, &mut state, reply).await;
        }
        let now = Instant::now();
        pending.retain(|_, probe| {
            if now < probe.deadline {
                return true;
            }
            state.settle(probe, None);
            false
        });
        if state.dirty && now >= next_update {
            if updates.send(state.snapshot()).await.is_err() {
                return Ok(());
            }
            next_update = Instant::now() + UPDATE_INTERVAL;
        }
        let wake = pending.values().map(|probe| probe.deadline).min();
        let wake = if state.dirty {
            Some(wake.map_or(next_update, |wake| wake.min(next_update)))
        } else {
            wake
        };
        tokio::select! {
            reply = transport.replies.recv() => {
                let reply = reply.context("traceroute receiver stopped")?;
                handle_reply(&request, &transport, &mut pending, &mut state, reply).await;
            }
            _ = async {
                if let Some(wake) = wake {
                    tokio::time::sleep_until(wake.into()).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = send_timer.tick() => {
                if transport.exhausted(request.protocol) && pending.is_empty() {
                    // Open the new UDP socket before releasing the old one so its source port differs.
                    transport = LiveTransport::open(&request)?;
                }
                if !transport.exhausted(request.protocol) {
                    let slot = match sweep.step() {
                        Some(Some(ttl)) if state.terminal.is_none_or(|limit| ttl <= limit) => {
                            Some(Some(ttl))
                        }
                        Some(None)
                            if state.terminal.is_none()
                                && !state.hops.iter().any(|hop| hop.unreachable.is_some()) =>
                        {
                            Some(None)
                        }
                        _ => {
                            let limit = state.terminal.unwrap_or(request.max_hops);
                            sweep = Sweep::new(
                                limit,
                                direct_available && state.terminal.is_none(),
                                interval,
                            );
                            sweep.step()
                        }
                    };
                    if let Some(ttl) = slot {
                        sequence += 1;
                        match transport.send(&request, ttl, sequence).await {
                            Ok((token, probe)) => {
                                state.sent(ttl, sequence);
                                debug_assert!(!pending.contains_key(&token));
                                pending.insert(token, probe);
                            }
                            Err(error) => {
                                let Some(kind) = error
                                    .downcast_ref::<io::Error>()
                                    .map(io::Error::kind)
                                    .filter(|kind| {
                                        matches!(
                                            kind,
                                            io::ErrorKind::HostUnreachable
                                                | io::ErrorKind::NetworkUnreachable
                                                | io::ErrorKind::ConnectionRefused
                                                | io::ErrorKind::ConnectionReset
                                        )
                                    })
                                else {
                                    return Err(error);
                                };
                                state.dirty |= state.send_error != Some(kind);
                                state.send_error = Some(kind);
                                if let Some(ttl) = ttl {
                                    state.miss_terminal(ttl, sequence);
                                }
                            }
                        }
                    }
                }
                let spacing = sweep.spacing();
                if spacing != send_spacing {
                    send_spacing = spacing;
                    send_timer = tokio::time::interval_at(
                        tokio::time::Instant::now() + spacing,
                        spacing,
                    );
                    send_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(ttl: Option<u8>, sequence: u64) -> Pending {
        let started = Instant::now();
        Pending {
            ttl,
            sequence,
            started,
            deadline: started + Duration::from_secs(1),
            tcp_sequence: None,
            _reservation: None,
        }
    }

    fn reply(probe: &Pending, ip: IpAddr, kind: ReplyKind) -> Reply {
        Reply {
            sequence: probe.sequence as u16,
            token: probe.sequence as u16,
            tcp_sequence: probe.tcp_sequence,
            tcp_reset_ack: None,
            destination: None,
            ip,
            kind,
            received_at: probe.started + Duration::from_millis(15),
        }
    }

    #[test]
    fn sweep_spaces_probes_across_the_configured_interval() {
        let interval = Duration::from_millis(800);
        let without_direct_probe = Sweep::new(4, false, interval);
        let with_direct_probe = Sweep::new(4, true, interval);
        assert_eq!(without_direct_probe.spacing(), Duration::from_millis(200));
        assert_eq!(with_direct_probe.spacing(), Duration::from_millis(160));
        assert_eq!(without_direct_probe.spacing() * 4, interval);
        assert_eq!(with_direct_probe.spacing() * 5, interval);
        assert!(
            !Sweep::new(255, false, Duration::from_nanos(1))
                .spacing()
                .is_zero()
        );
    }

    #[test]
    fn overlapping_probes_settle_independently_and_keep_the_newest_observation() {
        let target = "192.0.2.8".parse().unwrap();
        let router = "192.0.2.1".parse().unwrap();
        let mut state = LiveState::new(target, 4);
        let probes = [
            pending(Some(2), 1),
            pending(Some(2), 2),
            pending(Some(2), 3),
        ];
        for probe in &probes {
            state.sent(probe.ttl, probe.sequence);
        }
        let TuiEvent::TraceLiveUpdate { hops, .. } = state.snapshot() else {
            panic!()
        };
        assert_eq!(
            (hops[0].stats.sent, hops[0].stats.received, hops[0].settled),
            (3, 0, 0)
        );

        let newest = reply(&probes[2], router, ReplyKind::Hop);
        state.settle(&probes[2], Some(newest));
        let mut oldest = reply(&probes[0], router, ReplyKind::Unreachable(1));
        oldest.received_at = probes[0].started + Duration::from_millis(200);
        state.settle(&probes[0], Some(oldest));
        state.settle(&probes[0], Some(oldest));
        assert_eq!(state.hops[1].unreachable, None);
        let TuiEvent::TraceLiveUpdate { hops, .. } = state.snapshot() else {
            panic!()
        };
        assert_eq!(
            (hops[0].stats.sent, hops[0].stats.received, hops[0].settled),
            (3, 2, 2)
        );
        assert_eq!(hops[0].stats.received, hops[0].settled);
        assert_eq!(hops[0].hop.nodes[0].rtt_ms, 15.0);
        assert_eq!(hops[0].stats.last_ms, Some(15.0));

        state.settle(&probes[1], None);
        let TuiEvent::TraceLiveUpdate { hops, .. } = state.snapshot() else {
            panic!()
        };
        assert_eq!(
            (hops[0].stats.sent, hops[0].stats.received, hops[0].settled),
            (3, 2, 3)
        );
    }

    #[test]
    fn older_timeouts_do_not_override_a_newer_terminal_confirmation() {
        let target = "192.0.2.8".parse().unwrap();
        let mut state = LiveState::new(target, 4);
        let confirmation = pending(Some(2), 4);
        let older = [
            pending(Some(2), 1),
            pending(Some(2), 2),
            pending(Some(2), 3),
        ];
        for probe in older.iter().chain([&confirmation]) {
            state.sent(probe.ttl, probe.sequence);
        }
        state.settle(
            &confirmation,
            Some(reply(&confirmation, target, ReplyKind::Reached)),
        );
        for probe in &older {
            state.settle(probe, None);
        }
        assert_eq!(state.terminal, Some(2));
        assert_eq!(state.terminal_misses, 0);
        for sequence in [7, 5, 6] {
            let missed = pending(Some(2), sequence);
            state.sent(missed.ttl, missed.sequence);
            state.settle(&missed, None);
        }
        assert_eq!(state.terminal, None);
    }

    #[test]
    fn missed_hop_is_backfilled_and_later_timeout_keeps_its_nodes() {
        let mut state = LiveState::new("165.154.243.34".parse().unwrap(), 32);
        let beijing = "219.158.7.134".parse().unwrap();
        let next = "129.250.66.137".parse().unwrap();
        let missing = pending(Some(7), 1);
        let following = pending(Some(9), 2);
        state.sent(missing.ttl, missing.sequence);
        state.sent(following.ttl, following.sequence);
        state.settle(&following, Some(reply(&following, next, ReplyKind::Hop)));
        state.settle(&missing, None);
        let TuiEvent::TraceLiveUpdate { hops, .. } = state.snapshot() else {
            panic!()
        };
        assert_eq!(hops.len(), 2);
        assert!(hops[0].hop.nodes.is_empty());
        assert_eq!(hops[1].hop.nodes[0].ip, next.to_string());

        let backfill = pending(Some(7), 3);
        state.sent(backfill.ttl, backfill.sequence);
        let TuiEvent::TraceLiveUpdate { hops, .. } = state.snapshot() else {
            panic!()
        };
        assert_eq!((hops[0].stats.sent, hops[0].settled), (2, 1));
        state.settle(&backfill, Some(reply(&backfill, beijing, ReplyKind::Hop)));
        state.settle(&backfill, Some(reply(&backfill, beijing, ReplyKind::Hop)));
        let timeout = pending(Some(7), 4);
        state.sent(timeout.ttl, timeout.sequence);
        state.settle(&timeout, None);
        let TuiEvent::TraceLiveUpdate { hops, .. } = state.snapshot() else {
            panic!()
        };
        assert_eq!(hops.len(), 1);
        assert_eq!(hops[0].hop.nodes[0].ip, beijing.to_string());
        assert_eq!(
            (hops[0].stats.sent, hops[0].stats.received, hops[0].settled),
            (3, 1, 3)
        );
    }

    #[test]
    fn terminal_cutoff_reopens_and_direct_endpoint_yields_to_a_new_target_hop() {
        let target = "192.0.2.8".parse().unwrap();
        let mut state = LiveState::new(target, 10);
        let reached = pending(Some(7), 1);
        state.sent(reached.ttl, reached.sequence);
        state.settle(&reached, Some(reply(&reached, target, ReplyKind::Reached)));
        for sequence in 2..=4 {
            assert_eq!(state.terminal, Some(7));
            let missed = pending(Some(7), sequence);
            state.sent(missed.ttl, missed.sequence);
            state.settle(&missed, None);
        }
        assert_eq!(state.terminal, None);
        let direct = pending(None, 5);
        state.sent(direct.ttl, direct.sequence);
        state.settle(&direct, Some(reply(&direct, target, ReplyKind::Reached)));
        let TuiEvent::TraceLiveUpdate { endpoint, .. } = state.snapshot() else {
            panic!()
        };
        assert_eq!(endpoint.unwrap().stats.received, 1);
        let reached = pending(Some(9), 6);
        state.sent(reached.ttl, reached.sequence);
        state.settle(&reached, Some(reply(&reached, target, ReplyKind::Reached)));
        let TuiEvent::TraceLiveUpdate {
            terminal_hop,
            endpoint,
            hops,
            ..
        } = state.snapshot()
        else {
            panic!()
        };
        assert_eq!(terminal_hop, Some(9));
        assert!(endpoint.is_none());
        assert!(hops[0].hop.nodes[0].destination);
    }

    #[test]
    fn matching_rejects_reused_tcp_port_and_late_replies() {
        let mut probe = pending(Some(7), 2);
        probe.tcp_sequence = Some(101);
        let mut response = reply(&probe, "192.0.2.1".parse().unwrap(), ReplyKind::Hop);
        assert!(probe.matches(response));
        response.tcp_sequence = Some(100);
        assert!(!probe.matches(response));
        response.tcp_sequence = probe.tcp_sequence;
        response.received_at = probe.deadline + Duration::from_nanos(1);
        assert!(!probe.matches(response));
    }
}
