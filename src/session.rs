use crate::cli::Cli;
use crate::pinger::Pinger;
use crate::utils::{IpVersion, resolve_host};
#[cfg(target_os = "macos")]
use anyhow::Context;
use anyhow::Result;
use colored::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::signal;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

// One permit per probe; protocol-specific FD weighting needs profiling before it is safe to add.
const MAX_INFLIGHT_PROBES: usize = 64;

pub use self::models::{PingResult, ProbeStatus, ResponseType};

mod models {
    use std::collections::{BTreeMap, BTreeSet};
    use std::net::IpAddr;
    use std::time::Duration;
    use std::time::Instant;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub enum ResponseType {
        IcmpEchoReply,
        TcpOpen,
        TcpClosed,
        UdpApplicationReply,
        UdpPortUnreachable,
        HttpResponse(u16),
    }

    impl ResponseType {
        pub fn as_str(self) -> String {
            match self {
                Self::IcmpEchoReply => "icmp_echo_reply".to_string(),
                Self::TcpOpen => "tcp_open".to_string(),
                Self::TcpClosed => "tcp_closed".to_string(),
                Self::UdpApplicationReply => "udp_application_reply".to_string(),
                Self::UdpPortUnreachable => "udp_port_unreachable".to_string(),
                Self::HttpResponse(code) => format!("http_{code}"),
            }
        }
    }

    #[derive(Debug, Clone)]
    pub enum ProbeStatus {
        Success(ResponseType),
        Timeout,
        NetworkError {
            node: Option<IpAddr>,
            reason: String,
        },
        LocalError(String),
    }

    #[derive(Debug, Clone)]
    pub struct PingResult {
        pub target: String,
        pub target_addr: IpAddr,
        pub seq: u64,
        pub bytes: usize,
        pub ttl: Option<u8>,
        pub rtt: Duration,
        pub status: ProbeStatus,
    }

    #[derive(Debug, Clone)]
    pub struct PingStats {
        pub _target: String,
        pub _address: IpAddr,
        pub transmitted: u64,
        pub received: u64,
        pub start_time: Instant,
        pub response_counts: BTreeMap<ResponseType, u64>,
        pub local_failures: u64,
        pub network_errors: u64,
        rtt_count: u64,
        rtt_min: Option<Duration>,
        rtt_max: Option<Duration>,
        rtt_mean_secs: f64,
        rtt_m2_secs: f64,
        last_rtt_secs: Option<f64>,
        latest_success: Option<(u64, Duration)>,
        jitter_sum_secs: f64,
        jitter_count: u64,
        // Registered on send, removed on settle: bounded by outstanding probes, not total sent.
        pending_sequences: BTreeSet<u64>,
    }

    impl PingStats {
        pub fn new(target: String, address: IpAddr) -> Self {
            Self {
                _target: target,
                _address: address,
                transmitted: 0,
                received: 0,
                start_time: Instant::now(),
                response_counts: BTreeMap::new(),
                local_failures: 0,
                network_errors: 0,
                rtt_count: 0,
                rtt_min: None,
                rtt_max: None,
                rtt_mean_secs: 0.0,
                rtt_m2_secs: 0.0,
                last_rtt_secs: None,
                latest_success: None,
                jitter_sum_secs: 0.0,
                jitter_count: 0,
                pending_sequences: BTreeSet::new(),
            }
        }

        pub fn update(&mut self, result: &PingResult) -> bool {
            if !self.pending_sequences.remove(&result.seq) {
                return false;
            }
            match &result.status {
                ProbeStatus::Success(kind) => {
                    self.received += 1;
                    self.add_rtt(result.rtt);
                    if self
                        .latest_success
                        .is_none_or(|(sequence, _)| result.seq > sequence)
                    {
                        self.latest_success = Some((result.seq, result.rtt));
                    }
                    *self.response_counts.entry(*kind).or_default() += 1;
                }
                ProbeStatus::LocalError(_) => self.local_failures += 1,
                ProbeStatus::NetworkError { .. } => self.network_errors += 1,
                ProbeStatus::Timeout => {}
            }
            true
        }

        pub fn record_sent(&mut self, seq: u64) {
            self.transmitted += 1;
            self.pending_sequences.insert(seq);
        }

        fn add_rtt(&mut self, rtt: Duration) {
            let secs = rtt.as_secs_f64();
            self.rtt_min = Some(self.rtt_min.map_or(rtt, |m| m.min(rtt)));
            self.rtt_max = Some(self.rtt_max.map_or(rtt, |m| m.max(rtt)));
            // Welford online mean and M2; M2/n equals the old two-pass population variance.
            self.rtt_count += 1;
            let delta = secs - self.rtt_mean_secs;
            self.rtt_mean_secs += delta / self.rtt_count as f64;
            self.rtt_m2_secs += delta * (secs - self.rtt_mean_secs);
            if let Some(prev) = self.last_rtt_secs {
                self.jitter_sum_secs += (secs - prev).abs();
                self.jitter_count += 1;
            }
            self.last_rtt_secs = Some(secs);
        }

        pub fn rtt_metrics(&self) -> Option<(f64, f64, f64, f64, f64)> {
            if self.rtt_count == 0 {
                return None;
            }

            let min = self.rtt_min.unwrap().as_secs_f64() * 1000.0;
            let max = self.rtt_max.unwrap().as_secs_f64() * 1000.0;
            let avg = self.rtt_mean_secs * 1000.0;
            let mdev = (self.rtt_m2_secs / self.rtt_count as f64).sqrt() * 1000.0;
            let jitter = if self.jitter_count > 0 {
                self.jitter_sum_secs / self.jitter_count as f64 * 1000.0
            } else {
                0.0
            };

            Some((min, max, avg, mdev, jitter))
        }

        pub fn tui_stats(&self) -> crate::tui::TuiPingStats {
            let metrics = self.rtt_metrics();
            crate::tui::TuiPingStats {
                sent: self.transmitted,
                received: self.received,
                min_ms: metrics.map(|m| m.0),
                max_ms: metrics.map(|m| m.1),
                avg_ms: metrics.map(|m| m.2),
                last_ms: self
                    .latest_success
                    .map(|(_, rtt)| rtt.as_secs_f64() * 1000.0),
                mdev_ms: metrics.map(|m| m.3),
                jitter_ms: metrics.map(|m| m.4),
                time_ms: self.start_time.elapsed().as_secs_f64() * 1000.0,
            }
        }
    }
}

#[derive(Serialize)]
pub struct JsonResult {
    pub target: String,
    pub protocol: String,
    pub target_port: Option<u16>,
    pub packet_size: usize,
    pub ttl: u32,
    pub addresses: Vec<JsonAddressResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<JsonTimestamp>,
}

#[derive(Serialize)]
pub struct JsonAddressResult {
    pub ip: String,
    pub sent: u64,
    pub received: u64,
    pub loss: f64,
    pub time: f64,
    pub min: f64,
    pub avg: f64,
    pub max: f64,
    pub mdev: f64,
    pub jitter: f64,
    pub response_counts: std::collections::BTreeMap<String, u64>,
    pub local_failures: u64,
    pub network_errors: u64,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum JsonTimestamp {
    Unix(f64),
    Iso(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JsonOutputKind {
    Ping,
    Traceroute,
    GeoIp,
}

impl JsonOutputKind {
    fn prefix(self) -> char {
        match self {
            Self::Ping => 'P',
            Self::Traceroute => 'R',
            Self::GeoIp => 'G',
        }
    }
}

pub(crate) fn automatic_json_path(kind: JsonOutputKind, targets: &[String]) -> PathBuf {
    let targets = unique_targets(targets);
    let first = targets.first().copied().unwrap_or("target");
    let remaining = targets.len().saturating_sub(1);
    let suffix = if remaining == 0 {
        String::new()
    } else {
        format!("+{remaining}")
    };
    let url_host = crate::probe::url_host(first);
    PathBuf::from(format!(
        "PingX-{}-{}{}.json",
        kind.prefix(),
        sanitize_filename_component(url_host.as_deref().unwrap_or(first)),
        suffix
    ))
}

fn sanitize_filename_component(target: &str) -> String {
    let sanitized: String = target
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "target".to_string()
    } else {
        sanitized
    }
}

fn loss_percent(stats: &models::PingStats) -> f64 {
    if stats.transmitted > 0 {
        100.0 * (1.0 - stats.received as f64 / stats.transmitted as f64)
    } else {
        0.0
    }
}

fn json_address_result(stats: &models::PingStats) -> JsonAddressResult {
    let loss = loss_percent(stats);
    let total_time = stats.start_time.elapsed().as_secs_f64() * 1000.0;
    let (min, max, avg, mdev, jitter) = stats
        .rtt_metrics()
        .map(|(min, max, avg, mdev, jitter)| {
            (
                (min * 1000.0).round() / 1000.0,
                (max * 1000.0).round() / 1000.0,
                (avg * 1000.0).round() / 1000.0,
                (mdev * 1000.0).round() / 1000.0,
                (jitter * 1000.0).round() / 1000.0,
            )
        })
        .unwrap_or_default();

    JsonAddressResult {
        ip: stats._address.to_string(),
        sent: stats.transmitted,
        received: stats.received,
        loss: (loss * 1000.0).round() / 1000.0,
        time: (total_time * 1000.0).round() / 1000.0,
        min,
        avg,
        max,
        mdev,
        jitter,
        response_counts: stats
            .response_counts
            .iter()
            .map(|(kind, count)| (kind.as_str(), *count))
            .collect(),
        local_failures: stats.local_failures,
        network_errors: stats.network_errors,
    }
}

pub struct Session {
    cli: Cli,
}

pub struct PingLauncher {
    cli: Cli,
}

impl PingLauncher {
    pub fn new(cli: Cli) -> Self {
        Self { cli }
    }

    pub fn from_geoip(mut cli: Cli) -> Self {
        cli.geo = false;
        cli.targets = crate::tui::geoip_hosts(&cli);
        Self::new(cli)
    }

    pub fn cli(&self) -> &Cli {
        &self.cli
    }

    pub async fn run_text(&self) -> Result<bool> {
        let mut cli = self.cli.clone();
        cli.output = Some(crate::cli::OutputMode::Text);
        if let Some(code) = crate::helper::run_if_needed(&cli).await? {
            anyhow::ensure!(
                code == 0 || code == 130,
                "helper probe failed (exit {code})"
            );
            return Ok(code == 130);
        }
        Session::new(cli).run().await?;
        Ok(false)
    }

    pub fn spawn(&self) -> Result<crate::tui::PingSession> {
        #[cfg(target_os = "macos")]
        if crate::helper::ping_needs_helper(&self.cli)? {
            return crate::helper::spawn_tui_ping(&self.cli);
        }
        Ok(Self::spawn_local(self.cli.clone()))
    }

    fn spawn_local(cli: Cli) -> crate::tui::PingSession {
        crate::tui::PingSession::spawn(move |updates, cancel| async move {
            Session::new(cli)
                .run_impl(false, Some(updates), cancel, false)
                .await
        })
    }

    pub async fn authorization_needed(&self) -> Result<Option<String>> {
        #[cfg(target_os = "macos")]
        if crate::helper::ping_needs_helper(&self.cli)? && !crate::helper::helper_ready().await {
            return Ok(Some(
                "Install or update the root-owned PingX helper via sudo?".to_string(),
            ));
        }
        #[cfg(target_os = "linux")]
        if crate::utils::raw_socket_denied(&self.cli)? {
            return Ok(Some(
                "Grant CAP_NET_RAW to PingX via sudo and restart into Ping?".to_string(),
            ));
        }
        Ok(None)
    }

    pub async fn authorize(&self, _resume: &str) -> Result<()> {
        #[cfg(target_os = "macos")]
        if crate::helper::ping_needs_helper(&self.cli)? {
            return crate::helper::authorize_tui_ping().await;
        }
        #[cfg(target_os = "linux")]
        if crate::utils::raw_socket_denied(&self.cli)? {
            use std::os::unix::process::CommandExt;
            crate::utils::grant_raw_socket_capability()?;
            let mut command = std::process::Command::new(std::env::current_exe()?);
            command
                .args(std::env::args_os().skip(1))
                .env_remove("PINGX_RESUME_TRACE")
                .env("PINGX_RESUME_PING", _resume);
            let error = command.exec();
            anyhow::bail!("Failed to restart PingX: {error}");
        }
        Ok(())
    }
}

struct ScheduledPinger {
    target: String,
    pinger: Arc<dyn Pinger>,
}

struct ProbeScheduler {
    cursor: usize,
    sent_counts: Vec<u64>,
}

impl ProbeScheduler {
    fn new(target_count: usize) -> Self {
        Self {
            cursor: 0,
            sent_counts: vec![0; target_count],
        }
    }

    fn plan(&mut self, count: Option<u64>, permits: usize) -> Vec<usize> {
        let target_count = self.sent_counts.len();
        if target_count == 0 || permits == 0 {
            return Vec::new();
        }

        let mut selected = Vec::with_capacity(permits.min(target_count));
        for offset in 0..target_count {
            let index = (self.cursor + offset) % target_count;
            if count.is_some_and(|limit| self.sent_counts[index] >= limit) {
                continue;
            }
            selected.push(index);
            if selected.len() == permits {
                self.cursor = (index + 1) % target_count;
                break;
            }
        }
        selected
    }

    fn next_sequence(&self, target: usize) -> u64 {
        self.sent_counts[target] + 1
    }

    fn record_sent(&mut self, target: usize) {
        self.sent_counts[target] += 1;
    }

    fn all_reached(&self, count: u64) -> bool {
        self.sent_counts.iter().all(|sent| *sent >= count)
    }
}

fn probe_limits(
    count: Option<u64>,
    deadline: Option<Duration>,
    tui: bool,
) -> (Option<u64>, Option<Duration>) {
    if tui { (None, None) } else { (count, deadline) }
}

fn tui_protocol_label<'a>(
    targets: impl IntoIterator<Item = &'a String>,
    target_protocols: &HashMap<String, crate::cli::Protocol>,
) -> String {
    let protocols: HashSet<_> = targets
        .into_iter()
        .map(|target| {
            target_protocols
                .get(target)
                .map(crate::cli::Protocol::name)
                .unwrap_or("ICMP")
        })
        .collect();
    if protocols.len() == 1 {
        protocols.into_iter().next().unwrap_or("ICMP").to_string()
    } else {
        "MIXED".to_string()
    }
}

async fn report_error(
    tui_updates: &Option<tokio::sync::mpsc::Sender<crate::tui::TuiEvent>>,
    message: String,
) {
    if let Some(updates) = tui_updates {
        let _ = updates.send(crate::tui::TuiEvent::Error(message)).await;
    } else {
        eprintln!("{message}");
    }
}

impl Session {
    pub fn new(cli: Cli) -> Self {
        Self { cli }
    }

    pub async fn run(&self) -> Result<()> {
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        self.run_impl(true, None, cancel_rx, false).await?;
        drop(cancel_tx);
        Ok(())
    }

    pub async fn run_tui(&self) -> Result<bool> {
        let launcher = PingLauncher::new(self.cli.clone());
        let session = launcher.spawn()?;
        crate::tui::run_ping(self.cli.clone(), session, None).await
    }

    #[cfg(target_os = "macos")]
    pub async fn run_tui_worker(&self) -> Result<()> {
        use std::io::Write;
        let mut session = PingLauncher::spawn_local(self.cli.clone());
        while let Some(event) = session.updates.recv().await {
            println!("{}", serde_json::to_string(&event)?);
            std::io::stdout().flush()?;
        }
        (&mut session.task)
            .await
            .context("join TUI probe worker")??;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub async fn run_json_only(&self) -> Result<()> {
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        self.run_impl(false, None, cancel_rx, true).await
    }

    async fn run_impl(
        &self,
        show_headers: bool,
        tui_updates: Option<tokio::sync::mpsc::Sender<crate::tui::TuiEvent>>,
        mut cancel: tokio::sync::watch::Receiver<bool>,
        json_to_stdout: bool,
    ) -> Result<()> {
        let targets = unique_targets(&self.cli.targets);
        let multi_target = targets.len() > 1;
        let quiet = self.cli.quiet;
        let output_mode = if json_to_stdout {
            crate::cli::OutputMode::Json
        } else {
            self.cli.output.unwrap_or_default()
        };
        let text_output = output_mode == crate::cli::OutputMode::Text;
        let json_output = output_mode == crate::cli::OutputMode::Json;

        let headers = crate::utils::parse_headers(&self.cli.headers)?;

        let ip_version = if self.cli.ipv4 {
            IpVersion::V4
        } else if self.cli.ipv6 {
            IpVersion::V6
        } else {
            IpVersion::Any
        };

        let mut stats = Vec::new();
        let mut target_protocols: HashMap<String, crate::cli::Protocol> = HashMap::new();
        let mut target_hosts: HashMap<String, String> = HashMap::new();
        let mut pingers = Vec::new();

        #[cfg(unix)]
        let mut client_v4: Option<Arc<crate::pinger::icmp::IcmpClient>> = None;
        #[cfg(unix)]
        let mut client_v6: Option<Arc<crate::pinger::icmp::IcmpClient>> = None;
        #[cfg(not(unix))]
        let client_v4: Option<Arc<crate::pinger::icmp::IcmpClient>> = None;
        #[cfg(not(unix))]
        let client_v6: Option<Arc<crate::pinger::icmp::IcmpClient>> = None;

        for &target_string in &targets {
            // Detect protocol and host
            let (protocol, host_to_resolve) =
                match crate::utils::detect_protocol(&self.cli, target_string) {
                    Ok(res) => res,
                    Err(e) => {
                        report_error(&tui_updates, format!("pingx: {}: {}", target_string, e))
                            .await;
                        if !multi_target {
                            return Err(e);
                        }
                        continue;
                    }
                };

            target_protocols.insert(target_string.to_string(), protocol.clone());
            target_hosts.insert(target_string.to_string(), host_to_resolve.clone());

            match resolve_host(&host_to_resolve, ip_version).await {
                Ok(addrs) => {
                    let probe_addrs = match addresses_to_probe(addrs, &protocol).await {
                        Ok(addrs) => addrs,
                        Err(e) => {
                            report_error(&tui_updates, format!("pingx: {}: {}", target_string, e))
                                .await;
                            if !multi_target {
                                return Err(e);
                            }
                            continue;
                        }
                    };

                    let first_pinger = pingers.len();
                    #[cfg(unix)]
                    let mut target_error: Option<anyhow::Error> = None;
                    #[cfg(not(unix))]
                    let target_error: Option<anyhow::Error> = None;

                    for target_addr in probe_addrs {
                        // Initialize the shared ICMP client for this address family.
                        #[cfg(unix)]
                        if matches!(&protocol, crate::cli::Protocol::Icmp) {
                            let is_ipv6 = target_addr.is_ipv6();
                            let client = if is_ipv6 {
                                &mut client_v6
                            } else {
                                &mut client_v4
                            };
                            if client.is_none() {
                                match crate::pinger::icmp::IcmpClient::new(is_ipv6, self.cli.ttl) {
                                    Ok(created) => *client = Some(Arc::new(created)),
                                    Err(e) => {
                                        let error = anyhow::anyhow!(e);
                                        let family = if is_ipv6 { "IPv6" } else { "IPv4" };
                                        report_error(
                                            &tui_updates,
                                            format!(
                                                "Failed to create {family} ICMP client: {error}"
                                            ),
                                        )
                                        .await;
                                        target_error = Some(error);
                                        continue;
                                    }
                                }
                            }
                        }

                        stats.push(models::PingStats::new(
                            target_string.to_string(),
                            target_addr,
                        ));

                        if show_headers && text_output && tui_updates.is_none() {
                            Self::print_header(
                                target_string,
                                target_addr,
                                &protocol,
                                self.cli.ping_size(),
                            );
                        }

                        let config = crate::pinger::PingerConfig {
                            ttl: self.cli.ttl,
                            size: self.cli.ping_size(),
                            timeout: self.cli.timeout,
                            headers: headers.clone(),
                        };

                        let pinger = crate::pinger::create_pinger(
                            target_string.to_string(),
                            protocol.clone(),
                            target_addr,
                            config,
                            client_v4.clone(),
                            client_v6.clone(),
                        );
                        pingers.push(ScheduledPinger {
                            target: target_string.to_string(),
                            pinger,
                        });
                    }

                    if pingers.len() == first_pinger
                        && let Some(error) = target_error
                        && !multi_target
                    {
                        return Err(error);
                    }
                }
                Err(e) => {
                    report_error(&tui_updates, format!("pingx: {}: {}", target_string, e)).await;
                    if !multi_target {
                        return Err(e);
                    }
                }
            }
        }

        if pingers.is_empty() {
            return Ok(());
        }

        if let Some(updates) = &tui_updates {
            let protocol = tui_protocol_label(
                pingers.iter().map(|pinger| &pinger.target),
                &target_protocols,
            );
            let addresses = stats
                .iter()
                .map(|entry| crate::utils::target_label(&entry._target, entry._address))
                .collect();
            let target_refs = stats
                .iter()
                .map(|entry| crate::tui::TuiTargetRef {
                    target: entry._target.clone(),
                    host: target_hosts
                        .get(&entry._target)
                        .cloned()
                        .unwrap_or_else(|| entry._target.clone()),
                    address: entry._address.to_string(),
                })
                .collect();
            let geo = crate::geoip::GeoIpManager::new().ok();
            let locations = stats
                .iter()
                .map(|entry| {
                    geo.as_ref()
                        .and_then(|manager| manager.lookup(entry._address))
                        .and_then(|record| crate::geoip::location_label(&record))
                })
                .collect();
            updates
                .send(crate::tui::TuiEvent::PingSetup {
                    target: targets.join(", "),
                    protocol,
                    addresses,
                    interval_secs: self.cli.interval.as_secs_f64(),
                    sort_mode: self.cli.sort,
                    locations,
                    target_refs,
                })
                .await
                .ok();
        }

        let mut interval = tokio::time::interval(self.cli.interval);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let (count, deadline) =
            probe_limits(self.cli.count, self.cli.deadline, tui_updates.is_some());
        let mut scheduler = ProbeScheduler::new(pingers.len());
        let probe_slots = Arc::new(Semaphore::new(MAX_INFLIGHT_PROBES));
        let mut tasks = JoinSet::new();

        let stop = signal::ctrl_c();
        tokio::pin!(stop);

        let mut wait_timeout = Box::pin(tokio::time::sleep(Duration::from_secs(100000000))); // Initial long sleep
        let mut waiting_for_shutdown = false;

        let mut deadline_sleep = if let Some(d) = deadline {
            Box::pin(tokio::time::sleep(d))
        } else {
            Box::pin(tokio::time::sleep(Duration::from_secs(1000000000))) // Far future
        };
        let has_deadline = deadline.is_some();

        loop {
            tokio::select! {
                _ = interval.tick(), if !waiting_for_shutdown => {
                    for index in scheduler.plan(count, probe_slots.available_permits()) {
                        let Ok(permit) = probe_slots.clone().try_acquire_owned() else {
                            break;
                        };
                        let seq = scheduler.next_sequence(index);
                        let pinger = pingers[index].pinger.clone();
                        stats[index].record_sent(seq);
                        if let Some(updates) = &tui_updates {
                            updates.send(crate::tui::TuiEvent::PingSent {
                                index,
                                sequence: seq,
                                stats: stats[index].tui_stats(),
                            }).await.ok();
                        }
                        scheduler.record_sent(index);
                        tasks.spawn(async move {
                            let result = pinger.probe(seq).await;
                            (index, result, permit)
                        });
                    }

                    if let Some(limit) = count
                        && scheduler.all_reached(limit)
                    {
                        waiting_for_shutdown = true;
                        if tasks.is_empty() {
                            break;
                        }
                        wait_timeout = Box::pin(tokio::time::sleep(
                            self.cli.timeout + Duration::from_millis(100),
                        ));
                    }
                }

                _ = &mut deadline_sleep, if has_deadline => {
                    tasks.abort_all();
                    break;
                }

                _ = &mut wait_timeout, if waiting_for_shutdown => {
                    tasks.abort_all();
                    break;
                }

                Some(joined) = tasks.join_next(), if !tasks.is_empty() => {
                    match joined {
                        Ok((index, result, permit)) => {
                            stats[index].update(&result);
                            if let Some(updates) = &tui_updates {
                                updates.send(crate::tui::TuiEvent::PingProbe {
                                    index,
                                    sequence: result.seq,
                                    rtt_ms: matches!(&result.status, ProbeStatus::Success(_)).then_some(result.rtt.as_secs_f64() * 1000.0),
                                    stats: stats[index].tui_stats(),
                                }).await.ok();
                            }
                            if !quiet && text_output && tui_updates.is_none() {
                                let protocol = target_protocols
                                    .get(&result.target)
                                    .unwrap_or(&crate::cli::Protocol::Icmp);
                                Self::print_result(&result, protocol, &self.cli)?;
                            }
                            drop(permit);
                        }
                        Err(error) => {
                            report_error(&tui_updates, format!("Probe task failed: {error}")).await;
                        }
                    }
                    if waiting_for_shutdown && tasks.is_empty() {
                        break;
                    }
                }

                _ = &mut stop => {
                    tasks.abort_all();
                    break;
                }
                changed = cancel.changed() => {
                    if changed.is_ok() && *cancel.borrow() {
                        tasks.abort_all();
                        break;
                    }
                }
            }
        }

        let address_order = address_order(&stats, self.cli.sort);

        if tui_updates.is_some() {
            return Ok(());
        }

        // JSON Output Logic
        if json_output {
            let mut json_results = Vec::new();
            let json_targets = ordered_targets(&pingers, &address_order);

            for target_host in json_targets {
                let addresses = address_order
                    .iter()
                    .filter(|&&index| pingers[index].target == target_host)
                    .map(|&index| json_address_result(&stats[index]))
                    .collect::<Vec<_>>();
                if addresses.is_empty() {
                    continue;
                }

                let protocol = target_protocols
                    .get(target_host)
                    .unwrap_or(&crate::cli::Protocol::Icmp);
                json_results.push(JsonResult {
                    target: target_host.to_string(),
                    protocol: protocol.name().to_string(),
                    target_port: protocol.port(),
                    packet_size: self.cli.ping_size(),
                    ttl: self.cli.ttl,
                    addresses,
                    timestamp: self
                        .cli
                        .timestamp
                        .then(|| json_timestamp(self.cli.timestamp_format.unwrap_or_default()))
                        .transpose()?,
                });
            }

            let json_output = serialize_json_results(&json_results, multi_target);

            if json_to_stdout {
                println!("{json_output}");
            } else {
                let path = automatic_json_path(JsonOutputKind::Ping, &self.cli.targets);
                write_json_file(&path, json_output.as_bytes())?;
            }

            return Ok(());
        }

        // Collect table data and calculate global column widths
        let geo = crate::geoip::GeoIpManager::new().ok();
        let geo_missing = geo.as_ref().is_none_or(|g| !g.has_databases());
        let mut tables = Vec::new();
        let mut global_key_widths = [0usize; 3];
        let mut global_val_widths = [0usize; 3];

        for &index in &address_order {
            let pinger = &pingers[index];
            let stats = &stats[index];
            let table = Self::prepare_table_data(stats);
            for row in &table.rows {
                for (column, cell) in row.iter().enumerate() {
                    global_key_widths[column] =
                        std::cmp::max(global_key_widths[column], cell.key.len());
                    global_val_widths[column] =
                        std::cmp::max(global_val_widths[column], cell.val.len());
                }
            }
            let country = geo.as_ref().and_then(|g| g.country_code(stats._address));
            tables.push((pinger.target.clone(), country, stats._address, table));
        }

        // Print all tables with global widths
        for (target, country, address, table) in tables {
            Self::render_table(
                &target,
                country.as_deref(),
                address,
                &table,
                &global_key_widths,
                &global_val_widths,
            );
        }

        if geo_missing {
            println!("\n{}", crate::geoip::missing_database_note());
        }

        Ok(())
    }

    fn print_result(
        result: &models::PingResult,
        protocol: &crate::cli::Protocol,
        cli: &Cli,
    ) -> Result<()> {
        let seq_prefix = protocol.sequence_name();
        let timestamp = cli
            .timestamp
            .then(|| timestamp_prefix(cli.timestamp_format.unwrap_or_default()))
            .transpose()?
            .unwrap_or_default();

        match &result.status {
            models::ProbeStatus::Success(kind) => {
                let ttl_str = if let Some(ttl) = result.ttl {
                    format!(" ttl={}", ttl)
                } else {
                    "".to_string()
                };

                match kind {
                    models::ResponseType::IcmpEchoReply => {
                        println!(
                            "{}{} bytes from {}: {}={} status=reply{} time={:.3} ms",
                            timestamp,
                            result.bytes,
                            result.target_addr,
                            seq_prefix,
                            result.seq,
                            ttl_str,
                            result.rtt.as_secs_f64() * 1000.0
                        );
                    }
                    models::ResponseType::TcpOpen | models::ResponseType::TcpClosed => {
                        let status = if matches!(kind, models::ResponseType::TcpOpen) {
                            "open"
                        } else {
                            "closed"
                        };
                        println!(
                            "{}from {}: {}={} status={}{} time={:.3} ms",
                            timestamp,
                            result.target_addr,
                            seq_prefix,
                            result.seq,
                            status,
                            ttl_str,
                            result.rtt.as_secs_f64() * 1000.0
                        );
                    }
                    models::ResponseType::UdpApplicationReply
                    | models::ResponseType::UdpPortUnreachable => {
                        let status = if matches!(kind, models::ResponseType::UdpApplicationReply) {
                            "reply"
                        } else {
                            "port_unreachable"
                        };
                        println!(
                            "{}from {}: {}={} status={}{} time={:.3} ms",
                            timestamp,
                            result.target_addr,
                            seq_prefix,
                            result.seq,
                            status,
                            ttl_str,
                            result.rtt.as_secs_f64() * 1000.0
                        );
                    }
                    models::ResponseType::HttpResponse(code) => {
                        println!(
                            "{}from {}: {}={} status={}{} time={:.3} ms",
                            timestamp,
                            result.target_addr,
                            seq_prefix,
                            result.seq,
                            code,
                            ttl_str,
                            result.rtt.as_secs_f64() * 1000.0
                        );
                    }
                }
            }
            models::ProbeStatus::Timeout => {
                println!(
                    "{}from {}: {}={} status=timeout",
                    timestamp, result.target_addr, seq_prefix, result.seq
                );
            }
            models::ProbeStatus::NetworkError { node, reason } => {
                let node = node.map(|node| format!(" from {node}")).unwrap_or_default();
                eprintln!(
                    "{}Network error{node}: {}={} status=network_error reason={}",
                    timestamp, seq_prefix, result.seq, reason
                );
            }
            models::ProbeStatus::LocalError(error) => {
                eprintln!(
                    "{}Local error: {}={} status=local_error error={}",
                    timestamp, seq_prefix, result.seq, error
                );
            }
        }
        Ok(())
    }

    fn print_header(
        target: &str,
        address: std::net::IpAddr,
        protocol: &crate::cli::Protocol,
        size: usize,
    ) {
        match protocol {
            crate::cli::Protocol::Icmp => println!(
                "PING {target} ({address}) {size}({}) bytes of data.",
                size + 28
            ),
            crate::cli::Protocol::Tcp(port) => {
                println!("TCP PING {target} ({address}) port {port}: 0 bytes of data.")
            }
            crate::cli::Protocol::Udp(port) => {
                println!("UDP PING {target} ({address}) port {port}: {size} bytes of data.")
            }
            crate::cli::Protocol::Http(_) => {
                println!("HTTP PING {target} ({address}) HEAD request.")
            }
        }
    }

    fn prepare_table_data(stats: &models::PingStats) -> TableData {
        let loss = loss_percent(stats);

        let total_time = stats.start_time.elapsed().as_millis();

        let (min, max, avg, mdev, jitter) = stats
            .rtt_metrics()
            .map(|(min, max, avg, mdev, jitter)| {
                (
                    format!("{min:.3} ms"),
                    format!("{max:.3} ms"),
                    format!("{avg:.3} ms"),
                    format!("{mdev:.3} ms"),
                    format!("{jitter:.3} ms"),
                )
            })
            .unwrap_or_else(|| ("-".into(), "-".into(), "-".into(), "-".into(), "-".into()));

        TableData {
            rows: [
                [
                    Cell {
                        key: "send:".to_string(),
                        val: format!("{}", stats.transmitted),
                    },
                    Cell {
                        key: "min:".to_string(),
                        val: min,
                    },
                    Cell {
                        key: "time:".to_string(),
                        val: format!("{} ms", total_time),
                    },
                ],
                [
                    Cell {
                        key: "recv:".to_string(),
                        val: format!("{}", stats.received),
                    },
                    Cell {
                        key: "max:".to_string(),
                        val: max,
                    },
                    Cell {
                        key: "jitter:".to_string(),
                        val: jitter,
                    },
                ],
                [
                    Cell {
                        key: "loss:".to_string(),
                        val: format!("{:.0} %", loss),
                    },
                    Cell {
                        key: "avg:".to_string(),
                        val: avg,
                    },
                    Cell {
                        key: "mdev:".to_string(),
                        val: mdev,
                    },
                ],
            ],
        }
    }

    fn styled_label(target: &str, country: Option<&str>, address: std::net::IpAddr) -> String {
        let label = match country {
            Some(code) => format!("[{}] {}", code, target),
            None => target.to_string(),
        };
        let is_domain =
            crate::probe::TargetSpec::parse(target, crate::probe::ProtocolMode::Auto, false)
                .is_ok_and(|spec| spec.host.parse::<std::net::IpAddr>().is_err());
        if is_domain {
            format!("{label} ({address})")
        } else {
            label
        }
    }

    fn render_table(
        target: &str,
        country: Option<&str>,
        address: std::net::IpAddr,
        table: &TableData,
        k_widths: &[usize; 3],
        v_widths: &[usize; 3],
    ) {
        let sep = " | ";
        let label = Self::styled_label(target, country, address);

        println!("\n{}", format!("{} ping statistics", label.bold()).blue());

        for (r_idx, row) in table.rows.iter().enumerate() {
            let is_last_row = r_idx == 2;
            let mut line = String::new();

            for (c_idx, cell) in row.iter().enumerate() {
                let cell_str = format!(
                    "{:>kw$} {:>vw$}",
                    cell.key,
                    cell.val,
                    kw = k_widths[c_idx],
                    vw = v_widths[c_idx]
                );

                if is_last_row {
                    line.push_str(&cell_str.bold().to_string());
                } else {
                    line.push_str(&cell_str);
                }

                if c_idx < 2 {
                    line.push_str(sep);
                }
            }
            println!("{}", line);
        }
    }
}

pub(crate) fn write_json_file(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;

    let mut file = std::fs::File::create(path)
        .map_err(|error| anyhow::anyhow!("write JSON to {}: {error}", path.display()))?;
    file.write_all(data)
        .map_err(|error| anyhow::anyhow!("write JSON to {}: {error}", path.display()))?;
    file.sync_all()
        .map_err(|error| anyhow::anyhow!("flush JSON to {}: {error}", path.display()))?;
    Ok(())
}

struct Cell {
    key: String,
    val: String,
}

struct TableData {
    rows: [[Cell; 3]; 3],
}

fn unique_targets(targets: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    targets
        .iter()
        .map(String::as_str)
        .filter(|target| seen.insert(*target))
        .collect()
}

fn address_order(stats: &[models::PingStats], sort: crate::cli::SortMode) -> Vec<usize> {
    crate::ordering::sort_order(sort, stats.len(), |index| sort_metrics(&stats[index]))
}

fn ordered_targets<'a>(pingers: &'a [ScheduledPinger], order: &[usize]) -> Vec<&'a str> {
    let mut seen = HashSet::new();
    order
        .iter()
        .filter_map(|&index| {
            let target = pingers[index].target.as_str();
            seen.insert(target).then_some(target)
        })
        .collect()
}

fn sort_metrics(stats: &models::PingStats) -> (f64, f64, f64) {
    let (avg, mdev) = stats
        .rtt_metrics()
        .map_or((f64::INFINITY, f64::INFINITY), |(_, _, avg, mdev, _)| {
            (avg, mdev)
        });
    (loss_percent(stats), avg, mdev)
}

async fn addresses_to_probe(
    addrs: Vec<IpAddr>,
    protocol: &crate::cli::Protocol,
) -> Result<Vec<IpAddr>> {
    if matches!(protocol, crate::cli::Protocol::Http(_)) {
        Ok(vec![
            crate::happy_eyeballs::select_best_addr(addrs, protocol).await?,
        ])
    } else {
        Ok(unique_addresses(addrs))
    }
}

fn unique_addresses(addrs: Vec<IpAddr>) -> Vec<IpAddr> {
    let mut seen = HashSet::new();
    addrs
        .into_iter()
        .filter(|address| seen.insert(*address))
        .collect()
}

fn serialize_json_results(results: &[JsonResult], multi_target: bool) -> String {
    if multi_target {
        serde_json::to_string_pretty(results).unwrap()
    } else {
        results.first().map_or_else(
            || "[]".to_string(),
            |result| serde_json::to_string_pretty(result).unwrap(),
        )
    }
}

fn timestamp_prefix_at(format: crate::cli::TimestampFormat, now: SystemTime) -> Result<String> {
    use crate::cli::TimestampFormat;
    let now = now
        .duration_since(UNIX_EPOCH)
        .map_err(|error| anyhow::anyhow!("system clock is before Unix epoch: {error}"))?;
    match format {
        TimestampFormat::Unix => Ok(format!("[{}.{:06}] ", now.as_secs(), now.subsec_micros())),
        TimestampFormat::Iso => {
            let utc = time::OffsetDateTime::from_unix_timestamp_nanos(now.as_nanos() as i128)?;
            let value = utc.format(time::macros::format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6]Z"
            ))?;
            Ok(format!("{value} "))
        }
    }
}

fn timestamp_prefix(format: crate::cli::TimestampFormat) -> Result<String> {
    timestamp_prefix_at(format, SystemTime::now())
}

fn json_timestamp(format: crate::cli::TimestampFormat) -> Result<JsonTimestamp> {
    json_timestamp_at(format, SystemTime::now())
}

fn json_timestamp_at(
    format: crate::cli::TimestampFormat,
    now: SystemTime,
) -> Result<JsonTimestamp> {
    use crate::cli::TimestampFormat;

    let now = now
        .duration_since(UNIX_EPOCH)
        .map_err(|error| anyhow::anyhow!("system clock is before Unix epoch: {error}"))?;
    match format {
        TimestampFormat::Unix => Ok(JsonTimestamp::Unix(
            format!("{}.{:06}", now.as_secs(), now.subsec_micros()).parse()?,
        )),
        TimestampFormat::Iso => Ok(JsonTimestamp::Iso(
            timestamp_prefix_at(format, UNIX_EPOCH + now)?
                .trim()
                .to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geoip_launcher_uses_icmp_hosts_in_input_order() {
        use clap::Parser;
        let cli = Cli::parse_from([
            "pingx",
            "-g",
            "1.1.1.1",
            "https://example.com/path",
            "example.org:443",
        ]);
        let launcher = PingLauncher::from_geoip(cli);
        assert_eq!(
            launcher.cli.targets,
            ["1.1.1.1", "example.com", "example.org"]
        );
        assert!(!launcher.cli.geo);
        for target in &launcher.cli.targets {
            assert!(matches!(
                launcher.cli.target_spec(target).unwrap().protocol,
                crate::cli::Protocol::Icmp
            ));
        }
    }

    #[test]
    fn ping_launcher_preserves_original_protocol_and_targets() {
        use clap::Parser;
        let cli = Cli::parse_from(["pingx", "-U", "example.com:53"]);
        let launcher = PingLauncher::new(cli);
        assert_eq!(launcher.cli.targets, ["example.com:53"]);
        assert!(matches!(
            launcher
                .cli
                .target_spec(&launcher.cli.targets[0])
                .unwrap()
                .protocol,
            crate::cli::Protocol::Udp(53)
        ));
    }
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::time::Duration;

    fn json_address(ip: &str) -> JsonAddressResult {
        JsonAddressResult {
            ip: ip.into(),
            sent: 1,
            received: 1,
            loss: 0.0,
            time: 1.0,
            min: 1.0,
            avg: 1.0,
            max: 1.0,
            mdev: 0.0,
            jitter: 0.0,
            response_counts: Default::default(),
            local_failures: 0,
            network_errors: 0,
        }
    }

    fn json_result(target: &str, ips: &[&str]) -> JsonResult {
        JsonResult {
            target: target.into(),
            protocol: "icmp".into(),
            target_port: None,
            packet_size: 56,
            ttl: 64,
            addresses: ips.iter().map(|ip| json_address(ip)).collect(),
            timestamp: None,
        }
    }

    #[tokio::test]
    async fn tui_errors_are_forwarded_as_events() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        report_error(&Some(tx), "pingx: bad target".into()).await;
        let crate::tui::TuiEvent::Error(message) = rx.recv().await.unwrap() else {
            panic!("expected a TUI error event");
        };
        assert_eq!(message, "pingx: bad target");
    }

    #[test]
    fn report_title_prefixes_country_code_and_domain_address() {
        let address = IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1));
        assert_eq!(
            Session::styled_label("1.1.1.1", Some("US"), address),
            "[US] 1.1.1.1"
        );
        assert_eq!(
            Session::styled_label("one.one.one.one", Some("US"), address),
            "[US] one.one.one.one (1.1.1.1)"
        );
        assert_eq!(
            Session::styled_label("example.com:443", None, address),
            "example.com:443 (1.1.1.1)"
        );
        assert_eq!(
            Session::styled_label("[::1]:443", None, IpAddr::V6(Ipv6Addr::LOCALHOST)),
            "[::1]:443"
        );
    }

    #[test]
    fn json_file_write_errors_are_returned() {
        let path = std::env::temp_dir().join(format!(
            "pingx-missing-json-directory-{}/result.json",
            std::process::id()
        ));
        assert!(write_json_file(&path, b"{}").is_err());
    }

    #[test]
    fn timestamp_prefix_formats_unix_and_utc_iso_microseconds() {
        let now = UNIX_EPOCH + Duration::from_micros(1_793_427_601_123_456);
        assert_eq!(
            timestamp_prefix_at(crate::cli::TimestampFormat::Unix, now).unwrap(),
            "[1793427601.123456] "
        );

        assert_eq!(
            timestamp_prefix_at(crate::cli::TimestampFormat::Iso, now).unwrap(),
            "2026-10-31T06:20:01.123456Z "
        );
    }

    #[test]
    fn timestamps_keep_six_digits_and_truncate_nanoseconds() {
        use crate::cli::TimestampFormat::{Iso, Unix};
        for (nanos, fraction) in [
            (0, "000000"),
            (120_000_000, "120000"),
            (123_456_999, "123456"),
        ] {
            let now = UNIX_EPOCH + Duration::new(1_793_427_601, nanos);
            let iso = format!("2026-10-31T06:20:01.{fraction}Z");
            let unix = format!("1793427601.{fraction}");
            assert_eq!(timestamp_prefix_at(Iso, now).unwrap(), format!("{iso} "));
            assert_eq!(
                timestamp_prefix_at(Unix, now).unwrap(),
                format!("[{unix}] ")
            );
            assert_eq!(
                serde_json::to_value(json_timestamp_at(Iso, now).unwrap()).unwrap(),
                iso
            );
            assert_eq!(
                serde_json::to_value(json_timestamp_at(Unix, now).unwrap()).unwrap(),
                unix.parse::<f64>().unwrap()
            );
        }
        assert!(timestamp_prefix_at(Iso, UNIX_EPOCH - Duration::from_secs(1)).is_err());
        assert!(json_timestamp_at(Unix, UNIX_EPOCH - Duration::from_secs(1)).is_err());
    }

    #[test]
    fn json_timestamp_keeps_numeric_and_string_shapes() {
        assert!(matches!(
            json_timestamp(crate::cli::TimestampFormat::Unix).unwrap(),
            JsonTimestamp::Unix(_)
        ));
        assert!(matches!(
            json_timestamp(crate::cli::TimestampFormat::Iso).unwrap(),
            JsonTimestamp::Iso(_)
        ));
        assert_eq!(
            serde_json::to_value(JsonResult {
                target: "test".into(),
                protocol: "icmp".into(),
                target_port: None,
                packet_size: 56,
                ttl: 64,
                addresses: vec![json_address("127.0.0.1")],
                timestamp: Some(JsonTimestamp::Unix(1_793_427_601.123_456)),
            })
            .unwrap()["timestamp"],
            1_793_427_601.123_456
        );
    }

    #[test]
    fn json_file_output_is_synced_to_disk() {
        let path =
            std::env::temp_dir().join(format!("pingx-json-sync-{}.json", std::process::id()));
        write_json_file(&path, b"{\"ok\":true}").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"ok\":true}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn test_stats_calculation() {
        let mut stats =
            models::PingStats::new("test".to_string(), IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)));

        // Add samples: 10ms, 20ms, 30ms
        stats.record_sent(1);
        stats.update(&models::PingResult {
            target: "test".to_string(),
            target_addr: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            seq: 1,
            bytes: 56,
            ttl: Some(64),
            rtt: Duration::from_millis(10),
            status: models::ProbeStatus::Success(models::ResponseType::IcmpEchoReply),
        });
        stats.record_sent(2);
        stats.update(&models::PingResult {
            target: "test".to_string(),
            target_addr: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            seq: 2,
            bytes: 56,
            ttl: Some(64),
            rtt: Duration::from_millis(20),
            status: models::ProbeStatus::Success(models::ResponseType::IcmpEchoReply),
        });
        stats.record_sent(3);
        stats.update(&models::PingResult {
            target: "test".to_string(),
            target_addr: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            seq: 3,
            bytes: 56,
            ttl: Some(64),
            rtt: Duration::from_millis(30),
            status: models::ProbeStatus::Success(models::ResponseType::IcmpEchoReply),
        });

        let table = Session::prepare_table_data(&stats);

        // Helper to find value by key
        let get_val = |key: &str| -> String {
            for row in &table.rows {
                for cell in row {
                    if cell.key == key {
                        return cell.val.clone();
                    }
                }
            }
            panic!("Key {} not found", key);
        };

        // Min: 10
        assert_eq!(get_val("min:"), "10.000 ms");
        // Max: 30
        assert_eq!(get_val("max:"), "30.000 ms");
        // Avg: 20
        assert_eq!(get_val("avg:"), "20.000 ms");

        // Mdev: sqrt(((10-20)^2 + (20-20)^2 + (30-20)^2) / 3) = 8.164...
        assert_eq!(get_val("mdev:"), "8.165 ms");

        // Jitter: (|20-10| + |30-20|) / 2 = (10 + 10) / 2 = 10
        assert_eq!(get_val("jitter:"), "10.000 ms");
    }

    #[test]
    fn test_stats_empty() {
        let stats =
            models::PingStats::new("test".to_string(), IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)));
        let table = Session::prepare_table_data(&stats);
        // Helper to find value by key
        let get_val = |key: &str| -> String {
            for row in &table.rows {
                for cell in row {
                    if cell.key == key {
                        return cell.val.clone();
                    }
                }
            }
            panic!("Key {} not found", key);
        };

        assert_eq!(get_val("min:"), "-");
        assert_eq!(get_val("max:"), "-");
        assert_eq!(get_val("avg:"), "-");
        assert_eq!(get_val("mdev:"), "-");
        assert_eq!(get_val("jitter:"), "-");
    }

    #[test]
    fn repeated_probe_results_are_counted_once() {
        let mut stats = models::PingStats::new("test".to_string(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        let result = models::PingResult {
            target: "test".to_string(),
            target_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            seq: 1,
            bytes: 0,
            ttl: None,
            rtt: Duration::from_millis(10),
            status: models::ProbeStatus::Success(models::ResponseType::TcpOpen),
        };

        stats.record_sent(1);
        assert!(stats.update(&result));
        assert!(!stats.update(&result));

        assert_eq!(stats.transmitted, 1);
        assert_eq!(stats.received, 1);
        assert_eq!(stats.response_counts[&models::ResponseType::TcpOpen], 1);
        let (min, max, _, _, _) = stats.rtt_metrics().unwrap();
        assert!((min - 10.0).abs() < 1e-9);
        assert!((max - 10.0).abs() < 1e-9);
    }

    #[test]
    fn results_without_matching_send_are_not_settled() {
        let mut stats = models::PingStats::new("test".to_string(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        let result = models::PingResult {
            target: "test".to_string(),
            target_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            seq: 9,
            bytes: 0,
            ttl: None,
            rtt: Duration::from_millis(5),
            status: models::ProbeStatus::Success(models::ResponseType::IcmpEchoReply),
        };

        assert!(!stats.update(&result));
        assert_eq!(stats.received, 0);
        assert!(stats.rtt_metrics().is_none());
    }

    #[test]
    fn late_duplicates_after_out_of_order_settle_are_rejected() {
        let mut stats = models::PingStats::new("test".to_string(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        let result = |seq| models::PingResult {
            target: "test".to_string(),
            target_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            seq,
            bytes: 0,
            ttl: None,
            rtt: Duration::from_millis(seq),
            status: models::ProbeStatus::Success(models::ResponseType::IcmpEchoReply),
        };

        stats.record_sent(1);
        stats.record_sent(2);
        assert!(stats.update(&result(2)));
        assert!(stats.update(&result(1)));
        assert!(!stats.update(&result(1)));
        assert!(!stats.update(&result(2)));
        assert_eq!(stats.received, 2);
        let snapshot = stats.tui_stats();
        assert_eq!(snapshot.last_ms, Some(2.0));
        assert_eq!(snapshot.min_ms, Some(1.0));
        assert_eq!(snapshot.max_ms, Some(2.0));
        assert_eq!(snapshot.avg_ms, Some(1.5));
        assert_eq!(snapshot.sent, 2);
    }

    #[test]
    fn sent_probes_without_results_still_count_as_transmitted() {
        let mut stats = models::PingStats::new("test".to_string(), IpAddr::V4(Ipv4Addr::LOCALHOST));

        stats.record_sent(1);

        assert_eq!(stats.transmitted, 1);
        assert_eq!(stats.received, 0);
    }

    #[test]
    fn response_kinds_and_failures_are_counted_separately() {
        let mut stats = models::PingStats::new("test".to_string(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        let result = |seq, status| models::PingResult {
            target: "test".to_string(),
            target_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            seq,
            bytes: 0,
            ttl: None,
            rtt: if matches!(&status, models::ProbeStatus::Success(_)) {
                Duration::from_millis(seq)
            } else {
                Duration::ZERO
            },
            status,
        };

        stats.record_sent(1);
        stats.update(&result(
            1,
            models::ProbeStatus::Success(models::ResponseType::TcpClosed),
        ));
        stats.record_sent(2);
        stats.update(&result(
            2,
            models::ProbeStatus::Success(models::ResponseType::UdpPortUnreachable),
        ));
        stats.record_sent(3);
        stats.update(&result(3, models::ProbeStatus::Timeout));
        stats.record_sent(4);
        stats.update(&result(
            4,
            models::ProbeStatus::LocalError("send failed".to_string()),
        ));
        stats.record_sent(5);
        stats.update(&result(
            5,
            models::ProbeStatus::NetworkError {
                node: Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
                reason: "unreachable".to_string(),
            },
        ));

        assert_eq!(stats.transmitted, 5);
        assert_eq!(stats.received, 2);
        assert_eq!(stats.response_counts[&models::ResponseType::TcpClosed], 1);
        assert_eq!(
            stats.response_counts[&models::ResponseType::UdpPortUnreachable],
            1
        );
        assert_eq!(stats.local_failures, 1);
        assert_eq!(stats.network_errors, 1);
    }

    #[test]
    fn duplicate_targets_are_removed_in_input_order() {
        let targets = vec![
            "first.example".to_string(),
            "second.example".to_string(),
            "first.example".to_string(),
        ];

        assert_eq!(
            unique_targets(&targets),
            ["first.example", "second.example"]
        );
    }

    #[test]
    fn automatic_json_paths_follow_output_kind_and_targets() {
        let targets = vec!["example.com".to_string()];
        assert_eq!(
            automatic_json_path(JsonOutputKind::Ping, &targets),
            PathBuf::from("PingX-P-example.com.json")
        );
        assert_eq!(
            automatic_json_path(JsonOutputKind::Traceroute, &targets),
            PathBuf::from("PingX-R-example.com.json")
        );
        assert_eq!(
            automatic_json_path(JsonOutputKind::GeoIp, &targets),
            PathBuf::from("PingX-G-example.com.json")
        );
    }

    #[test]
    fn automatic_json_paths_count_unique_targets_and_sanitize_names() {
        let targets = vec![
            "https://example.com/a:b?c".to_string(),
            "[2001:db8::1]:443".to_string(),
            "https://example.com/a:b?c".to_string(),
        ];
        assert_eq!(
            automatic_json_path(JsonOutputKind::Ping, &targets),
            PathBuf::from("PingX-P-example.com+1.json")
        );

        assert_eq!(
            automatic_json_path(JsonOutputKind::Ping, &[]),
            PathBuf::from("PingX-P-target.json")
        );
        assert_eq!(
            automatic_json_path(JsonOutputKind::Ping, &["".to_string()]),
            PathBuf::from("PingX-P-target.json")
        );
    }

    #[test]
    fn automatic_json_paths_use_only_the_host_of_url_targets() {
        for (target, expected) in [
            ("https://example.com", "PingX-P-example.com.json"),
            (
                "https://example.com:8443/a/b?c=d#e",
                "PingX-P-example.com.json",
            ),
            ("HTTP://Example.com/path", "PingX-P-example.com.json"),
            ("http://[2001:db8::1]:8080/", "PingX-P-2001_db8__1.json"),
        ] {
            assert_eq!(
                automatic_json_path(JsonOutputKind::Ping, &[target.to_string()]),
                PathBuf::from(expected)
            );
        }

        let long_url = format!("https://example.com/{}", "a".repeat(300));
        assert_eq!(
            automatic_json_path(JsonOutputKind::Ping, &[long_url]),
            PathBuf::from("PingX-P-example.com.json")
        );
    }

    #[test]
    fn resolved_addresses_are_deduplicated_in_resolution_order() {
        let v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);

        assert_eq!(unique_addresses(vec![v6, v4, v6, v4]), [v6, v4]);
    }

    fn stats_with_rtts(address: &str, sent: u64, rtts: &[u64]) -> models::PingStats {
        stats_with_rtt_durations(
            address,
            sent,
            rtts.iter().map(|&rtt| Duration::from_millis(rtt)),
        )
    }

    fn stats_with_rtt_durations(
        address: &str,
        sent: u64,
        rtts: impl IntoIterator<Item = Duration>,
    ) -> models::PingStats {
        let address: IpAddr = address.parse().unwrap();
        let mut stats = models::PingStats::new(address.to_string(), address);
        let mut received = 0;
        for (seq, rtt) in (1..).zip(rtts) {
            received += 1;
            stats.record_sent(seq);
            stats.update(&models::PingResult {
                target: address.to_string(),
                target_addr: address,
                seq,
                bytes: 56,
                ttl: Some(64),
                rtt,
                status: models::ProbeStatus::Success(models::ResponseType::IcmpEchoReply),
            });
        }
        for seq in received + 1..=sent {
            stats.record_sent(seq);
        }
        stats
    }

    #[test]
    fn address_order_uses_loss_then_avg_then_mdev() {
        let stats = vec![
            stats_with_rtts("192.0.2.1", 2, &[5]),
            stats_with_rtts("192.0.2.2", 2, &[10, 20]),
            stats_with_rtts("192.0.2.3", 1, &[20]),
            stats_with_rtts("192.0.2.4", 1, &[10]),
            stats_with_rtts("192.0.2.5", 2, &[9, 11]),
        ];

        assert_eq!(
            address_order(&stats, crate::cli::SortMode::Default),
            [0, 1, 2, 3, 4]
        );
        assert_eq!(
            address_order(&stats, crate::cli::SortMode::Loss),
            [4, 3, 1, 2, 0]
        );
    }

    #[test]
    fn address_order_is_stable_and_uses_unrounded_metrics() {
        let stats = vec![
            stats_with_rtts("192.0.2.1", 1, &[1]),
            stats_with_rtts("192.0.2.2", 1, &[1]),
            stats_with_rtts("192.0.2.3", 1, &[0]),
        ];

        assert_eq!(address_order(&stats, crate::cli::SortMode::Loss), [2, 0, 1]);
    }

    #[test]
    fn address_order_compares_metrics_before_output_rounding() {
        let stats = vec![
            stats_with_rtt_durations("192.0.2.1", 1, [Duration::from_nanos(1_000_400)]),
            stats_with_rtt_durations("192.0.2.2", 1, [Duration::from_nanos(1_000_100)]),
        ];

        assert_eq!(address_order(&stats, crate::cli::SortMode::Loss), [1, 0]);
    }

    #[test]
    fn address_order_uses_loss_then_places_missing_rtt_last() {
        let stats = vec![
            stats_with_rtts("192.0.2.1", 1, &[]),
            stats_with_rtts("192.0.2.2", 1, &[0]),
            models::PingStats::new("192.0.2.3".to_string(), "192.0.2.3".parse().unwrap()),
        ];

        assert_eq!(address_order(&stats, crate::cli::SortMode::Loss), [1, 2, 0]);
    }

    #[tokio::test]
    async fn non_http_ping_keeps_all_resolved_addresses() {
        let v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);

        for protocol in [
            crate::cli::Protocol::Icmp,
            crate::cli::Protocol::Tcp(80),
            crate::cli::Protocol::Udp(33434),
        ] {
            assert_eq!(
                addresses_to_probe(vec![v6, v4, v6], &protocol)
                    .await
                    .unwrap(),
                [v6, v4]
            );
        }
    }

    #[test]
    fn json_groups_all_address_statistics_under_one_target() {
        let results = vec![json_result(
            "dual.example",
            &["2001:db8::10", "203.0.113.30"],
        )];
        let value: serde_json::Value =
            serde_json::from_str(&serialize_json_results(&results, false)).unwrap();

        assert!(value.is_object());
        assert_eq!(value["target"], "dual.example");
        assert!(value.get("sent").is_none());
        assert!(value.get("ip").is_none());
        assert_eq!(value["addresses"].as_array().unwrap().len(), 2);
        assert_eq!(value["addresses"][0]["ip"], "2001:db8::10");
        assert_eq!(value["addresses"][1]["ip"], "203.0.113.30");
        assert_eq!(value["addresses"][0]["sent"], 1);

        let value: serde_json::Value =
            serde_json::from_str(&serialize_json_results(&results, true)).unwrap();
        assert_eq!(value.as_array().unwrap().len(), 1);
        assert_eq!(value[0]["addresses"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn json_target_order_follows_the_first_address_in_sorted_order() {
        let stats = vec![
            stats_with_rtts("192.0.2.1", 1, &[20]),
            stats_with_rtts("192.0.2.2", 1, &[10]),
            stats_with_rtts("192.0.2.3", 1, &[30]),
        ];
        let pingers =
            ["slow.example", "fast.example", "slow.example"].map(|target| ScheduledPinger {
                target: target.to_string(),
                pinger: Arc::new(TestPinger),
            });
        let order = address_order(&stats, crate::cli::SortMode::Loss);
        let targets = ordered_targets(&pingers, &order);
        let addresses = order
            .iter()
            .filter(|&&index| pingers[index].target == "slow.example")
            .map(|&index| stats[index]._address)
            .collect::<Vec<_>>();

        assert_eq!(targets, ["fast.example", "slow.example"]);
        assert_eq!(
            addresses,
            [
                "192.0.2.1".parse::<IpAddr>().unwrap(),
                "192.0.2.3".parse::<IpAddr>().unwrap()
            ]
        );
    }

    struct TestPinger;

    #[async_trait::async_trait]
    impl Pinger for TestPinger {
        async fn probe(&self, _seq: u64) -> PingResult {
            unreachable!()
        }
    }

    #[test]
    fn scheduler_rotates_targets_and_counts_only_dispatched_probes() {
        let mut scheduler = ProbeScheduler::new(5);

        assert_eq!(scheduler.plan(None, 2), [0, 1]);
        scheduler.record_sent(0);
        scheduler.record_sent(1);
        assert_eq!(scheduler.plan(None, 2), [2, 3]);
        scheduler.record_sent(2);
        scheduler.record_sent(3);
        assert_eq!(scheduler.plan(None, 2), [4, 0]);
        scheduler.record_sent(4);
        scheduler.record_sent(0);

        assert_eq!(scheduler.plan(Some(2), 5), [1, 2, 3, 4]);
        for target in [1, 2, 3, 4] {
            scheduler.record_sent(target);
        }
        assert!(scheduler.all_reached(2));
        assert!(scheduler.plan(Some(2), 5).is_empty());
    }

    #[test]
    fn tui_ignores_count_and_deadline_limits() {
        let count = Some(3);
        let deadline = Some(Duration::from_secs(1));

        assert_eq!(probe_limits(count, deadline, true), (None, None));
        assert_eq!(probe_limits(count, deadline, false), (count, deadline));
        assert_eq!(probe_limits(None, None, false), (None, None));
    }

    #[test]
    fn tui_protocol_label_reports_mixed_targets() {
        let targets = ["example.com".to_string(), "example.com:443".to_string()];
        let protocols = HashMap::from([
            ("example.com".to_string(), crate::cli::Protocol::Icmp),
            (
                "example.com:443".to_string(),
                crate::cli::Protocol::Tcp(443),
            ),
        ]);

        assert_eq!(
            tui_protocol_label(targets.iter().take(1), &protocols),
            "ICMP"
        );
        assert_eq!(tui_protocol_label(targets.iter(), &protocols), "MIXED");
    }
}
