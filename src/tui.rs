use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Style};
use ratatui::symbols::Marker;
use ratatui::text::Line as TextLine;
use ratatui::widgets::canvas::{Canvas, Map, MapResolution, Points};
use ratatui::widgets::{
    Axis, Block, Borders, Chart, Dataset, GraphType, List, ListItem, ListState, Paragraph,
};
use ratatui::{Frame, Terminal};
use std::collections::VecDeque;
use std::io::{self, Stdout};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum TuiEvent {
    PingSetup {
        target: String,
        protocol: String,
        addresses: Vec<String>,
        interval_secs: f64,
    },
    PingProbe {
        index: usize,
        sequence: u64,
        elapsed: f64,
        rtt_ms: Option<f64>,
        sent: u64,
        received: u64,
        avg_ms: Option<f64>,
        mdev_ms: Option<f64>,
        jitter_ms: Option<f64>,
    },
    TraceSetup {
        target: String,
        target_ip: String,
        protocol: String,
        max_hops: u8,
    },
    TraceUpdate {
        hops: Vec<TuiTraceHop>,
        sent_hops: u8,
    },
    #[serde(skip)]
    Navigate(i8),
    #[serde(skip)]
    Finished(Option<String>),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TuiTraceHop {
    pub ttl: u8,
    pub nodes: Vec<TuiTraceNode>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TuiTraceNode {
    pub ip: String,
    pub rtt_ms: f64,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
}

#[derive(Default)]
struct PingState {
    target: String,
    protocol: String,
    addresses: Vec<String>,
    selected: usize,
    interval_secs: f64,
    status: String,
    samples: Vec<VecDeque<(u64, f64, Option<f64>)>>,
    stats: Vec<PingStats>,
}

#[derive(Clone, Copy, Default)]
struct PingStats {
    sent: u64,
    received: u64,
    avg_ms: Option<f64>,
    mdev_ms: Option<f64>,
    jitter_ms: Option<f64>,
}

#[derive(Default)]
struct TraceState {
    target: String,
    target_ip: String,
    protocol: String,
    max_hops: u8,
    sent_hops: u8,
    status: String,
    selected: usize,
    hops: Vec<TuiTraceHop>,
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<(Self, TuiTerminal)> {
        crossterm::terminal::enable_raw_mode().context("enable terminal raw mode")?;
        if let Err(error) =
            crossterm::execute!(io::stdout(), crossterm::terminal::EnterAlternateScreen)
        {
            let _ = crossterm::terminal::disable_raw_mode();
            return Err(error).context("enter alternate terminal screen");
        }
        let guard = Self;
        let terminal =
            Terminal::new(CrosstermBackend::new(io::stdout())).context("initialize terminal UI")?;
        Ok((guard, terminal))
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
        let _ = crossterm::execute!(io::stdout(), crossterm::terminal::LeaveAlternateScreen);
    }
}

pub async fn run_ping<T: Send + 'static>(
    mut updates: mpsc::Receiver<TuiEvent>,
    mut task: JoinHandle<Result<T>>,
    cancel: watch::Sender<bool>,
) -> Result<T> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;
    let mut state = PingState::default();
    run_loop(
        &mut terminal,
        &mut task,
        &mut updates,
        &cancel,
        &mut state,
        draw_ping,
        update_ping,
    )
    .await
}

fn update_ping(state: &mut PingState, event: TuiEvent) {
    match event {
        TuiEvent::PingSetup {
            target,
            protocol,
            addresses,
            interval_secs,
        } => {
            state.target = target;
            state.protocol = protocol;
            state.samples = (0..addresses.len()).map(|_| VecDeque::new()).collect();
            state.stats = vec![PingStats::default(); addresses.len()];
            state.addresses = addresses;
            state.interval_secs = interval_secs;
            state.status = "探测中".to_string();
        }
        TuiEvent::PingProbe {
            index,
            sequence,
            elapsed,
            rtt_ms,
            sent,
            received,
            avg_ms,
            mdev_ms,
            jitter_ms,
        } => {
            if let Some(samples) = state.samples.get_mut(index) {
                samples.push_back((sequence, elapsed, rtt_ms));
                samples.make_contiguous().sort_by_key(|sample| sample.0);
                while samples.len() > 10 {
                    samples.pop_front();
                }
            }
            if let Some(stats) = state.stats.get_mut(index) {
                *stats = PingStats {
                    sent,
                    received,
                    avg_ms,
                    mdev_ms,
                    jitter_ms,
                };
            }
        }
        TuiEvent::Navigate(delta) => {
            state.selected = state
                .selected
                .saturating_add_signed(delta as isize)
                .min(state.addresses.len().saturating_sub(1));
        }
        TuiEvent::Finished(error) => {
            state.status = error.unwrap_or_else(|| "探测已结束".to_string());
        }
        _ => {}
    }
}

pub async fn run_trace<T: Send + 'static>(
    mut updates: mpsc::Receiver<TuiEvent>,
    mut task: JoinHandle<Result<T>>,
    cancel: watch::Sender<bool>,
) -> Result<T> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;
    let mut state = TraceState::default();
    run_loop(
        &mut terminal,
        &mut task,
        &mut updates,
        &cancel,
        &mut state,
        draw_trace,
        update_trace,
    )
    .await
}

fn update_trace(state: &mut TraceState, event: TuiEvent) {
    match event {
        TuiEvent::TraceSetup {
            target,
            target_ip,
            protocol,
            max_hops,
        } => {
            state.target = target;
            state.target_ip = target_ip;
            state.protocol = protocol;
            state.max_hops = max_hops;
            state.status = "探测中".to_string();
        }
        TuiEvent::TraceUpdate { hops, sent_hops } => {
            state.hops = hops;
            state.sent_hops = sent_hops;
            let node_count: usize = state.hops.iter().map(|hop| hop.nodes.len().max(1)).sum();
            state.selected = state.selected.min(node_count.saturating_sub(1));
        }
        TuiEvent::Navigate(delta) => {
            let node_count: usize = state.hops.iter().map(|hop| hop.nodes.len().max(1)).sum();
            state.selected = state
                .selected
                .saturating_add_signed(delta as isize)
                .min(node_count.saturating_sub(1));
        }
        TuiEvent::Finished(error) => {
            state.status = error.unwrap_or_else(|| "探测已结束".to_string());
        }
        _ => {}
    }
}

async fn run_loop<S, T: Send + 'static>(
    terminal: &mut TuiTerminal,
    task: &mut JoinHandle<Result<T>>,
    updates: &mut mpsc::Receiver<TuiEvent>,
    cancel: &watch::Sender<bool>,
    state: &mut S,
    mut draw: impl FnMut(&mut Frame, &S),
    mut apply: impl FnMut(&mut S, TuiEvent),
) -> Result<T>
where
    S: Sized,
{
    let mut ticker = tokio::time::interval(Duration::from_millis(50));
    let mut complete = false;
    let mut close_when_complete = false;
    let mut task_result = None;
    'ui: loop {
        terminal
            .draw(|frame| draw(frame, state))
            .context("draw terminal UI")?;
        tokio::select! {
            joined = &mut *task, if !complete => {
                let result = joined.context("run probe session")?;
                while let Ok(update) = updates.try_recv() {
                    apply(state, update);
                }
                apply(state, TuiEvent::Finished(result.as_ref().err().map(ToString::to_string)));
                task_result = Some(result);
                complete = true;
                if close_when_complete { break; }
            }
            update = updates.recv(), if !complete => {
                if let Some(update) = update { apply(state, update); }
            }
            _ = ticker.tick() => {
                while event::poll(Duration::ZERO).context("poll terminal input")? {
                    if let Event::Key(key) = event::read().context("read terminal input")?
                        && key.kind == KeyEventKind::Press
                    {
                        if key.code == KeyCode::Char('q') {
                            if complete { break 'ui; }
                            let _ = cancel.send(true);
                            close_when_complete = true;
                        } else if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                            if !complete { let _ = cancel.send(true); }
                        } else {
                            match key.code {
                                KeyCode::Left => apply(state, TuiEvent::Navigate(-1)),
                                KeyCode::Right => apply(state, TuiEvent::Navigate(1)),
                                KeyCode::Up => apply(state, TuiEvent::Navigate(-1)),
                                KeyCode::Down => apply(state, TuiEvent::Navigate(1)),
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
    }
    task_result.expect("the UI exits after the probe task finishes")
}

fn draw_ping(frame: &mut Frame, state: &PingState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(3),
        ])
        .split(frame.area());
    frame.render_widget(
        Paragraph::new(format!(
            "PINGX  PING  {}  {}  {}",
            state.target, state.protocol, state.status
        ))
        .block(Block::default().borders(Borders::ALL)),
        chunks[0],
    );
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(30), Constraint::Percentage(70)])
        .split(chunks[1]);
    let address_items = state
        .addresses
        .iter()
        .enumerate()
        .map(|(index, address)| {
            let label = if index == state.selected {
                format!("> {address}")
            } else {
                format!("  {address}")
            };
            ListItem::new(label)
        })
        .collect::<Vec<_>>();
    let mut address_list = ListState::default().with_selected(Some(state.selected));
    frame.render_stateful_widget(
        List::new(address_items).block(Block::default().title("地址").borders(Borders::ALL)),
        body[0],
        &mut address_list,
    );

    let content = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(72), Constraint::Percentage(28)])
        .split(body[1]);
    let samples = state
        .samples
        .get(state.selected)
        .cloned()
        .unwrap_or_default();
    let mut series = Vec::<Vec<(f64, f64)>>::new();
    let mut points = Vec::new();
    for (_, elapsed, rtt) in &samples {
        if let Some(rtt) = rtt {
            points.push((*elapsed, *rtt));
        } else if !points.is_empty() {
            series.push(std::mem::take(&mut points));
        }
    }
    if !points.is_empty() {
        series.push(points);
    }
    let datasets = series
        .iter()
        .enumerate()
        .map(|(index, points)| {
            Dataset::default()
                .name(if index == 0 { "RTT" } else { "" })
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(Color::Cyan))
                .data(points)
        })
        .collect::<Vec<_>>();
    let first_elapsed = samples.front().map_or(0.0, |sample| sample.1);
    let last_elapsed = samples.back().map_or(first_elapsed, |sample| sample.1);
    let span = (last_elapsed - first_elapsed).max(state.interval_secs);
    let padding = (span * 0.05).max(0.1);
    let x_min = (first_elapsed - padding).max(0.0);
    let x_max = (last_elapsed + padding).max(x_min + 0.1);
    let ymax = series
        .iter()
        .flatten()
        .map(|point| point.1)
        .fold(1.0, f64::max)
        * 1.2;
    frame.render_widget(
        Chart::new(datasets)
            .block(
                Block::default()
                    .title("最近 10 次延迟 · ms / 发送时间")
                    .borders(Borders::ALL),
            )
            .x_axis(Axis::default().bounds([x_min, x_max]).labels(vec![
                TextLine::from(format!("-{span:.2}s")),
                TextLine::from(format!("-{:.2}s", span / 2.0)),
                TextLine::from("现在"),
            ]))
            .y_axis(Axis::default().bounds([0.0, ymax]).labels(vec![
                TextLine::from("0"),
                TextLine::from(format!("{:.2}", ymax / 2.0)),
                TextLine::from(format!("{ymax:.2}")),
            ])),
        content[0],
    );
    let stats = state.stats.get(state.selected).copied().unwrap_or_default();
    let text = format!(
        "发送 {}   接收 {}   丢包 {:.1}%   平均 {} ms   MDEV {} ms   抖动 {} ms",
        stats.sent,
        stats.received,
        if stats.sent == 0 {
            0.0
        } else {
            (stats.sent - stats.received) as f64 * 100.0 / stats.sent as f64
        },
        format_metric(stats.avg_ms),
        format_metric(stats.mdev_ms),
        format_metric(stats.jitter_ms)
    );
    frame.render_widget(
        Paragraph::new(text).block(Block::default().title("累计统计").borders(Borders::ALL)),
        content[1],
    );
    frame.render_widget(
        Paragraph::new(format!(
            "←/→ 切换地址   q 退出   Ctrl+C 停止探测   -i {:.2}s",
            state.interval_secs
        ))
        .block(Block::default().borders(Borders::ALL)),
        chunks[2],
    );
}

fn draw_trace(frame: &mut Frame, state: &TraceState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(3),
        ])
        .split(frame.area());
    frame.render_widget(
        Paragraph::new(format!(
            "PINGX  TRACEROUTE  {}  {}  {}",
            state.target, state.target_ip, state.status
        ))
        .block(Block::default().borders(Borders::ALL)),
        chunks[0],
    );
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(72), Constraint::Percentage(28)])
        .split(chunks[1]);
    let points = state
        .hops
        .iter()
        .flat_map(|hop| {
            hop.nodes
                .iter()
                .filter_map(|node| Some((node.longitude?, node.latitude?)))
        })
        .collect::<Vec<_>>();
    let route = trace_route(&state.hops);
    let canvas = Canvas::default()
        .block(
            Block::default()
                .title(format!(
                    "路由地图 · {} · {}/{} 跳",
                    state.protocol, state.sent_hops, state.max_hops
                ))
                .borders(Borders::ALL),
        )
        .x_bounds([-180.0, 180.0])
        .y_bounds([-90.0, 90.0])
        .paint(|context| {
            context.draw(&Map {
                resolution: MapResolution::Low,
                color: Color::DarkGray,
            });
            for pair in route.windows(2) {
                let (from_ttl, from_lon, from_lat) = pair[0];
                let (to_ttl, to_lon, to_lat) = pair[1];
                if (to_lon - from_lon).abs() > 180.0 {
                    let adjusted_to_lon = if to_lon < from_lon {
                        to_lon + 360.0
                    } else {
                        to_lon - 360.0
                    };
                    let edge = if adjusted_to_lon > from_lon {
                        180.0
                    } else {
                        -180.0
                    };
                    let ratio = (edge - from_lon) / (adjusted_to_lon - from_lon);
                    let edge_lat = from_lat + (to_lat - from_lat) * ratio;
                    context.draw(&ratatui::widgets::canvas::Line {
                        x1: from_lon,
                        y1: from_lat,
                        x2: edge,
                        y2: edge_lat,
                        color: Color::Cyan,
                    });
                    context.draw(&ratatui::widgets::canvas::Line {
                        x1: -edge,
                        y1: edge_lat,
                        x2: to_lon,
                        y2: to_lat,
                        color: Color::Cyan,
                    });
                } else {
                    context.draw(&ratatui::widgets::canvas::Line {
                        x1: from_lon,
                        y1: from_lat,
                        x2: to_lon,
                        y2: to_lat,
                        color: Color::Cyan,
                    });
                }
                let longitude_delta = (to_lon - from_lon + 540.0) % 360.0 - 180.0;
                let arrow = if longitude_delta.abs() >= (to_lat - from_lat).abs() {
                    if longitude_delta >= 0.0 { "→" } else { "←" }
                } else if to_lat >= from_lat {
                    "↑"
                } else {
                    "↓"
                };
                context.print(to_lon, to_lat, arrow);
                if to_ttl > from_ttl + 1 {
                    context.print(
                        to_lon,
                        to_lat - 4.0,
                        format!("{}→{} / Δ{}", from_ttl, to_ttl, to_ttl - from_ttl),
                    );
                }
            }
            context.draw(&Points {
                coords: &points,
                color: Color::Yellow,
            });
        });
    frame.render_widget(canvas, body[0]);
    let mut items = Vec::new();
    let mut previous_located = None;
    let mut node_index = 0;
    let mut selected_row = None;
    for hop in &state.hops {
        if hop.nodes.is_empty() {
            if node_index == state.selected {
                selected_row = Some(items.len());
            }
            node_index += 1;
            items.push(ListItem::new(format!("{:>2}  *  超时", hop.ttl)));
        } else {
            for node in &hop.nodes {
                if node_index == state.selected {
                    selected_row = Some(items.len());
                }
                node_index += 1;
                let location = if node.latitude.is_some() && node.longitude.is_some() {
                    "●"
                } else {
                    "○"
                };
                items.push(ListItem::new(format!(
                    "{:>2}  {location} {}  {:.1}ms",
                    hop.ttl, node.ip, node.rtt_ms
                )));
            }
            if hop
                .nodes
                .iter()
                .any(|node| node.latitude.is_some() && node.longitude.is_some())
            {
                if let Some(previous) = previous_located
                    && hop.ttl > previous + 1
                {
                    items.push(
                        ListItem::new(format!(
                            "   ↳ TTL {previous} → {} · 间隔 {} 跳",
                            hop.ttl,
                            hop.ttl - previous
                        ))
                        .style(Style::default().fg(Color::Yellow)),
                    );
                }
                previous_located = Some(hop.ttl);
            }
        }
    }
    let mut node_list = ListState::default().with_selected(selected_row);
    frame.render_stateful_widget(
        List::new(items)
            .highlight_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            )
            .block(Block::default().title("路由节点").borders(Borders::ALL)),
        body[1],
        &mut node_list,
    );
    frame.render_widget(
        Paragraph::new("↑/↓ 选择节点   q 退出   Ctrl+C 停止探测")
            .block(Block::default().borders(Borders::ALL)),
        chunks[2],
    );
}

fn trace_route(hops: &[TuiTraceHop]) -> Vec<(u8, f64, f64)> {
    hops.iter()
        .filter_map(|hop| {
            hop.nodes
                .iter()
                .filter(|node| node.latitude.is_some() && node.longitude.is_some())
                .min_by(|left, right| left.rtt_ms.total_cmp(&right.rtt_ms))
                .map(|node| (hop.ttl, node.longitude.unwrap(), node.latitude.unwrap()))
        })
        .collect()
}

fn format_metric(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| "-".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_state_keeps_only_the_latest_ten_results_in_sequence_order() {
        let mut state = PingState::default();
        update_ping(
            &mut state,
            TuiEvent::PingSetup {
                target: "example.com".to_string(),
                protocol: "ICMP".to_string(),
                addresses: vec!["192.0.2.1".to_string()],
                interval_secs: 1.0,
            },
        );

        for sequence in (1..=12).rev() {
            update_ping(
                &mut state,
                TuiEvent::PingProbe {
                    index: 0,
                    sequence,
                    elapsed: sequence as f64,
                    rtt_ms: Some(sequence as f64),
                    sent: sequence,
                    received: sequence,
                    avg_ms: Some(sequence as f64),
                    mdev_ms: Some(0.0),
                    jitter_ms: Some(0.0),
                },
            );
        }

        let sequences = state.samples[0]
            .iter()
            .map(|sample| sample.0)
            .collect::<Vec<_>>();
        assert_eq!(sequences, (3..=12).collect::<Vec<_>>());
    }

    #[test]
    fn trace_route_skips_missing_hops_and_chooses_the_fastest_located_node() {
        let node = |rtt_ms, latitude, longitude| TuiTraceNode {
            ip: "192.0.2.1".to_string(),
            rtt_ms,
            latitude,
            longitude,
        };
        let hops = vec![
            TuiTraceHop {
                ttl: 1,
                nodes: vec![node(3.0, Some(0.0), Some(0.0))],
            },
            TuiTraceHop {
                ttl: 2,
                nodes: vec![],
            },
            TuiTraceHop {
                ttl: 3,
                nodes: vec![
                    node(1.0, None, None),
                    node(5.0, Some(10.0), Some(20.0)),
                    node(2.0, Some(30.0), Some(40.0)),
                ],
            },
        ];
        assert_eq!(trace_route(&hops), vec![(1, 0.0, 0.0), (3, 40.0, 30.0)]);
    }

    #[test]
    fn trace_navigation_reaches_and_displays_nodes_beyond_the_visible_list() {
        let nodes = (0..20)
            .map(|index| TuiTraceNode {
                ip: format!("192.0.2.{index}"),
                rtt_ms: 1.0,
                latitude: None,
                longitude: None,
            })
            .collect();
        let mut state = TraceState::default();
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![TuiTraceHop { ttl: 1, nodes }],
                sent_hops: 1,
            },
        );
        for _ in 0..19 {
            update_trace(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 19);

        let backend = ratatui::backend::TestBackend::new(100, 15);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("192.0.2.19"));
    }

    #[test]
    fn trace_map_renders_arrow_and_gap_for_missing_hop() {
        let node = |ip: &str, latitude, longitude| TuiTraceNode {
            ip: ip.to_string(),
            rtt_ms: 1.0,
            latitude: Some(latitude),
            longitude: Some(longitude),
        };
        let state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("192.0.2.1", 20.0, -100.0)],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![],
                },
                TuiTraceHop {
                    ttl: 3,
                    nodes: vec![node("192.0.2.3", 40.0, 40.0)],
                },
            ],
            ..TraceState::default()
        };
        let backend = ratatui::backend::TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains('→'));
        assert!(text.contains("Δ2"));
    }
}
