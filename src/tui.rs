use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Borders};
use ratatui::{Frame, Terminal};
use std::collections::BTreeMap;
use std::io::{self, Stdout};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

mod map;
mod ping;
mod trace;

use ping::draw_ping;
use trace::draw_trace;

const PRIMARY: Color = Color::Rgb(127, 166, 201);
const BORDER: Color = Color::Rgb(82, 109, 136);
const TEXT: Color = Color::Rgb(203, 213, 225);
const SECONDARY: Color = Color::Rgb(137, 151, 168);
const SUCCESS: Color = Color::Rgb(105, 198, 160);
const WARNING: Color = Color::Rgb(229, 188, 112);
const ERROR: Color = Color::Rgb(222, 128, 128);

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

fn panel(title: impl Into<String>) -> Block<'static> {
    Block::default()
        .title(title.into())
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .style(Style::default().fg(TEXT))
}

fn viewport(area: Rect) -> Rect {
    centered_area(area, cell_dimensions())
}

fn cell_dimensions() -> (f64, f64) {
    crossterm::terminal::window_size()
        .ok()
        .and_then(|size| {
            (size.width > 0 && size.height > 0 && size.columns > 0 && size.rows > 0).then_some((
                f64::from(size.width) / f64::from(size.columns),
                f64::from(size.height) / f64::from(size.rows),
            ))
        })
        .unwrap_or((1.0, 2.0))
}

fn centered_area(area: Rect, cell: (f64, f64)) -> Rect {
    let ratio = 1.6 * cell.1 / cell.0;
    let width = area
        .width
        .min((f64::from(area.height) * ratio).floor() as u16);
    let height = area.height.min((f64::from(width) / ratio).round() as u16);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn truncate(text: &str, width: u16) -> String {
    let width = usize::from(width);
    if text.width() <= width {
        return text.to_string();
    }
    if width <= 3 {
        return ".".repeat(width);
    }
    let mut result = String::new();
    let mut used = 0;
    for character in text.chars() {
        let columns = character.width().unwrap_or(0);
        if used + columns > width - 3 {
            break;
        }
        used += columns;
        result.push(character);
    }
    result.push_str("...");
    result
}

pub fn ping_target_label(target: &str, address: std::net::IpAddr, address_count: usize) -> String {
    if target.parse::<std::net::IpAddr>().is_ok() || target.parse::<std::net::SocketAddr>().is_ok()
    {
        address.to_string()
    } else if address_count > 1 {
        format!("{target} ({address})")
    } else {
        target.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_aspect_and_resize() {
        assert_eq!(
            centered_area(Rect::new(0, 0, 160, 50), (1.0, 2.0)),
            Rect::new(0, 0, 160, 50)
        );
        assert_eq!(
            centered_area(Rect::new(0, 0, 200, 40), (1.0, 2.0)),
            Rect::new(36, 0, 128, 40)
        );
        assert_eq!(
            centered_area(Rect::new(0, 0, 100, 50), (10.0, 20.0)),
            Rect::new(0, 9, 100, 31)
        );
    }

    #[test]
    fn target_labels_and_width() {
        let ip = "1.2.3.4".parse().unwrap();
        assert_eq!(ping_target_label("abc.com", ip, 2), "abc.com (1.2.3.4)");
        assert_eq!(ping_target_label("abc.com", ip, 1), "abc.com");
        assert_eq!(ping_target_label("1.2.3.4", ip, 1), "1.2.3.4");
        assert_eq!(truncate("abc.com (1.2.3.4)", 12), "abc.com (...");
        assert_eq!(truncate("中国abcde", 7), "中国...");
        assert_eq!(truncate("abc", 2), "..");
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum TuiEvent {
    PingSetup {
        target: String,
        protocol: String,
        addresses: Vec<String>,
        interval_secs: f64,
    },
    PingSent {
        index: usize,
        sequence: u64,
        stats: TuiPingStats,
    },
    PingProbe {
        index: usize,
        sequence: u64,
        rtt_ms: Option<f64>,
        stats: TuiPingStats,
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
        endpoint: Option<TuiTraceNode>,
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
    pub country: Option<String>,
    pub destination: bool,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct TuiPingStats {
    pub sent: u64,
    pub received: u64,
    pub min_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub avg_ms: Option<f64>,
    pub last_ms: Option<f64>,
    pub mdev_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub time_ms: f64,
}

#[derive(Default)]
struct PingState {
    target: String,
    protocol: String,
    addresses: Vec<String>,
    selected: usize,
    interval_secs: f64,
    status: String,
    samples: Vec<BTreeMap<u64, Option<f64>>>,
    stats: Vec<TuiPingStats>,
    latest: Vec<u64>,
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
    endpoint: Option<TuiTraceNode>,
    map_cache: std::cell::RefCell<Option<map::MapCache>>,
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
            state.samples = vec![BTreeMap::new(); addresses.len()];
            state.stats = vec![TuiPingStats::default(); addresses.len()];
            state.latest = vec![0; addresses.len()];
            state.addresses = addresses;
            state.interval_secs = interval_secs;
            state.status = "Probing".to_string();
        }
        TuiEvent::PingSent {
            index,
            sequence,
            stats,
        } => {
            record_sample(state, index, sequence, None);
            if let Some(current) = state.stats.get_mut(index) {
                *current = stats;
            }
        }
        TuiEvent::PingProbe {
            index,
            sequence,
            rtt_ms,
            stats,
        } => {
            record_sample(state, index, sequence, rtt_ms);
            if let Some(current) = state.stats.get_mut(index) {
                *current = stats;
            }
        }
        TuiEvent::Navigate(delta) => {
            state.selected = state
                .selected
                .saturating_add_signed(delta as isize)
                .min(state.addresses.len());
        }
        TuiEvent::Finished(error) => {
            state.status = error.unwrap_or_else(|| "Finished".to_string());
        }
        _ => {}
    }
}

fn record_sample(state: &mut PingState, index: usize, sequence: u64, rtt: Option<f64>) {
    if let Some(samples) = state.samples.get_mut(index) {
        state.latest[index] = state.latest[index].max(sequence);
        let first = state.latest[index].saturating_sub(29).max(1);
        if sequence >= first {
            samples.insert(sequence, rtt.filter(|rtt| rtt.is_finite() && *rtt >= 0.0));
        }
        *samples = samples.split_off(&first);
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
            state.status = "Probing".to_string();
        }
        TuiEvent::TraceUpdate {
            hops,
            sent_hops,
            endpoint,
        } => {
            state.hops = hops;
            state.sent_hops = sent_hops;
            state.endpoint = endpoint;
            let node_count = trace::row_count(state);
            state.selected = state.selected.min(node_count.saturating_sub(1));
        }
        TuiEvent::Navigate(delta) => {
            let node_count = trace::row_count(state);
            state.selected = state
                .selected
                .saturating_add_signed(delta as isize)
                .min(node_count.saturating_sub(1));
        }
        TuiEvent::Finished(error) => {
            state.status = error.unwrap_or_else(|| "Finished".to_string());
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
