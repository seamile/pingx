use anyhow::{Context, Result};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    MouseButton, MouseEventKind,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use std::collections::BTreeMap;
use std::io::{self, Stdout};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

mod geoip;
mod location;
mod map;
mod map_effect;
mod notification;
mod ping;
mod trace;

use geoip::draw_geoip;
use notification::Notifications;
use ping::draw_ping;
use trace::draw_trace;

const PRIMARY: Color = Color::Rgb(127, 166, 201);
const PANEL_TITLE: Color = Color::Rgb(185, 215, 238);
const BORDER: Color = Color::Rgb(82, 109, 136);
const TEXT: Color = Color::Rgb(203, 213, 225);
const SECONDARY: Color = Color::Rgb(137, 151, 168);
const SUCCESS: Color = Color::Rgb(105, 198, 160);
const WARNING: Color = Color::Rgb(229, 188, 112);
const START: Color = Color::Rgb(52, 211, 153);
const DESTINATION: Color = Color::Rgb(248, 113, 113);
const INTERMEDIATE: Color = Color::Rgb(250, 204, 21);
const ROUTE: Color = Color::Rgb(251, 146, 60);
const FLOW: Color = Color::Rgb(255, 214, 102);
const PING_FRAME_INTERVAL: Duration = Duration::from_millis(100);
const MIN_TERMINAL_WIDTH: u16 = 76;
const MIN_TERMINAL_HEIGHT: u16 = 24;

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

fn panel(title: impl Into<String>) -> Block<'static> {
    let title = title.into();
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .style(Style::default().fg(TEXT))
        .padding(Padding::horizontal(1));
    if !title.is_empty() {
        block = block.title(Line::from(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(PANEL_TITLE)
                .add_modifier(Modifier::BOLD),
        )));
    }
    block
}

fn bar_panel() -> Block<'static> {
    panel("")
}

fn viewport(area: Rect) -> Rect {
    fitted_area(area, cell_dimensions())
}

fn draw_minimum_size_notice(frame: &mut Frame) -> bool {
    let area = frame.area();
    if area.width >= MIN_TERMINAL_WIDTH && area.height >= MIN_TERMINAL_HEIGHT {
        return false;
    }
    let width = area.width.saturating_sub(2).clamp(1, 60);
    let height = area.height.min(5);
    let notice = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(format!(
            "Resize to at least {MIN_TERMINAL_WIDTH}x{MIN_TERMINAL_HEIGHT}\nCurrent size: {}x{}",
            area.width, area.height
        ))
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .block(panel("Terminal too small")),
        notice,
    );
    true
}

#[cfg(test)]
fn cell_dimensions() -> (f64, f64) {
    (1.0, 2.0)
}

#[cfg(not(test))]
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

fn fitted_area(area: Rect, cell: (f64, f64)) -> Rect {
    let ratio = 1.6 * cell.1 / cell.0;
    let width = area
        .width
        .min((f64::from(area.height) * ratio).floor() as u16);
    let height = area.height.min((f64::from(width) / ratio).round() as u16);
    Rect::new(area.x + (area.width - width) / 2, area.y, width, height)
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

fn trace_target_label(target: &str, address: &str) -> String {
    address.parse().map_or_else(
        |_| format!("{target} ({address})"),
        |address| crate::utils::target_label(target, address),
    )
}

fn draw_header(
    frame: &mut Frame,
    area: Rect,
    mode: &str,
    details: &[String],
    status: &str,
    right: Option<String>,
) {
    let block = bar_panel();
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let right_width = right.as_ref().map(|text| text.width() as u16).unwrap_or(0);
    let columns =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)]).split(inner);
    let mut spans = vec![Span::styled(
        mode.to_string(),
        Style::default().fg(PRIMARY).add_modifier(Modifier::BOLD),
    )];
    for detail in details {
        spans.push(Span::raw(format!("  {detail}")));
    }
    spans.push(Span::raw(format!("  {status}")));
    frame.render_widget(Paragraph::new(Line::from(spans)), columns[0]);
    if let Some(right) = right {
        frame.render_widget(
            Paragraph::new(right).alignment(Alignment::Right),
            columns[1],
        );
    }
}

fn draw_footer(frame: &mut Frame, area: Rect, shortcuts: &[(&str, &str)]) {
    let mut spans = Vec::new();
    for (index, (key, action)) in shortcuts.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(
            (*key).to_string(),
            Style::default().fg(PRIMARY).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::raw(format!(" {action}")));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).block(bar_panel()), area);
}

fn is_exit_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    #[test]
    fn visual_aspect_and_resize() {
        assert_eq!(
            fitted_area(Rect::new(0, 0, 160, 50), (1.0, 2.0)),
            Rect::new(0, 0, 160, 50)
        );
        assert_eq!(
            fitted_area(Rect::new(0, 0, 200, 40), (1.0, 2.0)),
            Rect::new(36, 0, 128, 40)
        );
        assert_eq!(
            fitted_area(Rect::new(0, 0, 100, 50), (10.0, 20.0)),
            Rect::new(0, 0, 100, 31)
        );
        assert_eq!(
            fitted_area(Rect::new(10, 5, 100, 50), (10.0, 20.0)),
            Rect::new(10, 5, 100, 31)
        );
    }

    #[test]
    fn small_terminal_explains_the_minimum_size() {
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(60, 18)).unwrap();
        terminal
            .draw(|frame| assert!(draw_minimum_size_notice(frame)))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Terminal too small"));
        assert!(text.contains("Resize to at least 76x24"));
        assert!(text.contains("Current size: 60x18"));

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(75, 24)).unwrap();
        terminal
            .draw(|frame| assert!(draw_minimum_size_notice(frame)))
            .unwrap();

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(76, 24)).unwrap();
        terminal
            .draw(|frame| assert!(!draw_minimum_size_notice(frame)))
            .unwrap();

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(79, 24)).unwrap();
        terminal
            .draw(|frame| assert!(!draw_minimum_size_notice(frame)))
            .unwrap();
    }

    #[test]
    fn target_labels_and_width() {
        let ip = "1.2.3.4".parse().unwrap();
        assert_eq!(
            crate::utils::target_label("abc.com", ip),
            "abc.com (1.2.3.4)"
        );
        assert_eq!(crate::utils::target_label("qq.com", ip), "qq.com (1.2.3.4)");
        assert_eq!(crate::utils::target_label("1.2.3.4", ip), "1.2.3.4");
        assert_eq!(crate::utils::target_label("1.2.3.4:443", ip), "1.2.3.4:443");
        assert_eq!(
            crate::utils::target_label("[::1]:443", "::1".parse().unwrap()),
            "[::1]:443"
        );
        assert_eq!(truncate("abc.com (1.2.3.4)", 12), "abc.com (...");
        assert_eq!(truncate("中国abcde", 7), "中国...");
        assert_eq!(truncate("abc", 2), "..");
    }

    #[test]
    fn panel_titles_are_bold_and_bars_are_padded() {
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(30, 9)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new("content").block(panel("Title")),
                    Rect::new(0, 0, 30, 3),
                );
                frame.render_widget(
                    Paragraph::new("content").block(bar_panel()),
                    Rect::new(0, 3, 30, 3),
                );
                draw_footer(frame, Rect::new(0, 6, 30, 3), &[("q/esc", "quit")]);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let title = (0..30)
            .map(|column| buffer[(column, 0)].symbol())
            .collect::<String>();
        assert!(title.contains(" Title "));
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == "T" && cell.modifier.contains(Modifier::BOLD))
        );
        assert_eq!(buffer[(2, 0)].fg, PANEL_TITLE);
        assert_eq!(buffer[(1, 1)].symbol(), " ");
        assert_eq!(buffer[(2, 1)].symbol(), "c");
        assert_eq!(buffer[(28, 1)].symbol(), " ");
        assert_eq!(buffer[(1, 4)].symbol(), " ");
        assert_eq!(buffer[(2, 4)].symbol(), "c");
        assert_eq!(buffer[(28, 4)].symbol(), " ");
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == "q" && cell.fg == PRIMARY)
        );
        assert!(!buffer.content().iter().any(|cell| cell.symbol() == "C"));
    }

    #[test]
    fn escape_and_q_are_exit_keys() {
        assert!(is_exit_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(is_exit_key(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::NONE
        )));
        assert!(!is_exit_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
    }

    #[test]
    fn geo_coordinates_keep_longitude_and_latitude_in_their_own_fields() {
        let coordinates = TuiGeoCoordinates::from_lookup((-33.9, 151.2));
        assert_eq!(coordinates.latitude, -33.9);
        assert_eq!(coordinates.longitude, 151.2);
    }

    #[test]
    fn ping_setup_without_sort_field_is_compatible_with_old_helpers() {
        let event = serde_json::from_str::<TuiEvent>(
            r#"{"PingSetup":{"target":"127.0.0.1","protocol":"ICMP","addresses":["127.0.0.1"],"interval_secs":1.0}}"#,
        )
        .unwrap();

        let TuiEvent::PingSetup {
            sort_mode,
            locations,
            ..
        } = event
        else {
            panic!("expected a PingSetup event");
        };
        assert_eq!(sort_mode, crate::cli::SortMode::Default);
        assert!(locations.is_empty());
    }

    fn ping_setup(addresses: &[&str]) -> TuiEvent {
        TuiEvent::PingSetup {
            target: "example.com".into(),
            protocol: "ICMP".into(),
            addresses: addresses.iter().map(ToString::to_string).collect(),
            interval_secs: 1.0,
            sort_mode: crate::cli::SortMode::Default,
            locations: vec![None; addresses.len()],
        }
    }

    #[test]
    fn ping_selection_carries_over_and_clamps() {
        let mut app = PingGeoIpApp {
            mode: AppMode::Ping,
            ping: PingState::default(),
            geoip: GeoIpState::default(),
            session: None,
            session_done: false,
            ping_selection: Some(Selection {
                selected: 1,
                show_all: false,
            }),
            geoip_selection: None,
            geoip_loader: None,
            prompt: None,
        };
        apply_event(&mut app, ping_setup(&["a", "b", "c"]));
        assert_eq!(app.ping.selected, 1);
        assert!(!app.ping.show_all);

        app.ping_selection = Some(Selection {
            selected: 8,
            show_all: true,
        });
        apply_event(&mut app, ping_setup(&["a", "b", "c"]));
        assert_eq!(app.ping.selected, 2);
        assert!(app.ping.show_all);

        app.ping_selection = Some(Selection {
            selected: 4,
            show_all: true,
        });
        apply_event(&mut app, ping_setup(&["a"]));
        assert_eq!(app.ping.selected, 0);
        assert!(!app.ping.show_all);
    }

    #[test]
    fn geoip_selection_carries_over_and_clamps() {
        let target = |label: &str| TuiGeoIpTarget {
            label: label.to_string(),
            location: None,
            country_code: None,
            coordinates: None,
        };
        let mut state = geoip_state(vec![target("a"), target("b")]);
        apply_geoip_selection(
            &mut state,
            Selection {
                selected: 5,
                show_all: false,
            },
        );
        assert_eq!(state.selected, 1);
        assert!(!state.show_all);

        apply_geoip_selection(
            &mut state,
            Selection {
                selected: 0,
                show_all: true,
            },
        );
        assert_eq!(state.selected, 0);
        assert!(state.show_all);
    }

    #[test]
    fn geoip_targets_extract_domains_from_urls_and_ports() {
        use clap::Parser;
        let cli = crate::cli::Cli::try_parse_from([
            "pingx",
            "https://example.com/path",
            "1.2.3.4:443",
            "example.org:80",
        ])
        .unwrap();
        assert_eq!(
            geoip_hosts(&cli),
            vec![
                "example.com".to_string(),
                "1.2.3.4".to_string(),
                "example.org".to_string(),
            ]
        );
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum TuiEvent {
    PingSetup {
        target: String,
        protocol: String,
        addresses: Vec<String>,
        interval_secs: f64,
        #[serde(default)]
        sort_mode: crate::cli::SortMode,
        #[serde(default)]
        locations: Vec<Option<String>>,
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
    Mouse {
        column: u16,
        row: u16,
        width: u16,
        height: u16,
    },
    #[serde(skip)]
    ToggleAll,
    #[serde(skip)]
    ToggleSort,
    #[serde(skip)]
    Tick,
    #[serde(skip)]
    Finished(Option<String>),
    Error(String),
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

#[derive(Debug, Clone)]
pub struct TuiGeoCoordinates {
    pub longitude: f64,
    pub latitude: f64,
}

impl TuiGeoCoordinates {
    /// `GeoIpManager::lookup_coordinates` returns `(latitude, longitude)`.
    pub fn from_lookup((latitude, longitude): (f64, f64)) -> Self {
        Self {
            longitude,
            latitude,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TuiGeoIpTarget {
    pub label: String,
    pub location: Option<String>,
    pub country_code: Option<String>,
    pub coordinates: Option<TuiGeoCoordinates>,
}

impl TuiGeoIpTarget {
    pub fn from_record(
        label: String,
        record: crate::geoip::GeoRecord,
        country_code: Option<String>,
        coordinates: Option<TuiGeoCoordinates>,
    ) -> Self {
        Self {
            label,
            location: crate::geoip::location_label(&record),
            country_code,
            coordinates,
        }
    }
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
    protocol: String,
    addresses: Vec<String>,
    locations: Vec<Option<String>>,
    selected: usize,
    show_all: bool,
    display_order: Vec<usize>,
    sort_mode: crate::cli::SortMode,
    interval_secs: f64,
    status: String,
    started_at: Option<Instant>,
    elapsed_ms: f64,
    samples: Vec<BTreeMap<u64, Option<f64>>>,
    stats: Vec<TuiPingStats>,
    settled: Vec<u64>,
    latest: Vec<u64>,
    notifications: Notifications,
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
    pulse: bool,
    ripple_selected: Option<(Option<u8>, String)>,
    ripple_started_at: Option<Instant>,
    flow_route: Vec<(f64, f64)>,
    flow_started_at: Option<Instant>,
    hops: Vec<TuiTraceHop>,
    endpoint: Option<TuiTraceNode>,
    map_cache: std::cell::RefCell<Option<map::MapCache>>,
    map_view_cache: std::cell::RefCell<Option<map::ViewCache>>,
    notifications: Notifications,
}

#[derive(Default)]
struct GeoIpState {
    targets: Vec<TuiGeoIpTarget>,
    selected: usize,
    show_all: bool,
    status: String,
    pulse: bool,
    ripple_selected: Option<usize>,
    ripple_started_at: Option<Instant>,
    map_cache: std::cell::RefCell<Option<map::MapCache>>,
    map_view_cache: std::cell::RefCell<Option<map::ViewCache>>,
    notifications: Notifications,
}

struct TuiLoopState<'a, S> {
    state: &'a mut S,
    frame_interval: Duration,
}

type PanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync + 'static>;

struct TerminalGuard {
    previous_panic_hook: Arc<Mutex<Option<PanicHook>>>,
}

fn restore_terminal() {
    let _ = crossterm::execute!(
        io::stdout(),
        DisableMouseCapture,
        crossterm::terminal::LeaveAlternateScreen
    );
    let _ = crossterm::terminal::disable_raw_mode();
}

impl TerminalGuard {
    fn enter() -> Result<(Self, TuiTerminal)> {
        crossterm::terminal::enable_raw_mode().context("enable terminal raw mode")?;
        if let Err(error) = crossterm::execute!(
            io::stdout(),
            crossterm::terminal::EnterAlternateScreen,
            EnableMouseCapture
        ) {
            let _ = crossterm::execute!(
                io::stdout(),
                DisableMouseCapture,
                crossterm::terminal::LeaveAlternateScreen
            );
            let _ = crossterm::terminal::disable_raw_mode();
            return Err(error).context("enter alternate terminal screen with mouse capture");
        }
        let terminal =
            Terminal::new(CrosstermBackend::new(io::stdout())).context("initialize terminal UI")?;
        let previous_panic_hook = Arc::new(Mutex::new(Some(std::panic::take_hook())));
        let hook = Arc::clone(&previous_panic_hook);
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            let previous = hook.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(previous) = previous.as_ref() {
                previous(info);
            }
        }));
        let guard = Self {
            previous_panic_hook,
        };
        Ok((guard, terminal))
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
        let previous = self
            .previous_panic_hook
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(previous) = previous {
            std::panic::set_hook(previous);
        }
    }
}

pub struct PingSession {
    pub(crate) updates: mpsc::Receiver<TuiEvent>,
    pub(crate) task: JoinHandle<Result<()>>,
    pub(crate) cancel: watch::Sender<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppMode {
    Ping,
    GeoIp,
}

#[derive(Clone, Copy)]
struct Selection {
    selected: usize,
    show_all: bool,
}

struct PingGeoIpApp {
    mode: AppMode,
    ping: PingState,
    geoip: GeoIpState,
    session: Option<PingSession>,
    session_done: bool,
    ping_selection: Option<Selection>,
    geoip_selection: Option<Selection>,
    geoip_loader: Option<mpsc::Receiver<Vec<TuiGeoIpTarget>>>,
    prompt: Option<String>,
}

pub async fn run_ping(
    launcher: crate::session::PingLauncher,
    session: PingSession,
) -> Result<bool> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;
    let mut app = PingGeoIpApp {
        mode: AppMode::Ping,
        ping: PingState::default(),
        geoip: GeoIpState::default(),
        session: Some(session),
        session_done: false,
        ping_selection: None,
        geoip_selection: None,
        geoip_loader: None,
        prompt: None,
    };
    run_app_loop(&mut terminal, &mut app, &launcher).await
}

pub async fn run_geoip(
    launcher: crate::session::PingLauncher,
    targets: Vec<TuiGeoIpTarget>,
) -> Result<bool> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;
    let mut app = PingGeoIpApp {
        mode: AppMode::GeoIp,
        ping: PingState::default(),
        geoip: geoip_state(targets),
        session: None,
        session_done: false,
        ping_selection: None,
        geoip_selection: None,
        geoip_loader: None,
        prompt: None,
    };
    run_app_loop(&mut terminal, &mut app, &launcher).await
}

fn mode_frame_interval(mode: AppMode) -> Duration {
    match mode {
        AppMode::Ping => PING_FRAME_INTERVAL,
        AppMode::GeoIp => map_effect::FRAME_INTERVAL,
    }
}

fn draw_app(frame: &mut Frame, app: &PingGeoIpApp) {
    match app.mode {
        AppMode::Ping => draw_ping(frame, &app.ping),
        AppMode::GeoIp => draw_geoip(frame, &app.geoip),
    }
    if let Some(reason) = &app.prompt {
        draw_authorization_prompt(frame, reason);
    }
}

fn draw_authorization_prompt(frame: &mut Frame, reason: &str) {
    let area = viewport(frame.area());
    let width = area.width.saturating_sub(6).clamp(24, 56);
    let height = 7;
    if area.width < width || area.height < height {
        return;
    }
    let area = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, area);
    let lines = vec![
        Line::from(Span::styled(reason.to_string(), Style::default().fg(TEXT))),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "y",
                Style::default().fg(PRIMARY).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" authorize    "),
            Span::styled(
                "n",
                Style::default().fg(PRIMARY).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" cancel"),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .block(panel("Authorization required")),
        area,
    );
}

fn resume_terminal() -> Result<()> {
    crossterm::terminal::enable_raw_mode().context("enable terminal raw mode")?;
    crossterm::execute!(
        io::stdout(),
        crossterm::terminal::EnterAlternateScreen,
        EnableMouseCapture
    )
    .context("enter alternate terminal screen with mouse capture")?;
    Ok(())
}

async fn run_app_loop(
    terminal: &mut TuiTerminal,
    app: &mut PingGeoIpApp,
    launcher: &crate::session::PingLauncher,
) -> Result<bool> {
    let mut frame_interval = mode_frame_interval(app.mode);
    let mut ticker = tokio::time::interval(frame_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pulse_at = Instant::now();
    let mut cancelled = false;
    let mut quit = false;
    loop {
        ticker.tick().await;
        drain_session_updates(app);
        poll_session(app).await?;
        drain_geoip_loader(app);
        if quit && app.session.as_ref().is_none_or(|_| app.session_done) {
            break;
        }
        if !quit {
            if pulse_at.elapsed() >= map_effect::BLINK_INTERVAL {
                pulse_at = Instant::now();
                apply_event(app, TuiEvent::Tick);
            }
            while event::poll(Duration::ZERO).context("poll terminal input")? {
                match event::read().context("read terminal input")? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        if let Some(reason) = app.prompt.clone() {
                            match key.code {
                                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                    app.prompt = None;
                                    authorize_and_start(app, launcher, terminal, &reason).await?;
                                }
                                KeyCode::Char('n')
                                | KeyCode::Char('N')
                                | KeyCode::Esc
                                | KeyCode::Char('q') => {
                                    app.prompt = None;
                                    app.ping_selection = None;
                                }
                                _ => {}
                            }
                            continue;
                        }
                        if is_exit_key(key) {
                            quit = true;
                            if app.mode == AppMode::Ping
                                && let Some(session) = app.session.as_ref()
                                && !app.session_done
                            {
                                let _ = session.cancel.send(true);
                                cancelled = true;
                            }
                            continue;
                        }
                        match key.code {
                            KeyCode::Char('g') if app.mode == AppMode::Ping => {
                                switch_to_geoip(app, launcher);
                            }
                            KeyCode::Char('p') if app.mode == AppMode::GeoIp => {
                                request_ping(app, launcher).await;
                            }
                            KeyCode::Char('a') => apply_event(app, TuiEvent::ToggleAll),
                            KeyCode::Char('s') => apply_event(app, TuiEvent::ToggleSort),
                            KeyCode::Left | KeyCode::Up => apply_event(app, TuiEvent::Navigate(-1)),
                            KeyCode::Right | KeyCode::Down => {
                                apply_event(app, TuiEvent::Navigate(1));
                            }
                            _ => {}
                        }
                    }
                    Event::Mouse(mouse)
                        if mouse.kind == MouseEventKind::Down(MouseButton::Left) =>
                    {
                        let size = terminal.size().context("read terminal size")?;
                        apply_event(
                            app,
                            TuiEvent::Mouse {
                                column: mouse.column,
                                row: mouse.row,
                                width: size.width,
                                height: size.height,
                            },
                        );
                    }
                    _ => {}
                }
            }
            terminal
                .draw(|frame| draw_app(frame, app))
                .context("draw terminal UI")?;
        }
        let interval = mode_frame_interval(app.mode);
        if interval != frame_interval {
            frame_interval = interval;
            ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        }
    }
    Ok(cancelled)
}

fn apply_event(app: &mut PingGeoIpApp, event: TuiEvent) {
    let ping_setup = matches!(event, TuiEvent::PingSetup { .. });
    match app.mode {
        AppMode::Ping => update_ping(&mut app.ping, event),
        AppMode::GeoIp => update_geoip(&mut app.geoip, event),
    }
    if ping_setup && let Some(selection) = app.ping_selection.take() {
        apply_ping_selection(&mut app.ping, selection);
    }
}

fn apply_ping_selection(state: &mut PingState, selection: Selection) {
    let count = state.addresses.len();
    if count == 0 {
        state.selected = 0;
        state.show_all = false;
        return;
    }
    state.selected = selection.selected.min(count - 1);
    state.show_all = selection.show_all && count > 1;
}

fn apply_geoip_selection(state: &mut GeoIpState, selection: Selection) {
    let count = state.targets.len();
    if count == 0 {
        state.selected = 0;
        state.show_all = false;
    } else {
        state.selected = selection.selected.min(count - 1);
        state.show_all = selection.show_all && count > 1;
    }
    refresh_geoip_ripple(state);
}

fn drain_session_updates(app: &mut PingGeoIpApp) {
    let mut updates = Vec::new();
    if let Some(session) = app.session.as_mut() {
        while let Ok(update) = session.updates.try_recv() {
            updates.push(update);
        }
    }
    for update in updates {
        apply_event(app, update);
    }
}

async fn poll_session(app: &mut PingGeoIpApp) -> Result<()> {
    if app.session_done
        || !app
            .session
            .as_ref()
            .is_some_and(|session| session.task.is_finished())
    {
        return Ok(());
    }
    let mut session = app.session.take().expect("session exists while polling");
    while let Ok(update) = session.updates.try_recv() {
        apply_event(app, update);
    }
    let result = session.task.await.context("run probe session")?;
    while let Ok(update) = session.updates.try_recv() {
        apply_event(app, update);
    }
    apply_event(
        app,
        TuiEvent::Finished(result.err().map(|error| format!("{error:#}"))),
    );
    app.session_done = true;
    Ok(())
}

fn drain_geoip_loader(app: &mut PingGeoIpApp) {
    let Some(receiver) = app.geoip_loader.as_mut() else {
        return;
    };
    let targets = match receiver.try_recv() {
        Ok(targets) => Some(targets),
        Err(mpsc::error::TryRecvError::Empty) => return,
        Err(mpsc::error::TryRecvError::Disconnected) => None,
    };
    app.geoip_loader = None;
    if let Some(targets) = targets {
        let mut state = geoip_state(targets);
        if let Some(selection) = app.geoip_selection.take() {
            apply_geoip_selection(&mut state, selection);
        }
        app.geoip = state;
    } else {
        app.geoip.status = "Ready".to_string();
    }
}

fn notify_error(app: &mut PingGeoIpApp, error: anyhow::Error) {
    let message = format!("{error:#}");
    match app.mode {
        AppMode::Ping => app.ping.notifications.error(message),
        AppMode::GeoIp => app.geoip.notifications.error(message),
    }
}

async fn request_ping(app: &mut PingGeoIpApp, launcher: &crate::session::PingLauncher) {
    let selection = Selection {
        selected: app.geoip.selected,
        show_all: app.geoip.show_all,
    };
    match launcher.authorization_needed().await {
        Ok(Some(reason)) => {
            app.ping_selection = Some(selection);
            app.prompt = Some(reason);
        }
        Ok(None) => match launcher.spawn() {
            Ok(session) => start_ping(app, session, Some(selection)),
            Err(error) => notify_error(app, error),
        },
        Err(error) => notify_error(app, error),
    }
}

async fn authorize_and_start(
    app: &mut PingGeoIpApp,
    launcher: &crate::session::PingLauncher,
    terminal: &mut TuiTerminal,
    _reason: &str,
) -> Result<()> {
    restore_terminal();
    let authorized = launcher.authorize().await;
    resume_terminal().context("resume terminal UI")?;
    terminal.clear().context("clear terminal UI")?;
    match authorized {
        Ok(()) => match launcher.authorization_needed().await {
            Ok(None) => match launcher.spawn() {
                Ok(session) => {
                    let selection = app.ping_selection.take();
                    start_ping(app, session, selection);
                }
                Err(error) => {
                    app.ping_selection = None;
                    notify_error(app, error);
                }
            },
            Ok(Some(_)) => {
                app.ping_selection = None;
                notify_error(
                    app,
                    anyhow::anyhow!("Privileges were granted; restart pingx to apply them."),
                );
            }
            Err(error) => {
                app.ping_selection = None;
                notify_error(app, error);
            }
        },
        Err(error) => {
            app.ping_selection = None;
            notify_error(app, error);
        }
    }
    Ok(())
}

fn start_ping(app: &mut PingGeoIpApp, session: PingSession, selection: Option<Selection>) {
    app.session = Some(session);
    app.session_done = false;
    app.mode = AppMode::Ping;
    app.ping = PingState::default();
    app.ping_selection = selection;
    app.geoip = GeoIpState::default();
    app.geoip_loader = None;
    app.geoip_selection = None;
    app.prompt = None;
}

fn switch_to_geoip(app: &mut PingGeoIpApp, launcher: &crate::session::PingLauncher) {
    let database_available = crate::geoip::GeoIpManager::new()
        .ok()
        .is_some_and(|manager| manager.has_databases());
    if !database_available {
        app.ping
            .notifications
            .error("GeoIP database is unavailable; run `pingx --fetch-geo` before switching.");
        return;
    }
    let selection = Selection {
        selected: app.ping.selected,
        show_all: app.ping.show_all,
    };
    if let Some(session) = app.session.take() {
        session.task.abort();
    }
    app.session_done = false;
    app.ping = PingState::default();
    app.geoip = GeoIpState {
        status: "Resolving".to_string(),
        ..Default::default()
    };
    app.geoip_selection = Some(selection);
    app.mode = AppMode::GeoIp;
    let (sender, receiver) = mpsc::channel(1);
    app.geoip_loader = Some(receiver);
    let hosts = geoip_hosts(launcher.cli());
    tokio::spawn(async move {
        let targets = resolve_geoip_targets(hosts).await;
        let _ = sender.send(targets).await;
    });
}

fn geoip_hosts(cli: &crate::cli::Cli) -> Vec<String> {
    cli.targets
        .iter()
        .filter_map(|target| {
            crate::probe::TargetSpec::parse(target, crate::probe::ProtocolMode::Auto, false)
                .ok()
                .map(|spec| spec.host)
        })
        .collect()
}

async fn resolve_geoip_targets(hosts: Vec<String>) -> Vec<TuiGeoIpTarget> {
    let mut resolved = Vec::new();
    for host in hosts {
        let Ok(addresses) = crate::utils::resolve_host(&host, crate::utils::IpVersion::Any).await
        else {
            continue;
        };
        for address in addresses {
            resolved.push((host.clone(), address));
        }
    }
    let Ok(manager) = crate::geoip::GeoIpManager::new() else {
        return Vec::new();
    };
    resolved
        .into_iter()
        .filter_map(|(host, address)| {
            let record = manager.lookup(address)?;
            let coordinates = manager
                .lookup_coordinates(address)
                .map(TuiGeoCoordinates::from_lookup);
            Some(TuiGeoIpTarget::from_record(
                crate::utils::target_label(&host, address),
                record,
                manager.country_code(address),
                coordinates,
            ))
        })
        .collect()
}

fn update_ping(state: &mut PingState, event: TuiEvent) {
    match event {
        TuiEvent::PingSetup {
            target: _,
            protocol,
            addresses,
            interval_secs,
            sort_mode,
            locations,
        } => {
            state.protocol = protocol;
            state.samples = vec![BTreeMap::new(); addresses.len()];
            state.stats = vec![TuiPingStats::default(); addresses.len()];
            state.settled = vec![0; addresses.len()];
            state.latest = vec![0; addresses.len()];
            state.addresses = addresses;
            state.locations = locations;
            state.selected = 0;
            state.show_all = state.addresses.len() > 1;
            state.display_order = (0..state.addresses.len()).collect();
            state.sort_mode = sort_mode;
            refresh_ping_order(state);
            state.interval_secs = interval_secs;
            state.status = "Probing".to_string();
            state.started_at = Some(Instant::now());
            state.elapsed_ms = 0.0;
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
            if let Some(settled) = state.settled.get_mut(index) {
                *settled += 1;
            }
            if let Some(current) = state.stats.get_mut(index) {
                *current = stats;
            }
        }
        TuiEvent::Mouse {
            column,
            row,
            width,
            height,
        } => {
            let area = Rect::new(0, 0, width, height);
            if let Some(index) = ping::hit_test_target(state, area, column, row) {
                state.selected = index;
                state.show_all = false;
            }
        }
        TuiEvent::Navigate(delta) => {
            if state.addresses.is_empty() {
                return;
            }
            if state.show_all {
                let position = if delta < 0 {
                    state.display_order.len() - 1
                } else {
                    0
                };
                state.selected = state.display_order[position];
                state.show_all = false;
            } else {
                let position = ping::selected_position(state)
                    .unwrap_or(0)
                    .saturating_add_signed(delta as isize)
                    .min(state.display_order.len() - 1);
                state.selected = state.display_order[position];
            }
        }
        TuiEvent::ToggleAll => {
            if state.addresses.len() > 1 {
                state.show_all = !state.show_all;
            }
        }
        TuiEvent::ToggleSort => {
            if state.addresses.len() > 1 {
                state.sort_mode = state.sort_mode.next();
                refresh_ping_order(state);
            }
        }
        TuiEvent::Tick => {
            if state.sort_mode != crate::cli::SortMode::Default {
                state.display_order = ping::sort_order(state, state.sort_mode);
            }
        }
        TuiEvent::Finished(error) => {
            state.elapsed_ms = state
                .started_at
                .map(|started| started.elapsed().as_secs_f64() * 1000.0)
                .unwrap_or(state.elapsed_ms);
            if let Some(error) = error {
                state.notifications.error(error);
                state.status = "Error".to_string();
            } else {
                state.status = "Finished".to_string();
            }
        }
        TuiEvent::Error(error) => state.notifications.error(error),
        _ => {}
    }
}

fn refresh_ping_order(state: &mut PingState) {
    state.display_order = ping::sort_order(state, state.sort_mode);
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
        TuiLoopState {
            state: &mut state,
            frame_interval: map_effect::FRAME_INTERVAL,
        },
        draw_trace,
        update_trace,
    )
    .await
}

fn geoip_state(targets: Vec<TuiGeoIpTarget>) -> GeoIpState {
    let mut state = GeoIpState {
        show_all: targets.len() > 1,
        targets,
        status: "Ready".to_string(),
        ..Default::default()
    };
    refresh_geoip_ripple(&mut state);
    state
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
            state.selected = 0;
            state.ripple_selected = None;
            state.ripple_started_at = None;
            state.flow_route.clear();
            state.flow_started_at = None;
        }
        TuiEvent::TraceUpdate {
            hops,
            sent_hops,
            endpoint,
        } => {
            let selected_identity =
                trace::selected_identity(state).map(|(ttl, ip)| (ttl, ip.to_string()));
            state.hops = hops;
            state.sent_hops = sent_hops;
            state.endpoint = endpoint;
            let node_count = trace::row_count(state);
            let fallback = state.selected.min(node_count.saturating_sub(1));
            state.selected = selected_identity
                .as_ref()
                .and_then(|(ttl, ip)| {
                    trace::row_for_identity(&state.hops, state.endpoint.as_ref(), *ttl, ip)
                })
                .unwrap_or(fallback);
            refresh_trace_ripple(state);
            refresh_trace_flow(state);
        }
        TuiEvent::Mouse {
            column,
            row,
            width,
            height,
        } => {
            let area = Rect::new(0, 0, width, height);
            if let Some(selected) = trace::hit_test(state, area, column, row) {
                state.selected = selected;
                refresh_trace_ripple(state);
            }
        }
        TuiEvent::Navigate(delta) => {
            let node_count = trace::row_count(state);
            state.selected = state
                .selected
                .saturating_add_signed(delta as isize)
                .min(node_count.saturating_sub(1));
            refresh_trace_ripple(state);
        }
        TuiEvent::Tick => state.pulse = !state.pulse,
        TuiEvent::Finished(error) => {
            if let Some(error) = error {
                state.notifications.error(error);
                state.status = "Error".to_string();
            } else {
                state.status = "Finished".to_string();
            }
        }
        TuiEvent::Error(error) => state.notifications.error(error),
        _ => {}
    }
}

fn update_geoip(state: &mut GeoIpState, event: TuiEvent) {
    match event {
        TuiEvent::Mouse {
            column,
            row,
            width,
            height,
        } => {
            let area = Rect::new(0, 0, width, height);
            if let Some(selected) = geoip::hit_test(state, area, column, row) {
                state.selected = selected;
                state.show_all = false;
                refresh_geoip_ripple(state);
            }
        }
        TuiEvent::Navigate(delta) => {
            if state.targets.is_empty() {
                return;
            }
            if state.show_all {
                state.selected = if delta < 0 {
                    state.targets.len() - 1
                } else {
                    0
                };
                state.show_all = false;
            } else {
                state.selected = state
                    .selected
                    .saturating_add_signed(delta as isize)
                    .min(state.targets.len() - 1);
            }
            refresh_geoip_ripple(state);
        }
        TuiEvent::ToggleAll => {
            if state.targets.len() > 1 {
                state.show_all = !state.show_all;
                refresh_geoip_ripple(state);
            }
        }
        TuiEvent::Tick => state.pulse = !state.pulse,
        TuiEvent::Finished(Some(error)) => {
            state.notifications.error(error);
            state.status = "Error".to_string();
        }
        TuiEvent::Error(error) => state.notifications.error(error),
        _ => {}
    }
}

fn refresh_geoip_ripple(state: &mut GeoIpState) {
    let selected = (!state.show_all
        && state
            .targets
            .get(state.selected)
            .is_some_and(|target| target.coordinates.is_some()))
    .then_some(state.selected);
    if state.ripple_selected != selected {
        state.ripple_selected = selected;
        state.ripple_started_at = selected.map(|_| Instant::now());
    }
}

fn refresh_trace_ripple(state: &mut TraceState) {
    let selected = trace::selected_identity(state).map(|(ttl, ip)| (ttl, ip.to_string()));
    if state.ripple_selected != selected {
        state.ripple_selected = selected;
        state.ripple_started_at = state.ripple_selected.as_ref().map(|_| Instant::now());
    }
}

fn refresh_trace_flow(state: &mut TraceState) {
    let route = trace::trace_route(state);
    if state.flow_route == route {
        return;
    }
    let appended = state.flow_route.len() >= 2
        && route.len() > state.flow_route.len()
        && route.starts_with(&state.flow_route);
    state.flow_route = route;
    if !appended || state.flow_started_at.is_none() {
        state.flow_started_at = (state.flow_route.len() >= 2).then(Instant::now);
    }
}

async fn run_loop<S, T: Send + 'static>(
    terminal: &mut TuiTerminal,
    task: &mut JoinHandle<Result<T>>,
    updates: &mut mpsc::Receiver<TuiEvent>,
    cancel: &watch::Sender<bool>,
    runtime: TuiLoopState<'_, S>,
    mut draw: impl FnMut(&mut Frame, &S),
    mut apply: impl FnMut(&mut S, TuiEvent),
) -> Result<T>
where
    S: Sized,
{
    let TuiLoopState {
        state,
        frame_interval,
    } = runtime;
    let mut ticker = tokio::time::interval(frame_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pulse_at = Instant::now();
    let mut complete = false;
    let mut close_when_complete = false;
    let mut task_result = None;
    'ui: loop {
        tokio::select! {
            joined = &mut *task, if !complete => {
                let result = joined.context("run probe session")?;
                while let Ok(update) = updates.try_recv() {
                    apply(state, update);
                }
                apply(state, TuiEvent::Finished(result.as_ref().err().map(ToString::to_string)));
                task_result = Some(result);
                complete = true;
                if close_when_complete {
                    terminal
                        .draw(|frame| draw(frame, state))
                        .context("draw terminal UI")?;
                    break;
                }
            }
            update = updates.recv(), if !complete => {
                if let Some(update) = update {
                    apply(state, update);
                    while let Ok(update) = updates.try_recv() {
                        apply(state, update);
                    }
                }
            }
            _ = ticker.tick() => {
                while let Ok(update) = updates.try_recv() {
                    apply(state, update);
                }
                if pulse_at.elapsed() >= map_effect::BLINK_INTERVAL {
                    pulse_at = Instant::now();
                    apply(state, TuiEvent::Tick);
                }
                while event::poll(Duration::ZERO).context("poll terminal input")? {
                    match event::read().context("read terminal input")? {
                        Event::Key(key) if key.kind == KeyEventKind::Press => {
                            if is_exit_key(key) {
                                if complete { break 'ui; }
                                let _ = cancel.send(true);
                                close_when_complete = true;
                            } else {
                                match key.code {
                                    KeyCode::Char('a') => apply(state, TuiEvent::ToggleAll),
                                    KeyCode::Char('s') => apply(state, TuiEvent::ToggleSort),
                                    KeyCode::Left => apply(state, TuiEvent::Navigate(-1)),
                                    KeyCode::Right => apply(state, TuiEvent::Navigate(1)),
                                    KeyCode::Up => apply(state, TuiEvent::Navigate(-1)),
                                    KeyCode::Down => apply(state, TuiEvent::Navigate(1)),
                                    _ => {}
                                }
                            }
                        }
                        Event::Mouse(mouse)
                            if mouse.kind == MouseEventKind::Down(MouseButton::Left) =>
                        {
                            let size = terminal.size().context("read terminal size")?;
                            apply(
                                state,
                                TuiEvent::Mouse {
                                    column: mouse.column,
                                    row: mouse.row,
                                    width: size.width,
                                    height: size.height,
                                },
                            );
                        }
                        _ => {}
                    }
                }
                terminal
                    .draw(|frame| draw(frame, state))
                    .context("draw terminal UI")?;
            }
        }
    }
    task_result.expect("the UI exits after the probe task finishes")
}
