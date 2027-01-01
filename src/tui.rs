use anyhow::{Context, Result};
use clap::ValueEnum;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, List, ListItem, ListState, Padding, Paragraph, Wrap,
};
use ratatui::{Frame, Terminal};
use std::collections::BTreeMap;
use std::io::{self, Stdout};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

mod config;
mod geoip;
mod location;
mod map;
mod map_effect;
mod notification;
mod ping;
mod targets;
pub(crate) mod theme;
mod trace;

use config::ConfigEditor;
use geoip::draw_geoip;
use notification::Notifications;
use ping::draw_ping_with_style;
use trace::draw_trace;

fn theme() -> theme::Theme {
    theme::active()
}
const PING_FRAME_INTERVAL: Duration = Duration::from_millis(100);
const MIN_TERMINAL_WIDTH: u16 = 60;
const MIN_TERMINAL_HEIGHT: u16 = 24;
const LIST_PANEL_WIDTH: u16 = 27;
const MIN_LIST_PANEL_WIDTH: u16 = 20;
const CONFIG_RESTART_NOTICE: &str =
    "Saving restarts probes and resets statistics. Press F10 to save.";

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

fn panel(title: impl Into<String>) -> Block<'static> {
    let title = title.into();
    let panel_background = theme().background.unwrap_or(Color::Reset);
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme().border))
        .style(Style::default().fg(theme().text).bg(panel_background))
        .padding(Padding::horizontal(1));
    if !title.is_empty() {
        block = block.title(Line::from(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(theme().panel_title)
                .add_modifier(Modifier::BOLD),
        )));
    }
    block
}

fn bar_panel() -> Block<'static> {
    panel("")
}

fn viewport(area: Rect) -> Rect {
    area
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
    if let Some(background) = theme().background {
        frame.render_widget(
            Block::default().style(Style::default().bg(background)),
            area,
        );
    }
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

fn is_portrait(area: Rect) -> bool {
    let (cell_width, cell_height) = cell_dimensions();
    f64::from(area.width) * cell_width < f64::from(area.height) * cell_height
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
        Style::default()
            .fg(theme().primary)
            .add_modifier(Modifier::BOLD),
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

fn shortcut_lines(shortcuts: &[(&str, &str)], width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width);
    let mut lines = Vec::new();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for (key, action) in shortcuts {
        let item_width = key.width() + 1 + action.width();
        if !spans.is_empty() && used + 3 + item_width > width {
            lines.push(Line::from(std::mem::take(&mut spans)));
            used = 0;
        }
        if !spans.is_empty() {
            spans.push(Span::raw("   "));
            used += 3;
        }
        spans.push(Span::styled(
            (*key).to_string(),
            Style::default()
                .fg(theme().primary)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::raw(format!(" {action}")));
        used += item_width;
    }
    if !spans.is_empty() {
        lines.push(Line::from(spans));
    }
    lines
}

fn footer_height(shortcuts: &[(&str, &str)], width: u16) -> u16 {
    let rows = shortcut_lines(shortcuts, width.saturating_sub(4))
        .len()
        .max(1);
    u16::try_from(rows).unwrap_or(u16::MAX).saturating_add(2)
}

fn draw_footer(frame: &mut Frame, area: Rect, shortcuts: &[(&str, &str)]) {
    let lines = shortcut_lines(shortcuts, area.width.saturating_sub(4));
    frame.render_widget(Paragraph::new(lines).block(bar_panel()), area);
}

fn is_ctrl_c_exit_key(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
}

fn is_exit_key(key: KeyEvent) -> bool {
    key.code == KeyCode::Char('q') || is_ctrl_c_exit_key(key)
}

fn request_quit(app: &mut PingGeoIpApp) {
    if let Some(session) = app.session.as_ref() {
        let _ = session.cancel.send(true);
    }
}

fn quit_on_ctrl_c(input: &Event, app: &mut PingGeoIpApp) -> bool {
    let Event::Key(key) = input else {
        return false;
    };
    if key.kind != KeyEventKind::Press || !is_ctrl_c_exit_key(*key) {
        return false;
    }
    request_quit(app);
    true
}

fn cycle_index(current: usize, count: usize, delta: i8) -> usize {
    debug_assert!(count > 0);
    let current = current % count;
    let step = usize::from(delta.unsigned_abs()) % count;
    if delta < 0 {
        (current + count - step) % count
    } else {
        (current + step) % count
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    #[test]
    fn viewport_uses_the_entire_terminal() {
        for area in [
            Rect::new(0, 0, 240, 24),
            Rect::new(0, 0, 80, 90),
            Rect::new(10, 5, 100, 50),
        ] {
            assert_eq!(viewport(area), area);
        }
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
        assert!(text.contains("Resize to at least 60x24"));
        assert!(text.contains("Current size: 60x18"));

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(59, 24)).unwrap();
        terminal
            .draw(|frame| assert!(draw_minimum_size_notice(frame)))
            .unwrap();

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(60, 24)).unwrap();
        terminal
            .draw(|frame| assert!(!draw_minimum_size_notice(frame)))
            .unwrap();

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(60, 23)).unwrap();
        terminal
            .draw(|frame| assert!(draw_minimum_size_notice(frame)))
            .unwrap();
    }

    #[test]
    fn all_views_fill_wide_and_tall_terminal_areas() {
        let mut app = switching_app();
        for (width, height, vertical) in [
            (240, 24, [false, false, false]),
            (80, 90, [true, true, true]),
            (80, 68, [true, true, true]),
            (76, 59, [true, true, true]),
            (80, 41, [false, true, true]),
            (80, 40, [false, true, true]),
            (76, 24, [false, false, false]),
            (60, 24, [true, true, true]),
            (60, 40, [true, true, true]),
        ] {
            let mut terminal =
                Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            let [_, body, _] = Layout::vertical([
                Constraint::Length(3),
                Constraint::Min(0),
                Constraint::Length(3),
            ])
            .areas(Rect::new(0, 0, width, height));
            let [_, list] =
                Layout::horizontal([Constraint::Min(0), Constraint::Percentage(LIST_PANEL_WIDTH)])
                    .areas(body);
            let expected_list_width = (width * LIST_PANEL_WIDTH + 50) / 100;
            assert!(list.width.abs_diff(expected_list_width) <= 1);
            for (mode, portrait) in [AppMode::Ping, AppMode::Trace, AppMode::GeoIp]
                .into_iter()
                .zip(vertical)
            {
                app.mode = mode;
                terminal.draw(|frame| draw_app(frame, &app)).unwrap();
                let buffer = terminal.backend().buffer();
                assert_eq!(buffer[(0, 0)].symbol(), "╭");
                assert_eq!(buffer[(width - 1, 0)].symbol(), "╮");
                assert_eq!(buffer[(0, height - 1)].symbol(), "╰");
                assert_eq!(buffer[(width - 1, height - 1)].symbol(), "╯");
                assert_eq!(buffer[(0, 3)].symbol(), "╭");
                if portrait {
                    assert_eq!(buffer[(list.x, 3)].symbol(), "─");
                    let title = if matches!(mode, AppMode::Trace) {
                        "╭ Hops"
                    } else {
                        "╭ Targets"
                    };
                    let prefix: String = (0..12).map(|col| buffer[(col, 3)].symbol()).collect();
                    assert!(prefix.starts_with(title));
                } else {
                    assert_eq!(buffer[(list.x, 3)].symbol(), "╭");
                }
                assert_eq!(buffer[(width - 1, 3)].symbol(), "╮");
                assert_eq!(buffer[(0, height - 3)].symbol(), "╭");
            }
        }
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
                draw_footer(frame, Rect::new(0, 6, 30, 3), &[("q", "quit")]);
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
        assert_eq!(buffer[(2, 0)].fg, theme().panel_title);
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
                .any(|cell| cell.symbol() == "q" && cell.fg == theme().primary)
        );
        assert!(!buffer.content().iter().any(|cell| cell.symbol() == "C"));
    }

    #[test]
    fn footer_wraps_shortcuts_when_width_is_insufficient() {
        let shortcuts = [
            ("↑/↓", "select target"),
            ("a", "toggle all"),
            ("r", "traceroute"),
            ("p", "ping"),
            ("F2", "config"),
            ("q", "quit"),
        ];
        assert_eq!(footer_height(&shortcuts, 120), 3);
        let height = footer_height(&shortcuts, 40);
        assert!(height > 3);

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(40, height)).unwrap();
        terminal
            .draw(|frame| draw_footer(frame, Rect::new(0, 0, 40, height), &shortcuts))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (1..height - 1)
            .flat_map(|row| (2..38).map(move |column| (column, row)))
            .map(|(column, row)| buffer[(column, row)].symbol())
            .collect();
        for (_, action) in shortcuts {
            assert!(text.contains(action), "{action} missing: {text}");
        }
    }

    #[test]
    fn each_view_paints_each_preset_background() {
        use clap::ValueEnum;

        let mut app = switching_app();
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        for &theme_name in crate::cli::ThemeName::value_variants() {
            let preset = theme::Theme::from_name(theme_name);
            let panel_background = preset.background.unwrap_or(Color::Reset);
            app.base.theme = theme_name;
            for mode in [AppMode::Ping, AppMode::Trace, AppMode::GeoIp] {
                app.mode = mode;
                terminal.draw(|frame| draw_app(frame, &app)).unwrap();
                assert!(
                    terminal
                        .backend()
                        .buffer()
                        .content()
                        .iter()
                        .all(|cell| cell.bg == panel_background),
                    "{theme_name:?} background changed while drawing {mode:?}"
                );
            }
        }
    }

    #[test]
    fn q_and_ctrl_c_are_exit_keys() {
        assert!(!is_exit_key(KeyEvent::new(
            KeyCode::Esc,
            KeyModifiers::NONE
        )));
        assert!(is_exit_key(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::NONE
        )));
        assert!(is_exit_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
        assert!(!is_exit_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::NONE
        )));
    }

    #[tokio::test]
    async fn ctrl_c_cancels_the_session_before_overlay_handling() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let mut app = switching_app();
        app.session = Some(PingSession::spawn(|_, _| std::future::pending()));
        let cli = app.base.cli.clone();
        app.config_editor = Some(ConfigEditor::new(
            crate::config::ConfigManager::from_path(path).unwrap(),
            (app.base.theme, app.base.background_enabled),
            app.base.cli.overrides,
        ));
        open_theme_picker(&mut app);
        app.prompt = Some(StartPrompt {
            reason: "test".to_owned(),
            start: PendingStart::Ping {
                cli,
                view: None,
                reset_sort: false,
            },
        });
        let cancel = app.session.as_ref().unwrap().cancel.subscribe();
        let key =
            |code, modifiers, kind| Event::Key(KeyEvent::new_with_kind(code, modifiers, kind));
        assert!(!quit_on_ctrl_c(
            &key(KeyCode::Char('q'), KeyModifiers::NONE, KeyEventKind::Press),
            &mut app
        ));
        assert!(!quit_on_ctrl_c(
            &key(KeyCode::Char('c'), KeyModifiers::NONE, KeyEventKind::Press),
            &mut app
        ));
        assert!(!quit_on_ctrl_c(
            &key(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
                KeyEventKind::Release
            ),
            &mut app
        ));
        assert!(!*cancel.borrow());
        assert!(quit_on_ctrl_c(
            &key(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
                KeyEventKind::Press
            ),
            &mut app
        ));
        assert!(*cancel.borrow());
    }

    #[test]
    fn common_keys_cycle_with_tab_and_ignore_left_and_right() {
        let key = |code, modifiers| KeyEvent::new(code, modifiers);
        assert!(matches!(
            common_key(&key(KeyCode::Tab, KeyModifiers::NONE)),
            Some(TuiEvent::Navigate(1))
        ));
        assert!(matches!(
            common_key(&key(KeyCode::BackTab, KeyModifiers::SHIFT)),
            Some(TuiEvent::Navigate(-1))
        ));
        assert!(matches!(
            common_key(&key(KeyCode::Tab, KeyModifiers::SHIFT)),
            Some(TuiEvent::Navigate(-1))
        ));
        assert!(matches!(
            common_key(&key(KeyCode::Up, KeyModifiers::NONE)),
            Some(TuiEvent::Navigate(-1))
        ));
        assert!(matches!(
            common_key(&key(KeyCode::Down, KeyModifiers::NONE)),
            Some(TuiEvent::Navigate(1))
        ));
        assert!(common_key(&key(KeyCode::Left, KeyModifiers::NONE)).is_none());
        assert!(common_key(&key(KeyCode::Right, KeyModifiers::NONE)).is_none());
    }

    #[test]
    fn cycle_index_wraps_in_both_directions() {
        assert_eq!(cycle_index(2, 3, 1), 0);
        assert_eq!(cycle_index(0, 3, -1), 2);
        assert_eq!(cycle_index(0, 1, 1), 0);
    }

    #[test]
    fn theme_names_are_sorted_by_cli_name() {
        let names: Vec<_> = theme_names()
            .iter()
            .map(|name| name.to_possible_value().unwrap().get_name().to_owned())
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn panels_and_terminal_share_the_theme_background() {
        let mut app = switching_app();
        app.base.theme = crate::cli::ThemeName::Cobalt2;
        app.base.background_enabled = true;
        let preset = theme::Theme::from_name(app.base.theme);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_app(frame, &app)).unwrap();
        let buffer = terminal.backend().buffer();
        assert!(
            buffer
                .content()
                .iter()
                .all(|cell| cell.bg == preset.background.unwrap())
        );
    }

    #[test]
    fn disabled_background_leaves_the_terminal_background_untouched() {
        let mut app = switching_app();
        app.base.theme = crate::cli::ThemeName::Cobalt2;
        app.base.background_enabled = false;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        for mode in [AppMode::Ping, AppMode::Trace, AppMode::GeoIp] {
            app.mode = mode;
            terminal.draw(|frame| draw_app(frame, &app)).unwrap();
            assert!(
                terminal
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .all(|cell| cell.bg == Color::Reset),
                "{mode:?} painted a background while background colors were disabled"
            );
        }
    }

    #[test]
    fn theme_picker_selection_uses_reverse_video() {
        let mut app = switching_app();
        app.base.theme = crate::cli::ThemeName::Nord;
        open_theme_picker(&mut app);
        let picker = app.theme_picker.as_ref().unwrap();
        let layout = theme_picker_layout(Rect::new(0, 0, 120, 30), picker).unwrap();
        let selected_row = layout.list.y + u16::try_from(picker.selected - layout.first).unwrap();
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_app(frame, &app)).unwrap();
        let cell = &terminal.backend().buffer()[(layout.list.x, selected_row)];
        assert!(cell.modifier.contains(Modifier::REVERSED));
        assert!(cell.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn theme_picker_shortcuts_use_one_line_when_width_allows() {
        let mut app = switching_app();
        open_theme_picker(&mut app);
        let picker = app.theme_picker.as_ref().unwrap();
        let layout = theme_picker_layout(Rect::new(0, 0, 120, 30), picker).unwrap();
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_app(frame, &app)).unwrap();
        let buffer = terminal.backend().buffer();
        let row_text = |row: u16| {
            (layout.footer.x..layout.footer.right())
                .map(|column| buffer[(column, row)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        };
        assert_eq!(
            row_text(layout.footer.y),
            "↑/↓ select   b background: on   Enter save   Esc cancel"
        );

        let background_key = (layout.footer.x..layout.footer.right())
            .find(|&column| buffer[(column, layout.footer.y)].symbol() == "b")
            .unwrap();
        let background_key = &buffer[(background_key, layout.footer.y)];
        assert!(background_key.modifier.contains(Modifier::BOLD));
        assert_eq!(background_key.fg, theme().primary);

        let enter_keys: Vec<_> = (layout.footer.x..layout.footer.right())
            .filter(|&column| buffer[(column, layout.footer.y)].symbol() == "E")
            .map(|column| &buffer[(column, layout.footer.y)])
            .collect();
        assert_eq!(enter_keys.len(), 2);
        for key in enter_keys {
            assert!(key.modifier.contains(Modifier::BOLD));
            assert_eq!(key.fg, theme().primary);
        }
    }

    #[test]
    fn theme_picker_footer_wraps_when_narrow() {
        let mut app = switching_app();
        open_theme_picker(&mut app);
        let picker = app.theme_picker.as_ref().unwrap();
        let area = Rect::new(0, 0, 60, 30);
        let layout = theme_picker_layout(area, picker).unwrap();
        assert_eq!(layout.footer.height, 2);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw_app(frame, &app)).unwrap();
        let buffer = terminal.backend().buffer();
        let row_text = |row: u16| {
            (layout.footer.x..layout.footer.right())
                .map(|column| buffer[(column, row)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        };
        assert_eq!(
            row_text(layout.footer.y),
            "↑/↓ select   b background: on   Enter save"
        );
        assert_eq!(row_text(layout.footer.y + 1), "Esc cancel");
    }

    #[test]
    fn theme_picker_mouse_click_and_wheel_select_themes() {
        let mut app = switching_app();
        open_theme_picker(&mut app);
        let area = Rect::new(0, 0, 120, 30);
        let picker = app.theme_picker.as_ref().unwrap();
        let layout = theme_picker_layout(area, picker).unwrap();
        let clicked = layout.first + 2;
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: layout.list.x,
            row: layout.list.y + 2,
            modifiers: KeyModifiers::NONE,
        };
        assert!(handle_theme_picker_mouse(&mut app, area, &click));
        assert_eq!(app.base.theme, theme_names()[clicked]);

        let scroll = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: layout.list.x,
            row: layout.list.y,
            modifiers: KeyModifiers::NONE,
        };
        assert!(handle_theme_picker_mouse(&mut app, area, &scroll));
        assert_eq!(app.theme_picker.as_ref().unwrap().selected, clicked + 1);
        assert_eq!(app.base.theme, theme_names()[clicked + 1]);
    }

    #[test]
    fn background_shortcut_previews_and_escape_restores_it() {
        let mut app = switching_app();
        app.base.theme = crate::cli::ThemeName::Cobalt2;
        app.base.background_enabled = true;
        open_theme_picker(&mut app);

        handle_theme_picker_key(&mut app, KeyCode::Char('b'));
        assert!(!app.base.background_enabled);
        assert!(!app.theme_picker.as_ref().unwrap().background_enabled);

        handle_theme_picker_key(&mut app, KeyCode::Down);
        assert_ne!(app.base.theme, crate::cli::ThemeName::Cobalt2);
        handle_theme_picker_key(&mut app, KeyCode::Esc);
        assert_eq!(app.base.theme, crate::cli::ThemeName::Cobalt2);
        assert!(app.base.background_enabled);
        assert!(app.theme_picker.is_none());
    }

    #[test]
    fn confirming_theme_picker_saves_theme_and_background() {
        let mut app = switching_app();
        open_theme_picker(&mut app);
        handle_theme_picker_key(&mut app, KeyCode::Down);
        handle_theme_picker_key(&mut app, KeyCode::Char('b'));
        let expected_theme = app.base.theme;
        let mut saved = None;
        confirm_theme_picker_with(&mut app, |theme, background| {
            saved = Some((theme, background));
            Ok(())
        });
        assert_eq!(saved, Some((expected_theme, false)));
        assert!(app.theme_picker.is_none());
    }

    #[test]
    fn failed_theme_save_keeps_the_picker_open() {
        let mut app = switching_app();
        open_theme_picker(&mut app);
        confirm_theme_picker_with(&mut app, |_, _| Err(anyhow::anyhow!("read-only config")));
        let picker = app.theme_picker.as_ref().unwrap();
        assert!(
            picker
                .error
                .as_deref()
                .unwrap()
                .contains("read-only config")
        );
    }

    #[test]
    fn normal_tui_exit_does_not_report_an_interrupt() {
        assert!(!finish_tui_loop(None).unwrap());
        assert!(finish_tui_loop(Some(anyhow::anyhow!("probe failed"))).is_err());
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

    fn target_ref(name: &str, address: &str) -> TuiTargetRef {
        TuiTargetRef {
            target: name.to_string(),
            host: name.to_string(),
            address: address.to_string(),
        }
    }

    fn ping_setup(addresses: &[&str]) -> TuiEvent {
        TuiEvent::PingSetup {
            target: "example.com".into(),
            protocol: "ICMP".into(),
            addresses: addresses.iter().map(ToString::to_string).collect(),
            interval_secs: 1.0,
            sort_mode: crate::cli::SortMode::Default,
            locations: vec![None; addresses.len()],
            target_refs: addresses
                .iter()
                .map(|address| target_ref("example.com", address))
                .collect(),
        }
    }

    #[test]
    fn ping_view_restores_the_selected_target_identity() {
        let mut app = switching_app();
        app.pending_view = Some(PendingView {
            show_all: false,
            target: Some(target_ref("example.com", "b")),
            fallback: None,
        });
        apply_event(&mut app, ping_setup(&["a", "b", "c"]));
        assert_eq!(app.ping.selected, 1);
        assert!(!app.ping.show_all);

        app.pending_view = Some(PendingView {
            show_all: true,
            target: None,
            fallback: None,
        });
        apply_event(&mut app, ping_setup(&["a", "b", "c"]));
        assert_eq!(app.ping.selected, 0);
        assert!(app.ping.show_all);

        app.pending_view = Some(PendingView {
            show_all: false,
            target: Some(target_ref("gone", "missing")),
            fallback: None,
        });
        apply_event(&mut app, ping_setup(&["a", "b"]));
        assert_eq!(app.ping.selected, 0);
        assert!(app.ping.show_all);
        assert!(app.ping.notifications.has_active(Instant::now()));
    }

    #[test]
    fn geoip_view_restores_the_selected_target_identity() {
        let target = |label: &str, address: &str| TuiGeoIpTarget {
            label: label.to_string(),
            target_ref: target_ref(label, address),
            location: None,
            country_code: None,
            coordinates: None,
        };
        let mut state = geoip_state(vec![target("a", "1"), target("b", "2")]);
        apply_geoip_view(
            &mut state,
            PendingView {
                show_all: false,
                target: Some(target_ref("b", "2")),
                fallback: None,
            },
        );
        assert_eq!(state.selected, 1);
        assert!(!state.show_all);

        apply_geoip_view(
            &mut state,
            PendingView {
                show_all: true,
                target: None,
                fallback: None,
            },
        );
        assert_eq!(state.selected, 1);
        assert!(state.show_all);
    }

    #[test]
    fn geoip_targets_extract_domains_from_urls_and_ports() {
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

    #[test]
    fn forced_http_geoip_hosts_strip_paths_and_ipv6_brackets() {
        let cli = crate::cli::Cli::parse_from([
            "pingx",
            "-H",
            "example.com/path",
            "https://[2001:db8::1]/path",
        ]);
        assert_eq!(geoip_hosts(&cli), ["example.com", "2001:db8::1"]);
    }

    fn switching_app() -> PingGeoIpApp {
        PingGeoIpApp {
            base: test_base(),
            mode: AppMode::Ping,
            ping: PingState::default(),
            trace: TraceState::default(),
            geoip: GeoIpState::default(),
            session: None,
            active_probe: None,
            session_error: None,
            pending_view: None,
            trace_origin: None,
            geoip_loader: Default::default(),
            prompt: None,
            theme_picker: None,
            config_editor: None,
            config_only: false,
        }
    }

    fn test_base() -> AppBase {
        AppBase::new(
            crate::cli::Cli::try_parse_from(["pingx", "example.com"]).unwrap(),
            AppMode::Ping,
            crate::config::Config::default(),
        )
    }

    #[test]
    fn configured_ping_chart_style_reaches_draw_path() {
        let mut app = switching_app();
        app.base.config.ping.chart_style = Some(crate::config::PingChartStyle::Bar);
        update_ping(
            &mut app.ping,
            TuiEvent::PingSetup {
                target: "example.com".into(),
                protocol: "ICMP".into(),
                addresses: vec!["example.com (1.2.3.4)".into()],
                interval_secs: 1.0,
                sort_mode: crate::cli::SortMode::Default,
                locations: vec![None],
                target_refs: vec![],
            },
        );
        record_sample(&mut app.ping, 0, 1, Some(300.0));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 30)).unwrap();
        terminal.draw(|frame| draw_app(frame, &app)).unwrap();
        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .any(|cell| cell.symbol() == "▆")
        );
    }

    #[test]
    fn trace_is_available_only_for_a_selected_target() {
        let mut app = switching_app();
        assert!(app.selected_target().is_none());
        apply_event(&mut app, ping_setup(&["a", "b"]));
        app.ping.show_all = true;
        assert!(app.selected_target().is_none());
        app.ping.show_all = false;
        assert_eq!(
            app.selected_target().unwrap(),
            target_ref("example.com", "a")
        );
    }

    #[test]
    fn selection_maps_display_rows_in_both_directions() {
        let mut app = switching_app();
        apply_event(&mut app, ping_setup(&["a", "b", "c"]));
        app.ping.display_order = vec![2, 0, 1];
        app.ping.selected = 2;
        app.ping.show_all = false;
        apply_ping_view(
            &mut app.ping,
            PendingView {
                show_all: false,
                target: None,
                fallback: Some(Selection {
                    selected: 1,
                    show_all: false,
                }),
            },
        );
        assert_eq!(app.ping.selected, 0);
    }

    #[test]
    fn trace_cli_inherits_ping_protocol_and_extracts_http_hosts() {
        let tcp = crate::cli::Cli::try_parse_from(["pingx", "-T", "example.com:443"]).unwrap();
        let cli = trace_cli(
            &AppBase::new(tcp, AppMode::Ping, crate::config::Config::default()),
            AppMode::Ping,
            &TuiTargetRef {
                target: "example.com:443".into(),
                host: "example.com".into(),
                address: "192.0.2.1".into(),
            },
        )
        .unwrap();
        assert!(cli.traceroute);
        assert!(cli.tcp);
        assert_eq!(cli.targets, ["example.com:443"]);

        let http = crate::cli::Cli::try_parse_from(["pingx", "https://example.com/path"]).unwrap();
        let cli = trace_cli(
            &AppBase::new(http, AppMode::Ping, crate::config::Config::default()),
            AppMode::Ping,
            &TuiTargetRef {
                target: "https://example.com/path".into(),
                host: "example.com".into(),
                address: "192.0.2.1".into(),
            },
        )
        .unwrap();
        assert!(!cli.tcp && !cli.udp && !cli.http);
        assert_eq!(cli.targets, ["example.com"]);
    }

    #[test]
    fn trace_cli_inherits_udp_and_uses_icmp_after_geoip() {
        let udp_target = TuiTargetRef {
            target: "example.com:33434".into(),
            host: "example.com".into(),
            address: "192.0.2.1".into(),
        };
        let udp = crate::cli::Cli::try_parse_from(["pingx", "-U", "example.com:33434"]).unwrap();
        let cli = trace_cli(
            &AppBase::new(udp, AppMode::Ping, crate::config::Config::default()),
            AppMode::Ping,
            &udp_target,
        )
        .unwrap();
        assert!(cli.udp);
        assert!(!cli.tcp);
        assert_eq!(cli.targets, ["example.com:33434"]);

        let geo_target = TuiTargetRef {
            target: "example.com".into(),
            host: "example.com".into(),
            address: "192.0.2.1".into(),
        };
        let geo = crate::cli::Cli::try_parse_from(["pingx", "-g", "example.com"]).unwrap();
        let cli = trace_cli(
            &AppBase::new(geo, AppMode::GeoIp, crate::config::Config::default()),
            AppMode::GeoIp,
            &geo_target,
        )
        .unwrap();
        assert!(!cli.tcp && !cli.udp && !cli.http);
        assert_eq!(cli.targets, ["example.com"]);
    }

    #[test]
    fn ping_cli_preserves_ping_protocol_and_configured_sort_after_trace() {
        let ping =
            crate::cli::Cli::try_parse_from(["pingx", "-U", "-S", "loss", "example.com"]).unwrap();
        let base = AppBase::new(ping, AppMode::Ping, crate::config::Config::default());
        let cli = base.ping_cli(true);
        assert!(cli.udp);
        assert!(!cli.tcp);
        assert_eq!(cli.sort, crate::cli::SortMode::Loss);
        assert_eq!(cli.targets, ["example.com"]);

        let trace =
            crate::cli::Cli::try_parse_from(["pingx", "-r", "-T", "example.com:443"]).unwrap();
        let base = AppBase::new(trace, AppMode::Trace, crate::config::Config::default());
        let cli = base.ping_cli(false);
        assert!(!cli.traceroute);
        assert!(cli.tcp);
        assert_eq!(cli.targets, ["example.com:443"]);

        let geo = crate::cli::Cli::try_parse_from(["pingx", "-g", "example.com"]).unwrap();
        let base = AppBase::new(geo, AppMode::GeoIp, crate::config::Config::default());
        let cli = base.ping_cli(false);
        assert!(!cli.geo);
        assert!(!cli.tcp && !cli.udp && !cli.http);
        assert_eq!(cli.targets, ["example.com"]);
    }

    #[test]
    fn mode_switches_use_destination_configuration() {
        let config: crate::config::Config = toml::from_str(
            r#"
            [ping]
            size = 120
            timeout = 2.0
            timestamp = true
            header = ["User-Agent: pingx"]
            [traceroute]
            size = 40
            timeout = 3.0
            max_hops = 24
            "#,
        )
        .unwrap();
        let invocation = crate::cli::Invocation::try_parse_from([
            "pingx",
            "-T",
            "-s",
            "128",
            "-W",
            "4",
            "example.com",
        ])
        .unwrap();
        let ping = invocation.ping.to_cli(&config);
        let base = AppBase::new(ping, AppMode::Ping, config.clone());
        let target = target_ref("example.com", "192.0.2.1");
        let trace = trace_cli(&base, AppMode::Ping, &target).unwrap();
        assert_eq!(trace.size, Some(40));
        assert_eq!(trace.timeout, Duration::from_secs(3));
        assert_eq!(trace.max_hops, 24);
        assert!(!trace.timestamp);
        assert!(trace.headers.is_empty());
        assert!(
            crate::traceroute::validate_trace_target(&trace, "192.0.2.1".parse().unwrap()).is_ok()
        );
        let ping = base.ping_cli(false);
        assert_eq!(ping.size, Some(128));
        assert_eq!(ping.timeout, Duration::from_secs(4));

        let base = AppBase::new(trace, AppMode::Trace, config.clone());
        let ping = base.ping_cli(false);
        assert_eq!(ping.size, Some(120));
        assert_eq!(ping.timeout, Duration::from_secs(2));
        assert!(ping.timestamp);
        assert_eq!(ping.headers, ["User-Agent: pingx"]);

        let geo = crate::cli::Cli::try_parse_from(["pingx", "geo", "example.com"]).unwrap();
        let base = AppBase::new(geo, AppMode::GeoIp, config);
        assert_eq!(base.ping_cli(false).size, Some(120));
        assert_eq!(
            trace_cli(&base, AppMode::GeoIp, &target).unwrap().size,
            Some(40)
        );
    }

    #[test]
    fn target_identity_does_not_cross_target_when_the_ip_changes() {
        let refs = vec![
            target_ref("first.example", "192.0.2.1"),
            TuiTargetRef {
                target: "example.com".into(),
                host: "example.com".into(),
                address: "192.0.2.10".into(),
            },
            TuiTargetRef {
                target: "example.com".into(),
                host: "example.com".into(),
                address: "192.0.2.11".into(),
            },
        ];
        let matched = target_position(
            refs.into_iter(),
            &TuiTargetRef {
                target: "https://example.com/path".into(),
                host: "example.com".into(),
                address: "192.0.2.99".into(),
            },
        );
        assert!(matched.is_none());
    }

    #[test]
    fn target_identity_prefers_the_exact_target_when_ip_and_host_are_shared() {
        let refs = vec![
            TuiTargetRef {
                target: "example.com:443".into(),
                host: "example.com".into(),
                address: "192.0.2.1".into(),
            },
            TuiTargetRef {
                target: "example.com:80".into(),
                host: "example.com".into(),
                address: "192.0.2.1".into(),
            },
        ];
        let (position, matched) = target_position(
            refs.into_iter(),
            &TuiTargetRef {
                target: "example.com:80".into(),
                host: "example.com".into(),
                address: "192.0.2.1".into(),
            },
        )
        .unwrap();
        assert_eq!(position, 1);
        assert_eq!(matched.target, "example.com:80");
    }

    #[test]
    fn target_identity_prefers_a_changed_ip_for_the_same_target_over_a_shared_old_ip() {
        let refs = vec![
            TuiTargetRef {
                target: "example.com:443".into(),
                host: "example.com".into(),
                address: "192.0.2.1".into(),
            },
            TuiTargetRef {
                target: "example.com:80".into(),
                host: "example.com".into(),
                address: "192.0.2.2".into(),
            },
        ];
        let (position, matched) = target_position(
            refs.into_iter(),
            &TuiTargetRef {
                target: "example.com:80".into(),
                host: "example.com".into(),
                address: "192.0.2.1".into(),
            },
        )
        .unwrap();
        assert_eq!(position, 1);
        assert_eq!(matched.address, "192.0.2.2");
    }

    #[test]
    fn pending_view_captures_all_and_selected_states() {
        let mut app = switching_app();
        apply_event(&mut app, ping_setup(&["a", "b"]));
        app.ping.show_all = false;
        app.ping.selected = 1;
        let view = pending_view(&app).unwrap();
        assert!(!view.show_all);
        assert_eq!(view.target.unwrap().address, "b");

        app.ping.show_all = true;
        let view = pending_view(&app).unwrap();
        assert!(view.show_all);
        assert!(view.target.is_none());

        app.mode = AppMode::Trace;
        app.trace_origin = Some(TraceOrigin {
            target: target_ref("example.com", "b"),
        });
        let view = pending_view(&app).unwrap();
        assert!(!view.show_all);
        assert_eq!(view.target.unwrap().address, "b");
    }

    #[tokio::test]
    async fn failed_session_retains_error_and_drains_last_updates() {
        let mut app = switching_app();
        app.session = Some(PingSession::spawn(|updates, _cancel| async move {
            updates.send(ping_setup(&["a"])).await?;
            anyhow::bail!("probe failed")
        }));
        while !app.session.as_ref().unwrap().task.is_finished() {
            tokio::task::yield_now().await;
        }
        poll_session(&mut app).await.unwrap();
        assert_eq!(app.ping.addresses, ["a"]);
        assert_eq!(app.ping.status, "Error");
        assert_eq!(
            app.session_error.as_ref().unwrap().to_string(),
            "probe failed"
        );
    }

    #[tokio::test]
    async fn invalid_trace_size_preserves_running_ping() {
        let mut app = switching_app();
        let mut config = crate::config::Config::default();
        config.traceroute.size = Some(56);
        app.base = AppBase::new(
            crate::cli::Cli::try_parse_from(["pingx", "-T", "-s", "56", "192.0.2.1"]).unwrap(),
            AppMode::Ping,
            config,
        );
        app.ping.addresses = vec!["192.0.2.1".into()];
        app.ping.target_refs = vec![target_ref("192.0.2.1", "192.0.2.1")];
        app.session = Some(PingSession::spawn(|_, _| async {
            std::future::pending().await
        }));
        request_trace(&mut app).await.unwrap();
        assert_eq!(app.mode, AppMode::Ping);
        assert!(!app.session.as_ref().unwrap().task.is_finished());
        assert!(app.prompt.is_none());
        app.stop_session().await;
    }

    #[tokio::test]
    async fn stopping_session_aborts_probe_work() {
        let mut app = switching_app();
        let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
        app.session = Some(PingSession::spawn(|_, _| async move {
            let _sender = sender;
            std::future::pending().await
        }));
        apply_event(&mut app, ping_setup(&["a", "b"]));
        app.stop_session().await;
        assert!(receiver.await.is_err());
        assert!(app.session.is_none());
    }

    #[tokio::test]
    async fn starting_ping_cancels_pending_geoip_work() {
        let mut app = switching_app();
        let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
        app.geoip_loader.spawn(async move {
            let _sender = sender;
            std::future::pending().await
        });
        let session = PingSession::spawn(|_, _| async { Ok(()) });
        start_ping(&mut app, session, None).await;
        assert!(receiver.await.is_err());
        assert!(app.geoip_loader.is_empty());
    }

    #[tokio::test]
    async fn starting_ping_discards_previous_session_state() {
        let mut app = switching_app();
        apply_event(&mut app, ping_setup(&["a", "b"]));
        app.trace.status = "Probing".to_string();
        app.geoip.status = "Ready".to_string();
        let session = PingSession::spawn(|_, _| async { std::future::pending().await });
        start_ping(&mut app, session, None).await;
        assert_eq!(app.mode, AppMode::Ping);
        assert!(app.ping.addresses.is_empty());
        assert!(app.trace.hops.is_empty());
        assert_eq!(app.trace.status, "");
        assert!(app.geoip.targets.is_empty());
        assert_eq!(app.geoip.status, "");
    }

    #[tokio::test]
    async fn starting_trace_discards_previous_session_state() {
        let mut app = switching_app();
        let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
        app.session = Some(PingSession::spawn(|_, _| async move {
            let _sender = sender;
            std::future::pending().await
        }));
        apply_event(&mut app, ping_setup(&["a", "b"]));
        let session = PingSession::spawn(|_, _| async { std::future::pending().await });
        start_trace_session(
            &mut app,
            session,
            Some(TraceOrigin {
                target: target_ref("example.com", "a"),
            }),
        )
        .await;
        assert!(receiver.await.is_err());
        assert_eq!(app.mode, AppMode::Trace);
        assert_eq!(app.trace.status, "Starting");
        assert!(app.ping.addresses.is_empty());
        assert!(app.geoip.targets.is_empty());
        assert_eq!(
            app.trace_origin.as_ref().unwrap().target,
            target_ref("example.com", "a")
        );
    }

    #[test]
    fn restart_only_depends_on_effective_probe_parameters() {
        let config: crate::config::Config = toml::from_str(
            "[ping]\nsize = 96\ntimeout = 3.0\ncount = 4\ndeadline = 30.0\n[traceroute]\nsize = 40\ntimeout = 2.0\nmax_hops = 20\n",
        ).unwrap();
        let tcp = crate::cli::Cli::parse_from(["pingx", "-T", "-W", "1", "example.com"]);
        assert!(!probe_config_changed(&tcp, &tcp.with_config(&config), None));
        let icmp = crate::cli::Cli::parse_from(["pingx", "-W", "1", "example.com"]);
        assert!(probe_config_changed(
            &icmp,
            &icmp.with_config(&config),
            None
        ));

        let trace = crate::cli::Cli::parse_from([
            "pingx",
            "traceroute",
            "-T",
            "-W",
            "1",
            "--max-hops",
            "32",
            "192.0.2.1",
        ]);
        let next = trace.with_config(&config);
        assert_eq!(next.max_hops, 32);
        assert!(!probe_config_changed(
            &trace,
            &next,
            Some("192.0.2.1".parse().unwrap())
        ));
    }

    #[tokio::test]
    async fn settings_return_to_the_previous_mode_and_preserve_the_session_on_discard() {
        for mode in [AppMode::Ping, AppMode::Trace, AppMode::GeoIp] {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("config.toml");
            let mut app = switching_app();
            app.mode = mode;
            app.session = Some(PingSession::spawn(|_, _| std::future::pending()));
            let task_id = app.session.as_ref().unwrap().task.id();
            app.config_editor = Some(ConfigEditor::new(
                crate::config::ConfigManager::from_path(path.clone()).unwrap(),
                (app.base.theme, app.base.background_enabled),
                app.base.cli.overrides,
            ));
            let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
            assert!(!handle_config_input(&mut app, key(KeyCode::Tab)).await);
            assert!(!handle_config_input(&mut app, key(KeyCode::Esc)).await);
            assert!(app.config_editor.is_none());
            assert_eq!(app.mode, mode);
            assert_eq!(app.session.as_ref().unwrap().task.id(), task_id);
            assert!(!path.exists());

            app.config_editor = Some(ConfigEditor::new(
                crate::config::ConfigManager::from_path(path.clone()).unwrap(),
                (app.base.theme, app.base.background_enabled),
                app.base.cli.overrides,
            ));
            assert!(!handle_config_input(&mut app, key(KeyCode::Down)).await);
            assert!(!handle_config_input(&mut app, key(KeyCode::Tab)).await);
            assert!(!handle_config_input(&mut app, key(KeyCode::F(10))).await);
            assert!(app.config_editor.is_none());
            assert_eq!(app.mode, mode);
            assert_eq!(app.session.as_ref().unwrap().task.id(), task_id);
            let saved = crate::config::ConfigManager::from_path(path).unwrap();
            assert_eq!(saved.config.output, Some(crate::cli::OutputMode::Text));
        }
    }

    #[tokio::test]
    async fn direct_input_save_displays_restart_notice_before_saving() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let mut app = switching_app();
        app.base.cli.targets = vec!["127.0.0.1".to_owned()];
        app.active_probe = Some(app.base.cli.clone());
        app.session = Some(PingSession::spawn(|_, _| std::future::pending()));
        let task_id = app.session.as_ref().unwrap().task.id();
        apply_event(&mut app, ping_setup(&["127.0.0.1"]));
        record_sample(&mut app.ping, 0, 1, Some(3.0));
        app.config_editor = Some(ConfigEditor::new(
            crate::config::ConfigManager::from_path(path.clone()).unwrap(),
            (app.base.theme, app.base.background_enabled),
            app.base.cli.overrides,
        ));
        let editor = app.config_editor.as_mut().unwrap();
        for _ in 0..4 {
            editor.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        editor.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        let save = Event::Key(KeyEvent::new(KeyCode::F(10), KeyModifiers::NONE));
        assert!(!handle_config_input(&mut app, save.clone()).await);
        assert!(!path.exists());
        assert_eq!(app.session.as_ref().unwrap().task.id(), task_id);
        assert_eq!(app.ping.samples[0].get(&1), Some(&Some(3.0)));
        let editor = app.config_editor.as_mut().unwrap();
        assert_eq!(editor.config().ping.interval, Some(2.0));
        assert!(!editor.restart_notice_shown);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 36)).unwrap();
        terminal
            .draw(|frame| editor.draw(frame, Some(CONFIG_RESTART_NOTICE)))
            .unwrap();
        assert!(editor.restart_notice_shown);
        assert!(!handle_config_input(&mut app, save).await);
        assert!(app.config_editor.is_none());
        assert_ne!(app.session.as_ref().unwrap().task.id(), task_id);
        assert!(app.ping.samples.is_empty());
        assert_eq!(
            crate::config::ConfigManager::from_path(path)
                .unwrap()
                .config
                .ping
                .interval,
            Some(2.0)
        );
        app.stop_session().await;
    }

    #[tokio::test]
    async fn returning_from_trace_applies_saved_ping_sort() {
        let mut app = switching_app();
        app.mode = AppMode::Trace;
        app.base.cli.targets = vec!["127.0.0.1".to_owned()];
        let mut config = app.base.config.clone();
        config.ping.sort = Some(crate::cli::SortMode::Loss);
        apply_saved_config(&mut app, config, None).await;
        let cli = app.base.ping_cli(true);
        assert_eq!(cli.sort, crate::cli::SortMode::Loss);
        start_requested_ping(&mut app, cli, None, true)
            .await
            .unwrap();
        assert_eq!(
            app.active_probe.as_ref().unwrap().sort,
            crate::cli::SortMode::Loss
        );
        app.stop_session().await;
    }

    #[tokio::test]
    async fn saving_visual_settings_preserves_statistics_and_probe_changes_restart() {
        let mut app = switching_app();
        app.active_probe = Some(app.base.cli.clone());
        app.session = Some(PingSession::spawn(|_, _| std::future::pending()));
        let task_id = app.session.as_ref().unwrap().task.id();
        apply_event(&mut app, ping_setup(&["192.0.2.1"]));
        record_sample(&mut app.ping, 0, 1, Some(3.0));

        let mut config: crate::config::Config =
            toml::from_str("theme = 'nord'\n[ping]\nsort = 'loss'\nchart_style = 'bar'\n").unwrap();
        apply_saved_config(&mut app, config.clone(), None).await;
        assert_eq!(app.base.theme, crate::cli::ThemeName::Nord);
        assert_eq!(app.ping.sort_mode, crate::cli::SortMode::Loss);
        assert_eq!(app.ping.samples[0].get(&1), Some(&Some(3.0)));
        assert_eq!(app.session.as_ref().unwrap().task.id(), task_id);

        apply_event(&mut app, ping_setup(&["192.0.2.1"]));
        assert_eq!(app.ping.sort_mode, crate::cli::SortMode::Loss);

        config.ping.interval = Some(0.5);
        app.active_probe.as_mut().unwrap().targets = vec!["127.0.0.1".to_owned()];
        apply_saved_config(&mut app, config, None).await;
        assert_eq!(app.mode, AppMode::Ping);
        assert!(app.ping.samples.is_empty());
        assert_ne!(app.session.as_ref().unwrap().task.id(), task_id);
        assert_eq!(
            app.active_probe.as_ref().unwrap().interval,
            Duration::from_millis(500)
        );
        app.stop_session().await;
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
        #[serde(default)]
        target_refs: Vec<TuiTargetRef>,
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
        #[serde(default)]
        settled_hops: Option<u8>,
        endpoint: Option<TuiTraceNode>,
    },
    TraceLiveUpdate {
        hops: Vec<TuiTraceLiveHop>,
        sent_hops: u8,
        settled_hops: u8,
        terminal_hop: Option<u8>,
        endpoint: Option<TuiTraceLiveEndpoint>,
        status: String,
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
    Scroll {
        column: u16,
        row: u16,
        width: u16,
        height: u16,
        delta: i8,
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
pub struct TuiTraceLiveHop {
    pub hop: TuiTraceHop,
    pub stats: TuiPingStats,
    pub settled: u64,
    pub node_recency: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TuiTraceLiveEndpoint {
    pub node: TuiTraceNode,
    pub stats: TuiPingStats,
    pub settled: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TuiTraceNode {
    pub ip: String,
    pub rtt_ms: f64,
    #[serde(default)]
    pub location: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TuiTargetRef {
    pub target: String,
    pub host: String,
    pub address: String,
}

impl TuiTargetRef {
    pub fn matches(&self, other: &Self) -> bool {
        self.address == other.address && self.target == other.target
    }
}

#[derive(Debug, Clone)]
pub struct TuiGeoIpTarget {
    pub label: String,
    pub target_ref: TuiTargetRef,
    pub location: Option<String>,
    pub country_code: Option<String>,
    pub coordinates: Option<TuiGeoCoordinates>,
}

impl TuiGeoIpTarget {
    pub fn from_record(
        label: String,
        target_ref: TuiTargetRef,
        record: crate::geoip::GeoRecord,
        country_code: Option<String>,
        coordinates: Option<TuiGeoCoordinates>,
    ) -> Self {
        Self {
            label,
            target_ref,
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
    target_refs: Vec<TuiTargetRef>,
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
    bar_slide: Option<(usize, Instant)>,
    stats: Vec<TuiPingStats>,
    settled: Vec<u64>,
    latest: Vec<u64>,
    scroll: targets::Scroll,
    notifications: Notifications,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum TraceFlowPhase {
    #[default]
    Probing,
    Drawing {
        from: usize,
        to: usize,
        started_at: Instant,
        duration: Duration,
    },
    LiveDrawing,
    Waiting,
    Flowing {
        started_at: Instant,
    },
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct TraceEdgeKey {
    from_step: u16,
    from_ip: String,
    to_step: u16,
    to_ip: String,
}

#[derive(Clone, Debug)]
struct TraceEdgeAnimation {
    from: (f64, f64),
    to: (f64, f64),
    started_at: Instant,
    duration: Duration,
}

struct TraceRouteEdge {
    key: TraceEdgeKey,
    from: (f64, f64),
    to: (f64, f64),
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
    flow_phase: TraceFlowPhase,
    edge_animations: BTreeMap<TraceEdgeKey, TraceEdgeAnimation>,
    route_nodes: BTreeMap<u8, TuiTraceNode>,
    probe_finished: bool,
    settled_hops: Option<u8>,
    hops: Vec<TuiTraceHop>,
    endpoint: Option<TuiTraceNode>,
    live: bool,
    live_hops: BTreeMap<u8, TuiTraceLiveHop>,
    endpoint_stats: Option<(TuiPingStats, u64)>,
    scroll: targets::Scroll,
    geo: Option<crate::geoip::GeoIpManager>,
    map_cache: std::cell::RefCell<Option<map::MapCache>>,
    map_view_cache: std::cell::RefCell<Option<map::ViewCache>>,
    notifications: Notifications,
}

#[derive(Default)]
struct GeoIpState {
    targets: Vec<TuiGeoIpTarget>,
    selected: usize,
    show_all: bool,
    scroll: targets::Scroll,
    status: String,
    pulse: bool,
    ripple_selected: Option<usize>,
    ripple_started_at: Option<Instant>,
    map_cache: std::cell::RefCell<Option<map::MapCache>>,
    map_view_cache: std::cell::RefCell<Option<map::ViewCache>>,
    notifications: Notifications,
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
    fn resume() -> Result<()> {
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
        Ok(())
    }

    fn enter() -> Result<(Self, TuiTerminal)> {
        Self::resume()?;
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

impl PingSession {
    pub(crate) fn spawn<F: Future<Output = Result<()>> + Send + 'static>(
        run: impl FnOnce(mpsc::Sender<TuiEvent>, watch::Receiver<bool>) -> F,
    ) -> Self {
        let (sender, updates) = mpsc::channel(128);
        let (cancel, receiver) = watch::channel(false);
        let task = tokio::spawn(run(sender, receiver));
        Self {
            updates,
            task,
            cancel,
        }
    }
}

impl Drop for PingSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum AppMode {
    Ping,
    Trace,
    GeoIp,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Selection {
    selected: usize,
    show_all: bool,
}

impl Selection {
    fn clamp(self, count: usize) -> (usize, bool) {
        (
            self.selected.min(count.saturating_sub(1)),
            self.show_all && count > 1,
        )
    }
}

#[derive(Clone)]
struct AppBase {
    cli: crate::cli::Cli,
    config: crate::config::Config,
    initial_mode: AppMode,
    theme: crate::cli::ThemeName,
    background_enabled: bool,
}

impl AppBase {
    fn new(cli: crate::cli::Cli, initial_mode: AppMode, config: crate::config::Config) -> Self {
        let theme = cli.theme.unwrap_or_default();
        let background_enabled = cli.background.unwrap_or(true);
        Self {
            cli,
            config,
            initial_mode,
            theme,
            background_enabled,
        }
    }

    fn ping_cli(&self, reset_sort: bool) -> crate::cli::Cli {
        let mut cli = self.cli.clone();
        if self.initial_mode != AppMode::Ping {
            cli = crate::cli::PingArgs {
                targets: cli.targets,
                interface: cli.interface,
                ipv4: cli.ipv4,
                ipv6: cli.ipv6,
                tcp: cli.tcp,
                udp: cli.udp,
                http: cli.http,
                ..Default::default()
            }
            .to_cli(&self.config);
        }
        cli.geo = false;
        cli.fetch_geo = false;
        cli.traceroute = false;
        cli.output = Some(crate::cli::OutputMode::Tui);
        cli.theme = Some(self.theme);
        cli.background = Some(self.background_enabled);
        if self.initial_mode == AppMode::GeoIp {
            cli = crate::session::PingLauncher::from_geoip(cli).cli().clone();
        }
        if reset_sort {
            cli.sort = cli.with_config(&self.config).sort;
        }
        cli
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct PendingView {
    show_all: bool,
    target: Option<TuiTargetRef>,
    fallback: Option<Selection>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct PingResume {
    view: Option<PendingView>,
    reset_sort: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct TraceResume {
    source_mode: AppMode,
    target: TuiTargetRef,
}

#[derive(Clone)]
struct TraceOrigin {
    target: TuiTargetRef,
}

enum PendingStart {
    Ping {
        cli: crate::cli::Cli,
        view: Option<PendingView>,
        reset_sort: bool,
    },
    Trace {
        cli: crate::cli::Cli,
        target_ip: std::net::IpAddr,
        origin: TraceOrigin,
    },
}

struct StartPrompt {
    reason: String,
    start: PendingStart,
}

struct PingGeoIpApp {
    base: AppBase,
    mode: AppMode,
    ping: PingState,
    trace: TraceState,
    geoip: GeoIpState,
    session: Option<PingSession>,
    active_probe: Option<crate::cli::Cli>,
    session_error: Option<anyhow::Error>,
    pending_view: Option<PendingView>,
    trace_origin: Option<TraceOrigin>,
    geoip_loader: tokio::task::JoinSet<GeoLookup>,
    prompt: Option<StartPrompt>,
    theme_picker: Option<ThemePicker>,
    config_editor: Option<ConfigEditor>,
    config_only: bool,
}

struct ThemePicker {
    selected: usize,
    original: crate::cli::ThemeName,
    original_background: bool,
    background_enabled: bool,
    error: Option<String>,
}

#[derive(Clone, Copy)]
struct ThemePickerLayout {
    rect: Rect,
    list: Rect,
    error: Option<Rect>,
    footer: Rect,
    first: usize,
    visible: usize,
}

impl PingGeoIpApp {
    fn selected_target(&self) -> Option<TuiTargetRef> {
        match self.mode {
            AppMode::Ping if !self.ping.show_all && !self.ping.addresses.is_empty() => {
                self.ping.target_refs.get(self.ping.selected).cloned()
            }
            AppMode::GeoIp if !self.geoip.show_all && !self.geoip.targets.is_empty() => self
                .geoip
                .targets
                .get(self.geoip.selected)
                .map(|target| target.target_ref.clone()),
            AppMode::Ping | AppMode::Trace | AppMode::GeoIp => None,
        }
    }

    async fn stop_session(&mut self) {
        if let Some(mut session) = self.session.take() {
            session.task.abort();
            let _ = (&mut session.task).await;
        }
        self.session_error = None;
    }
}

pub async fn run_ping(
    cli: crate::cli::Cli,
    session: PingSession,
    pending: Option<PendingView>,
) -> Result<bool> {
    let base = AppBase::new(
        cli,
        AppMode::Ping,
        crate::config::ConfigManager::new()?.config,
    );
    let active = base.cli.clone();
    run_ping_selected(base, active, session, pending).await
}

pub async fn run_config(
    manager: crate::config::ConfigManager,
    output: Option<crate::cli::OutputMode>,
) -> Result<bool> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;
    let cli = crate::cli::PingArgs {
        output,
        ..Default::default()
    }
    .to_cli(&manager.config);
    let base = AppBase::new(cli, AppMode::Ping, manager.config.clone());
    let config_editor = ConfigEditor::new(
        manager,
        (base.theme, base.background_enabled),
        base.cli.overrides,
    );
    let mut app = PingGeoIpApp {
        base,
        mode: AppMode::Ping,
        ping: PingState::default(),
        trace: TraceState::default(),
        geoip: GeoIpState::default(),
        session: None,
        active_probe: None,
        session_error: None,
        pending_view: None,
        trace_origin: None,
        geoip_loader: Default::default(),
        prompt: None,
        theme_picker: None,
        config_editor: Some(config_editor),
        config_only: true,
    };
    run_app_loop(&mut terminal, &mut app).await
}

async fn run_ping_selected(
    base: AppBase,
    active: crate::cli::Cli,
    session: PingSession,
    pending: Option<PendingView>,
) -> Result<bool> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;
    let mut app = PingGeoIpApp {
        base,
        mode: AppMode::Ping,
        ping: PingState::default(),
        trace: TraceState::default(),
        geoip: GeoIpState::default(),
        session: Some(session),
        active_probe: Some(active),
        session_error: None,
        pending_view: pending,
        trace_origin: None,
        geoip_loader: Default::default(),
        prompt: None,
        theme_picker: None,
        config_editor: None,
        config_only: false,
    };
    run_app_loop(&mut terminal, &mut app).await
}

pub async fn run_geoip(cli: crate::cli::Cli, targets: Vec<TuiGeoIpTarget>) -> Result<bool> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;
    let base = AppBase::new(
        cli,
        AppMode::GeoIp,
        crate::config::ConfigManager::new()?.config,
    );
    let mut app = PingGeoIpApp {
        base,
        mode: AppMode::GeoIp,
        ping: PingState::default(),
        trace: TraceState::default(),
        geoip: geoip_state(targets),
        session: None,
        active_probe: None,
        session_error: None,
        pending_view: None,
        trace_origin: None,
        geoip_loader: Default::default(),
        prompt: None,
        theme_picker: None,
        config_editor: None,
        config_only: false,
    };
    run_app_loop(&mut terminal, &mut app).await
}

pub async fn run_trace(cli: crate::cli::Cli, session: PingSession) -> Result<bool> {
    let base = AppBase::new(
        cli,
        AppMode::Trace,
        crate::config::ConfigManager::new()?.config,
    );
    let active = base.cli.clone();
    run_trace_selected(base, active, session, None).await
}

async fn run_trace_selected(
    base: AppBase,
    active: crate::cli::Cli,
    session: PingSession,
    origin: Option<TraceOrigin>,
) -> Result<bool> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;
    let mut app = PingGeoIpApp {
        base,
        mode: AppMode::Trace,
        ping: PingState::default(),
        trace: TraceState {
            status: "Starting".to_string(),
            ..Default::default()
        },
        geoip: GeoIpState::default(),
        session: Some(session),
        active_probe: Some(active),
        session_error: None,
        pending_view: None,
        trace_origin: origin,
        geoip_loader: Default::default(),
        prompt: None,
        theme_picker: None,
        config_editor: None,
        config_only: false,
    };
    run_app_loop(&mut terminal, &mut app).await
}

#[cfg(target_os = "linux")]
fn initial_mode(cli: &crate::cli::Cli) -> AppMode {
    if cli.traceroute {
        AppMode::Trace
    } else if cli.geo {
        AppMode::GeoIp
    } else {
        AppMode::Ping
    }
}

#[cfg(target_os = "linux")]
pub async fn resume_ping(cli: crate::cli::Cli, value: &str) -> Result<bool> {
    let resume: PingResume = serde_json::from_str(value).context("parse Ping resume context")?;
    let mode = initial_mode(&cli);
    let base = AppBase::new(cli, mode, crate::config::ConfigManager::new()?.config);
    let launcher = crate::session::PingLauncher::new(base.ping_cli(resume.reset_sort));
    anyhow::ensure!(
        launcher.authorization_needed().await?.is_none(),
        "Raw socket privileges are still unavailable after restart"
    );
    let session = launcher.spawn()?;
    run_ping_selected(base, launcher.cli().clone(), session, resume.view).await
}

#[cfg(target_os = "linux")]
pub async fn resume_trace(cli: crate::cli::Cli, value: &str) -> Result<bool> {
    let resume: TraceResume =
        serde_json::from_str(value).context("parse traceroute resume context")?;
    anyhow::ensure!(
        matches!(resume.source_mode, AppMode::Ping | AppMode::GeoIp),
        "invalid traceroute resume source mode"
    );
    let target_ip = resume
        .target
        .address
        .parse()
        .with_context(|| format!("invalid target address {}", resume.target.address))?;
    let mode = initial_mode(&cli);
    let base = AppBase::new(cli, mode, crate::config::ConfigManager::new()?.config);
    let trace_cli = trace_cli(&base, resume.source_mode, &resume.target)?;
    let launcher = crate::traceroute::TraceLauncher::new(trace_cli.clone()).with_target(target_ip);
    anyhow::ensure!(
        launcher.authorization_needed().await?.is_none(),
        "Raw socket privileges are still unavailable after restart"
    );
    let session = launcher.spawn()?;
    run_trace_selected(
        base,
        trace_cli,
        session,
        Some(TraceOrigin {
            target: resume.target,
        }),
    )
    .await
}

fn mode_frame_interval(mode: AppMode) -> Duration {
    match mode {
        AppMode::Ping => PING_FRAME_INTERVAL,
        AppMode::Trace | AppMode::GeoIp => map_effect::FRAME_INTERVAL,
    }
}

fn draw_app(frame: &mut Frame, app: &PingGeoIpApp) {
    paint_background(frame, app.base.theme, app.base.background_enabled);
    match app.mode {
        AppMode::Ping => draw_ping_with_style(
            frame,
            &app.ping,
            app.base.config.ping.chart_style.unwrap_or_default(),
        ),
        AppMode::Trace => draw_trace(frame, &app.trace),
        AppMode::GeoIp => draw_geoip(frame, &app.geoip),
    }
    if let Some(prompt) = &app.prompt {
        draw_authorization_prompt(frame, &prompt.reason);
    }
    if let Some(picker) = &app.theme_picker {
        draw_theme_picker(frame, picker);
    }
}

fn paint_background(frame: &mut Frame, name: crate::cli::ThemeName, background: bool) {
    theme::set_active(name, background);
    if let Some(background) = theme().background {
        frame.render_widget(
            Block::default().style(Style::default().bg(background)),
            frame.area(),
        );
    }
}

fn theme_names() -> Vec<crate::cli::ThemeName> {
    use clap::ValueEnum;
    let mut names = crate::cli::ThemeName::value_variants().to_vec();
    names.sort_by_key(|name| name.to_possible_value().unwrap().get_name().to_owned());
    names
}

fn theme_picker_footer(picker: &ThemePicker, width: u16) -> Vec<Line<'static>> {
    let background_action = format!(
        "background: {}",
        if picker.background_enabled {
            "on"
        } else {
            "off"
        }
    );
    shortcut_lines(
        &[
            ("↑/↓", "select"),
            ("b", background_action.as_str()),
            ("Enter", "save"),
            ("Esc", "cancel"),
        ],
        width,
    )
}

fn theme_picker_layout(area: Rect, picker: &ThemePicker) -> Option<ThemePickerLayout> {
    let area = viewport(area);
    let names_count = theme_names().len();
    let error_rows = u16::from(picker.error.is_some());
    let width = area.width.saturating_sub(8).clamp(30, 60);
    let footer_rows = u16::try_from(
        theme_picker_footer(picker, width.saturating_sub(4))
            .len()
            .max(1),
    )
    .unwrap_or(u16::MAX);
    let desired_height = u16::try_from(names_count)
        .unwrap_or(u16::MAX)
        .saturating_add(error_rows)
        .saturating_add(footer_rows)
        .saturating_add(2);
    let height = desired_height.min(area.height.saturating_sub(2));
    if area.width < width || height < 7 {
        return None;
    }
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let inner = panel("Theme").inner(rect);
    let footer_height = footer_rows.min(inner.height);
    let footer = Rect::new(
        inner.x,
        inner.bottom().saturating_sub(footer_height),
        inner.width,
        footer_height,
    );
    let error_height = u16::from(picker.error.is_some() && inner.height > footer_height);
    let error =
        (error_height > 0).then(|| Rect::new(inner.x, footer.y.saturating_sub(1), inner.width, 1));
    let list_height = inner
        .height
        .saturating_sub(footer_height)
        .saturating_sub(error_height);
    if list_height == 0 {
        return None;
    }
    let list = Rect::new(inner.x, inner.y, inner.width, list_height);
    let visible = usize::from(list_height).min(names_count);
    let first = picker.selected.saturating_sub(visible.saturating_sub(1));
    Some(ThemePickerLayout {
        rect,
        list,
        error,
        footer,
        first,
        visible,
    })
}

fn draw_theme_picker(frame: &mut Frame, picker: &ThemePicker) {
    let Some(layout) = theme_picker_layout(frame.area(), picker) else {
        return;
    };
    let names = theme_names();
    frame.render_widget(Clear, layout.rect);
    frame.render_widget(panel("Theme"), layout.rect);
    let items = names
        .iter()
        .skip(layout.first)
        .take(layout.visible)
        .map(|name| {
            ListItem::new(
                name.to_possible_value()
                    .unwrap()
                    .get_name()
                    .replace('-', " "),
            )
        });
    let mut selection =
        ListState::default().with_selected(Some(picker.selected.saturating_sub(layout.first)));
    let mut list_area = layout.list;
    if names.len() > layout.visible {
        list_area.width = list_area.width.saturating_sub(1);
    }
    frame.render_stateful_widget(
        List::new(items)
            .style(Style::default().fg(theme().text))
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)),
        list_area,
        &mut selection,
    );
    targets::draw_scrollbar(frame, layout.list, names.len(), layout.first);
    if let (Some(error), Some(area)) = (&picker.error, layout.error) {
        frame.render_widget(
            Paragraph::new(error.as_str()).style(Style::default().fg(theme().destination)),
            area,
        );
    }
    let footer = theme_picker_footer(picker, layout.footer.width);
    frame.render_widget(Paragraph::new(footer), layout.footer);
}

fn open_theme_picker(app: &mut PingGeoIpApp) {
    let names = theme_names();
    let current = app.base.theme;
    let selected = names.iter().position(|name| *name == current).unwrap_or(0);
    app.theme_picker = Some(ThemePicker {
        selected,
        original: current,
        original_background: app.base.background_enabled,
        background_enabled: app.base.background_enabled,
        error: None,
    });
}

fn set_theme_picker_selection(app: &mut PingGeoIpApp, selected: usize) {
    let names = theme_names();
    if selected >= names.len() {
        return;
    }
    let Some(picker) = app.theme_picker.as_mut() else {
        return;
    };
    picker.selected = selected;
    picker.error = None;
    app.base.theme = names[selected];
}

fn move_theme_picker(app: &mut PingGeoIpApp, delta: isize) {
    let count = theme_names().len();
    let Some(picker) = app.theme_picker.as_ref() else {
        return;
    };
    let selected = picker
        .selected
        .saturating_add_signed(delta)
        .min(count.saturating_sub(1));
    set_theme_picker_selection(app, selected);
}

fn toggle_theme_picker_background(app: &mut PingGeoIpApp) {
    let Some(picker) = app.theme_picker.as_mut() else {
        return;
    };
    picker.background_enabled = !picker.background_enabled;
    picker.error = None;
    app.base.background_enabled = picker.background_enabled;
}

fn handle_theme_picker_key(app: &mut PingGeoIpApp, key: KeyCode) {
    match key {
        KeyCode::Up => move_theme_picker(app, -1),
        KeyCode::Down => move_theme_picker(app, 1),
        KeyCode::Char('b') => toggle_theme_picker_background(app),
        KeyCode::Enter => confirm_theme_picker(app),
        KeyCode::Esc => cancel_theme_picker(app),
        _ => {}
    }
}

fn handle_theme_picker_mouse(app: &mut PingGeoIpApp, area: Rect, mouse: &MouseEvent) -> bool {
    let Some(picker) = app.theme_picker.as_ref() else {
        return false;
    };
    let Some(layout) = theme_picker_layout(area, picker) else {
        return false;
    };
    if !layout.list.contains((mouse.column, mouse.row).into()) {
        return false;
    }
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            let row = usize::from(mouse.row.saturating_sub(layout.list.y));
            set_theme_picker_selection(app, layout.first + row);
        }
        MouseEventKind::ScrollUp => move_theme_picker(app, -1),
        MouseEventKind::ScrollDown => move_theme_picker(app, 1),
        _ => {}
    }
    true
}

fn confirm_theme_picker(app: &mut PingGeoIpApp) {
    confirm_theme_picker_with(app, crate::config::ConfigManager::save_theme);
}

fn confirm_theme_picker_with(
    app: &mut PingGeoIpApp,
    save: impl FnOnce(crate::cli::ThemeName, bool) -> Result<()>,
) {
    let Some(picker) = app.theme_picker.as_ref() else {
        return;
    };
    let theme = theme_names()[picker.selected];
    let background = picker.background_enabled;
    match save(theme, background) {
        Ok(()) => app.theme_picker = None,
        Err(error) => {
            if let Some(picker) = app.theme_picker.as_mut() {
                picker.error = Some(format!("Save failed: {error}"));
            }
        }
    }
}

fn cancel_theme_picker(app: &mut PingGeoIpApp) {
    if let Some(picker) = app.theme_picker.take() {
        app.base.theme = picker.original;
        app.base.background_enabled = picker.original_background;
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
        Line::from(Span::styled(
            reason.to_string(),
            Style::default().fg(theme().text),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "y",
                Style::default()
                    .fg(theme().primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" authorize    "),
            Span::styled(
                "n",
                Style::default()
                    .fg(theme().primary)
                    .add_modifier(Modifier::BOLD),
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

fn common_key(key: &KeyEvent) -> Option<TuiEvent> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    match key.code {
        KeyCode::Char('a') => Some(TuiEvent::ToggleAll),
        KeyCode::Char('s') => Some(TuiEvent::ToggleSort),
        KeyCode::Up => Some(TuiEvent::Navigate(-1)),
        KeyCode::Down => Some(TuiEvent::Navigate(1)),
        KeyCode::Tab | KeyCode::BackTab => {
            let backwards =
                key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
            Some(TuiEvent::Navigate(if backwards { -1 } else { 1 }))
        }
        _ => None,
    }
}

fn common_input(terminal: &TuiTerminal, event: &Event) -> Result<Option<TuiEvent>> {
    Ok(match event {
        Event::Key(key) => common_key(key),
        Event::Mouse(mouse) => match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let size = terminal.size().context("read terminal size")?;
                Some(TuiEvent::Mouse {
                    column: mouse.column,
                    row: mouse.row,
                    width: size.width,
                    height: size.height,
                })
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let size = terminal.size().context("read terminal size")?;
                Some(TuiEvent::Scroll {
                    column: mouse.column,
                    row: mouse.row,
                    width: size.width,
                    height: size.height,
                    delta: if mouse.kind == MouseEventKind::ScrollUp {
                        -1
                    } else {
                        1
                    },
                })
            }
            _ => None,
        },
        _ => None,
    })
}

async fn run_app_loop(terminal: &mut TuiTerminal, app: &mut PingGeoIpApp) -> Result<bool> {
    let mut frame_interval = mode_frame_interval(app.mode);
    let mut ticker = tokio::time::interval(frame_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pulse_at = Instant::now();
    let mut quit = false;
    loop {
        ticker.tick().await;
        drain_session_updates(app);
        poll_session(app).await?;
        drain_geoip_loader(app);
        if quit && app.session.is_none() {
            break;
        }
        if !quit {
            if pulse_at.elapsed() >= map_effect::BLINK_INTERVAL {
                pulse_at = Instant::now();
                apply_event(app, TuiEvent::Tick);
            }
            while event::poll(Duration::ZERO).context("poll terminal input")? {
                let input = event::read().context("read terminal input")?;
                if quit_on_ctrl_c(&input, app) {
                    quit = true;
                    break;
                }
                if app.config_editor.is_some() {
                    if handle_config_input(app, input).await {
                        return Ok(false);
                    }
                    continue;
                }
                if let Event::Key(key) = &input
                    && key.kind == KeyEventKind::Press
                    && key.code == KeyCode::F(2)
                {
                    open_config_editor(app);
                    continue;
                }
                if app.theme_picker.is_some()
                    && let Event::Mouse(mouse) = &input
                {
                    let size = terminal.size().context("read terminal size")?;
                    let area = Rect::new(0, 0, size.width, size.height);
                    handle_theme_picker_mouse(app, area, mouse);
                    continue;
                }
                if app.prompt.is_none()
                    && app.theme_picker.is_none()
                    && let Some(event) = common_input(terminal, &input)?
                {
                    apply_event(app, event);
                    continue;
                }
                if let Event::Key(key) = input
                    && key.kind == KeyEventKind::Press
                {
                    if app.theme_picker.is_some() {
                        handle_theme_picker_key(app, key.code);
                        continue;
                    }
                    if app.prompt.is_some() {
                        match key.code {
                            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                if let Some(interrupted) =
                                    authorize_and_start(app, terminal).await?
                                {
                                    return Ok(interrupted);
                                }
                            }
                            KeyCode::Char('n')
                            | KeyCode::Char('N')
                            | KeyCode::Esc
                            | KeyCode::Char('q') => {
                                app.prompt = None;
                                app.pending_view = None;
                            }
                            _ => {}
                        }
                        continue;
                    }
                    if is_exit_key(key) {
                        quit = true;
                        request_quit(app);
                        break;
                    }
                    match key.code {
                        KeyCode::Char('t') => open_theme_picker(app),
                        KeyCode::Char('p') if app.mode != AppMode::Ping => {
                            if let Some(interrupted) = request_ping(app).await? {
                                return Ok(interrupted);
                            }
                        }
                        KeyCode::Char('r')
                            if matches!(app.mode, AppMode::Ping | AppMode::GeoIp) =>
                        {
                            if let Some(interrupted) = request_trace(app).await? {
                                return Ok(interrupted);
                            }
                        }
                        KeyCode::Char('g') if app.mode != AppMode::GeoIp => {
                            switch_to_geoip(app).await?;
                        }
                        _ => {}
                    }
                }
            }
            advance_trace_animation(&mut app.trace, Instant::now());
            let config_notice = app
                .config_editor
                .as_ref()
                .filter(|editor| editor.has_changes())
                .and_then(|editor| {
                    app.active_probe.as_ref().and_then(|active| {
                        let next = active.with_config(editor.config());
                        probe_config_changed(active, &next, trace_target_ip(app))
                            .then_some(CONFIG_RESTART_NOTICE)
                    })
                });
            terminal
                .draw(|frame| {
                    if let Some(editor) = &mut app.config_editor {
                        let (name, background) = editor.preview();
                        paint_background(frame, name, background);
                        editor.draw(frame, config_notice);
                    } else {
                        draw_app(frame, app);
                    }
                })
                .context("draw terminal UI")?;
        }
        let interval = mode_frame_interval(app.mode);
        if interval != frame_interval {
            frame_interval = interval;
            ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        }
    }
    finish_tui_loop(app.session_error.take())
}

fn open_config_editor(app: &mut PingGeoIpApp) {
    match crate::config::ConfigManager::open_editor() {
        Ok(manager) => {
            let appearance = (app.base.theme, app.base.background_enabled);
            app.config_editor = Some(ConfigEditor::new(
                manager,
                appearance,
                app.base.cli.overrides,
            ));
        }
        Err(error) => notify_error(app, error),
    }
}

async fn handle_config_input(app: &mut PingGeoIpApp, input: Event) -> bool {
    use config::Action;

    let target_ip = trace_target_ip(app);
    let editor = app
        .config_editor
        .as_mut()
        .expect("configuration editor is open");
    let action = match input {
        Event::Key(key) if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat => {
            editor.handle_key(key)
        }
        Event::Mouse(mouse) => {
            editor.handle_mouse(mouse);
            Action::None
        }
        _ => Action::None,
    };
    match action {
        Action::None => return false,
        Action::Discard => {}
        Action::Save => {
            if !editor.has_changes() {
                app.config_editor = None;
                return app.config_only;
            }
            if let Some(active) = &app.active_probe {
                let next = active.with_config(editor.config());
                if probe_config_changed(active, &next, target_ip) && !editor.restart_notice_shown {
                    return false;
                }
            }
            if let Some(active) = &app.active_probe
                && active.traceroute
                && let Some(ip) = target_ip
            {
                let next = active.with_config(editor.config());
                if probe_config_changed(active, &next, Some(ip))
                    && let Err(error) = crate::traceroute::validate_trace_target(&next, ip)
                {
                    editor.failed(format!("{error:#}"));
                    return false;
                }
            }
            match editor.save() {
                Ok(Some(config)) if !app.config_only => {
                    apply_saved_config(app, config, target_ip).await
                }
                Ok(_) => {}
                Err(error) => {
                    editor.failed(format!("{error:#}"));
                    return false;
                }
            }
        }
    }
    app.config_editor = None;
    app.config_only
}

fn trace_target_ip(app: &PingGeoIpApp) -> Option<std::net::IpAddr> {
    app.trace.target_ip.parse().ok().or_else(|| {
        app.trace_origin
            .as_ref()
            .and_then(|origin| origin.target.address.parse().ok())
    })
}

fn probe_config_changed(
    current: &crate::cli::Cli,
    next: &crate::cli::Cli,
    trace_ip: Option<std::net::IpAddr>,
) -> bool {
    use crate::cli::Protocol;

    if current.traceroute {
        let size_changed = current.size != next.size
            && trace_ip.is_none_or(|ip| {
                let before = crate::traceroute::validate_trace_target(current, ip);
                let after = crate::traceroute::validate_trace_target(next, ip);
                !matches!((before, after), (Ok(before), Ok(after)) if before == after)
            });
        return current.max_hops != next.max_hops
            || current.timeout != next.timeout
            || size_changed;
    }

    if current.interval != next.interval || current.timeout != next.timeout {
        return true;
    }
    current.targets.iter().any(|target| {
        current
            .target_spec(target)
            .is_ok_and(|spec| match spec.protocol {
                Protocol::Http(_) => current.headers != next.headers,
                Protocol::Tcp(_) => current.ttl != next.ttl,
                Protocol::Icmp | Protocol::Udp(_) => {
                    current.ttl != next.ttl || current.ping_size() != next.ping_size()
                }
            })
    })
}

async fn apply_saved_config(
    app: &mut PingGeoIpApp,
    config: crate::config::Config,
    trace_ip: Option<std::net::IpAddr>,
) {
    let previous = &app.base.config;
    let geo_changed =
        previous.geo.ipv4_db != config.geo.ipv4_db || previous.geo.ipv6_db != config.geo.ipv6_db;
    let sort_changed =
        previous.ping.sort.unwrap_or_default() != config.ping.sort.unwrap_or_default();
    let theme_changed = previous.theme != config.theme;
    let background_changed = previous.background != config.background;
    if (theme_changed || background_changed) && app.theme_picker.is_some() {
        cancel_theme_picker(app);
    }
    app.base.cli = app.base.cli.with_config(&config);
    if theme_changed && !app.base.cli.overrides.theme {
        app.base.theme = config.theme.unwrap_or_default();
    }
    if background_changed {
        app.base.background_enabled = config.background.unwrap_or(true);
    }
    app.base.config = config;
    if let Some(prompt) = &mut app.prompt {
        let cli = match &mut prompt.start {
            PendingStart::Ping { cli, .. } | PendingStart::Trace { cli, .. } => cli,
        };
        *cli = cli.with_config(&app.base.config);
    }

    if app.mode == AppMode::GeoIp
        && geo_changed
        && let Err(error) = switch_to_geoip(app).await
    {
        notify_error(app, error);
    }
    let Some(active) = &app.active_probe else {
        return;
    };
    let mut next = active.with_config(&app.base.config);
    let restart = probe_config_changed(active, &next, trace_ip);
    if app.mode == AppMode::Ping {
        if sort_changed && !next.overrides.ping_sort {
            app.ping.sort_mode = next.sort;
            refresh_ping_order(&mut app.ping);
            ping::sync_scroll(&mut app.ping);
        } else if app.ping.started_at.is_some() {
            next.sort = app.ping.sort_mode;
        }
    }
    if !restart {
        if let Some(active) = &mut app.active_probe {
            active.sort = next.sort;
        }
        return;
    }
    if app.mode == AppMode::Trace {
        let mut launcher = crate::traceroute::TraceLauncher::new(next.clone());
        if let Some(ip) = trace_ip {
            if let Err(error) = crate::traceroute::validate_trace_target(&next, ip) {
                notify_error(app, error);
                return;
            }
            launcher = launcher.with_target(ip);
        }
        match launcher.spawn() {
            Ok(session) => {
                start_trace_session(app, session, app.trace_origin.clone()).await;
                app.active_probe = Some(next);
            }
            Err(error) => notify_error(app, error),
        }
    } else {
        let view = pending_view(app);
        let launcher = crate::session::PingLauncher::new(next.clone());
        match launcher.spawn() {
            Ok(session) => {
                start_ping(app, session, view).await;
                app.active_probe = Some(next);
            }
            Err(error) => notify_error(app, error),
        }
    }
}

fn finish_tui_loop(session_error: Option<anyhow::Error>) -> Result<bool> {
    session_error.map_or(Ok(false), Err)
}

fn apply_event(app: &mut PingGeoIpApp, mut event: TuiEvent) {
    if let TuiEvent::PingSetup { sort_mode, .. } = &mut event
        && let Some(active) = &app.active_probe
    {
        *sort_mode = active.sort;
    }
    let ping_setup = matches!(event, TuiEvent::PingSetup { .. });
    match app.mode {
        AppMode::Ping => update_ping(&mut app.ping, event),
        AppMode::Trace => update_trace(&mut app.trace, event),
        AppMode::GeoIp => update_geoip(&mut app.geoip, event),
    }
    if ping_setup && let Some(pending) = app.pending_view.take() {
        apply_ping_view(&mut app.ping, pending);
    }
}

fn target_position(
    refs: impl Iterator<Item = TuiTargetRef>,
    target: &TuiTargetRef,
) -> Option<(usize, TuiTargetRef)> {
    let mut same_target = None;
    for (index, candidate) in refs.enumerate() {
        if candidate.matches(target) {
            return Some((index, candidate));
        }
        if same_target.is_none() && candidate.target == target.target {
            same_target = Some((index, candidate));
            continue;
        }
    }
    same_target
}

fn apply_ping_view(state: &mut PingState, pending: PendingView) {
    if pending.show_all {
        state.show_all = state.addresses.len() > 1;
        state.scroll = Default::default();
        return;
    }
    if let Some(target) = pending.target.as_ref() {
        if let Some((index, _)) = target_position(state.target_refs.iter().cloned(), target) {
            state.selected = index;
            state.show_all = false;
            state.scroll = Default::default();
            ping::sync_scroll(state);
            return;
        }
        if pending.fallback.is_none() {
            state.notifications.error(format!(
                "Target {} is no longer available; showing the default view.",
                target.target
            ));
            return;
        }
    }
    if let Some(fallback) = pending.fallback {
        let (row, show_all) = fallback.clamp(state.addresses.len());
        state.selected = state.display_order.get(row).copied().unwrap_or(row);
        state.show_all = show_all;
        state.scroll = Default::default();
        if !state.show_all {
            ping::sync_scroll(state);
        }
    }
}

fn apply_geoip_view(state: &mut GeoIpState, pending: PendingView) {
    if pending.show_all {
        state.show_all = state.targets.len() > 1;
        state.scroll = Default::default();
        refresh_geoip_ripple(state);
        return;
    }
    if let Some(target) = pending.target.as_ref() {
        if let Some((index, _)) = target_position(
            state.targets.iter().map(|target| target.target_ref.clone()),
            target,
        ) {
            state.selected = index;
            state.show_all = false;
            state.scroll = Default::default();
            geoip::sync_scroll(state);
            refresh_geoip_ripple(state);
            return;
        }
        if pending.fallback.is_none() {
            state.notifications.error(format!(
                "Target {} is no longer available; showing the default view.",
                target.target
            ));
            return;
        }
    }
    if let Some(fallback) = pending.fallback {
        (state.selected, state.show_all) = fallback.clamp(state.targets.len());
    }
    state.scroll = Default::default();
    if !state.show_all {
        geoip::sync_scroll(state);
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
    if !app
        .session
        .as_ref()
        .is_some_and(|session| session.task.is_finished())
    {
        return Ok(());
    }
    drain_session_updates(app);
    let mut session = app.session.take().expect("session exists while polling");
    app.session_error = (&mut session.task)
        .await
        .context("run probe session")?
        .err();
    let error = app.session_error.as_ref().map(|error| format!("{error:#}"));
    apply_event(app, TuiEvent::Finished(error));
    Ok(())
}

fn drain_geoip_loader(app: &mut PingGeoIpApp) {
    let Some(result) = app.geoip_loader.try_join_next() else {
        return;
    };
    let lookup = match result {
        Ok(lookup) => lookup,
        Err(error) => {
            update_geoip(&mut app.geoip, TuiEvent::Finished(Some(error.to_string())));
            return;
        }
    };
    app.geoip = geoip_state(lookup.targets);
    for error in lookup.errors {
        app.geoip.notifications.error(error);
    }
    if let Some(pending) = app.pending_view.take() {
        apply_geoip_view(&mut app.geoip, pending);
    }
}

fn notify_error(app: &mut PingGeoIpApp, error: anyhow::Error) {
    let message = format!("{error:#}");
    match app.mode {
        AppMode::Ping => app.ping.notifications.error(message),
        AppMode::Trace => app.trace.notifications.error(message),
        AppMode::GeoIp => app.geoip.notifications.error(message),
    }
}

fn pending_view(app: &PingGeoIpApp) -> Option<PendingView> {
    match app.mode {
        AppMode::Ping if app.ping.show_all => Some(PendingView {
            show_all: true,
            target: None,
            fallback: None,
        }),
        AppMode::Ping if !app.ping.addresses.is_empty() => Some(PendingView {
            show_all: false,
            target: app.ping.target_refs.get(app.ping.selected).cloned(),
            fallback: app.ping.target_refs.is_empty().then(|| Selection {
                selected: ping::selected_position(&app.ping).unwrap_or(0),
                show_all: false,
            }),
        }),
        AppMode::GeoIp if app.geoip.show_all => Some(PendingView {
            show_all: true,
            target: None,
            fallback: None,
        }),
        AppMode::GeoIp if !app.geoip.targets.is_empty() => Some(PendingView {
            show_all: false,
            target: app
                .geoip
                .targets
                .get(app.geoip.selected)
                .map(|target| target.target_ref.clone()),
            fallback: None,
        }),
        AppMode::Trace => app.trace_origin.as_ref().map(|origin| PendingView {
            show_all: false,
            target: Some(origin.target.clone()),
            fallback: None,
        }),
        AppMode::Ping | AppMode::GeoIp => None,
    }
}

async fn request_ping(app: &mut PingGeoIpApp) -> Result<Option<bool>> {
    let reset_sort = app.mode == AppMode::Trace;
    let cli = app.base.ping_cli(reset_sort);
    let launcher = crate::session::PingLauncher::new(cli.clone());
    let view = pending_view(app);
    match launcher.authorization_needed().await {
        Ok(Some(reason)) => {
            app.prompt = Some(StartPrompt {
                reason,
                start: PendingStart::Ping {
                    cli,
                    view,
                    reset_sort,
                },
            });
        }
        Ok(None) => return start_requested_ping(app, cli, view, reset_sort).await,
        Err(error) => notify_error(app, error),
    }
    Ok(None)
}

async fn start_requested_ping(
    app: &mut PingGeoIpApp,
    cli: crate::cli::Cli,
    view: Option<PendingView>,
    reset_sort: bool,
) -> Result<Option<bool>> {
    let cli = if reset_sort {
        let mut cli = cli;
        cli.sort = app.base.ping_cli(true).sort;
        cli
    } else {
        cli
    };
    let launcher = crate::session::PingLauncher::new(cli);
    if launcher.cli().quiet {
        app.geoip_loader = Default::default();
        restore_terminal();
        return launcher.run_text().await.map(Some);
    }
    match launcher.spawn() {
        Ok(session) => {
            start_ping(app, session, view).await;
            app.active_probe = Some(launcher.cli().clone());
        }
        Err(error) => notify_error(app, error),
    }
    Ok(None)
}

async fn authorize_and_start(
    app: &mut PingGeoIpApp,
    terminal: &mut TuiTerminal,
) -> Result<Option<bool>> {
    let Some(prompt) = app.prompt.take() else {
        return Ok(None);
    };
    restore_terminal();
    let authorized = match &prompt.start {
        PendingStart::Ping {
            cli,
            view,
            reset_sort,
        } => {
            let resume = serde_json::to_string(&PingResume {
                view: view.clone(),
                reset_sort: *reset_sort,
            })
            .context("serialize Ping resume context")?;
            crate::session::PingLauncher::new(cli.clone())
                .authorize(&resume)
                .await
        }
        PendingStart::Trace {
            cli,
            target_ip,
            origin,
        } => {
            let resume = serde_json::to_string(&TraceResume {
                source_mode: app.mode,
                target: origin.target.clone(),
            })
            .context("serialize traceroute resume context")?;
            crate::traceroute::TraceLauncher::new(cli.clone())
                .with_target(*target_ip)
                .authorize(&resume)
                .await
        }
    };
    TerminalGuard::resume().context("resume terminal UI")?;
    terminal.clear().context("clear terminal UI")?;
    match authorized {
        Ok(()) => match prompt.start {
            PendingStart::Ping {
                cli,
                view,
                reset_sort,
            } => return start_requested_ping(app, cli, view, reset_sort).await,
            PendingStart::Trace {
                cli,
                target_ip,
                origin,
            } => start_trace(app, cli, target_ip, origin).await,
        },
        Err(error) => notify_error(app, error),
    }
    Ok(None)
}

async fn start_ping(app: &mut PingGeoIpApp, session: PingSession, pending: Option<PendingView>) {
    app.stop_session().await;
    app.session = Some(session);
    app.session_error = None;
    app.mode = AppMode::Ping;
    app.ping = PingState::default();
    app.trace = TraceState::default();
    app.geoip = GeoIpState::default();
    app.geoip_loader = Default::default();
    app.pending_view = pending;
    app.trace_origin = None;
    app.prompt = None;
}

async fn request_trace(app: &mut PingGeoIpApp) -> Result<Option<bool>> {
    let Some(target) = app.selected_target() else {
        return Ok(None);
    };
    let source_mode = app.mode;
    let cli = match trace_cli(&app.base, source_mode, &target) {
        Ok(cli) => cli,
        Err(error) => {
            notify_error(app, error);
            return Ok(None);
        }
    };
    let target_ip = match target.address.parse() {
        Ok(address) => address,
        Err(error) => {
            notify_error(
                app,
                anyhow::anyhow!("invalid target address {}: {error}", target.address),
            );
            return Ok(None);
        }
    };
    if let Err(error) = crate::traceroute::validate_trace_target(&cli, target_ip) {
        notify_error(app, error);
        return Ok(None);
    }
    let launcher = crate::traceroute::TraceLauncher::new(cli.clone()).with_target(target_ip);
    match launcher.authorization_needed().await {
        Ok(Some(reason)) => {
            app.prompt = Some(StartPrompt {
                reason,
                start: PendingStart::Trace {
                    cli,
                    target_ip,
                    origin: TraceOrigin { target },
                },
            });
        }
        Ok(None) => start_trace(app, cli, target_ip, TraceOrigin { target }).await,
        Err(error) => notify_error(app, error),
    }
    Ok(None)
}

fn trace_cli(
    base: &AppBase,
    source_mode: AppMode,
    target: &TuiTargetRef,
) -> Result<crate::cli::Cli> {
    let mut cli = match source_mode {
        AppMode::Ping => base.ping_cli(false),
        AppMode::GeoIp => {
            let mut cli = base.cli.clone();
            cli.geo = false;
            cli.fetch_geo = false;
            cli.traceroute = false;
            cli.tcp = false;
            cli.udp = false;
            cli.http = false;
            cli.targets = vec![target.host.clone()];
            cli
        }
        AppMode::Trace => anyhow::bail!("traceroute is already active"),
    };
    cli.output = Some(crate::cli::OutputMode::Tui);
    if source_mode == AppMode::Ping {
        let spec = cli.target_spec(&target.target)?;
        match spec.protocol {
            crate::cli::Protocol::Icmp => {
                cli.tcp = false;
                cli.udp = false;
                cli.http = false;
                cli.targets = vec![target.target.clone()];
            }
            crate::cli::Protocol::Tcp(_) => {
                cli.tcp = true;
                cli.udp = false;
                cli.http = false;
                cli.targets = vec![target.target.clone()];
            }
            crate::cli::Protocol::Udp(_) => {
                cli.tcp = false;
                cli.udp = true;
                cli.http = false;
                cli.targets = vec![target.target.clone()];
            }
            crate::cli::Protocol::Http(_) => {
                cli.tcp = false;
                cli.udp = false;
                cli.http = false;
                cli.targets = vec![target.host.clone()];
            }
        }
    }
    let mut trace = if base.initial_mode == AppMode::Trace {
        base.cli.clone()
    } else {
        crate::cli::TracerouteArgs::default().to_cli(&base.config)
    };
    trace.targets = cli.targets;
    trace.interface = cli.interface;
    trace.ipv4 = cli.ipv4;
    trace.ipv6 = cli.ipv6;
    trace.tcp = cli.tcp;
    trace.udp = cli.udp;
    trace.output = Some(crate::cli::OutputMode::Tui);
    trace.theme = Some(base.theme);
    trace.background = Some(base.background_enabled);
    let cli = trace;
    cli.trace_target()?;
    Ok(cli)
}

async fn start_trace(
    app: &mut PingGeoIpApp,
    cli: crate::cli::Cli,
    target_ip: std::net::IpAddr,
    origin: TraceOrigin,
) {
    let launcher = crate::traceroute::TraceLauncher::new(cli.clone()).with_target(target_ip);
    let session = match launcher.spawn() {
        Ok(session) => session,
        Err(error) => return notify_error(app, error),
    };
    start_trace_session(app, session, Some(origin)).await;
    app.active_probe = Some(cli);
}

async fn start_trace_session(
    app: &mut PingGeoIpApp,
    session: PingSession,
    origin: Option<TraceOrigin>,
) {
    app.stop_session().await;
    app.session = Some(session);
    app.session_error = None;
    app.mode = AppMode::Trace;
    app.ping = PingState::default();
    app.trace = TraceState {
        status: "Starting".to_string(),
        ..Default::default()
    };
    app.geoip = GeoIpState::default();
    app.geoip_loader = Default::default();
    app.pending_view = None;
    app.trace_origin = origin;
    app.prompt = None;
}

async fn switch_to_geoip(app: &mut PingGeoIpApp) -> Result<()> {
    let manager = match crate::geoip::GeoIpManager::new() {
        Ok(manager) => manager,
        Err(error) => {
            notify_error(app, error);
            return Ok(());
        }
    };
    if !manager.has_databases() {
        notify_error(
            app,
            anyhow::anyhow!(
                "GeoIP database is unavailable; run `pingx geo fetch` before switching."
            ),
        );
        return Ok(());
    }
    let pending = pending_view(app);
    app.stop_session().await;
    app.active_probe = None;
    app.ping = PingState::default();
    app.trace = TraceState::default();
    app.pending_view = pending;
    app.geoip = GeoIpState {
        status: "Resolving".to_string(),
        ..Default::default()
    };
    app.trace_origin = None;
    app.mode = AppMode::GeoIp;
    app.geoip_loader = Default::default();
    let hosts = geo_targets(&app.base.cli);
    app.geoip_loader
        .spawn(resolve_geoip_targets(manager, hosts));
    Ok(())
}

pub(crate) fn geoip_hosts(cli: &crate::cli::Cli) -> Vec<String> {
    geo_targets(cli)
        .into_iter()
        .map(|target| target.host)
        .collect()
}

pub(crate) struct GeoHost {
    pub target: String,
    pub host: String,
}

pub(crate) fn geo_targets(cli: &crate::cli::Cli) -> Vec<GeoHost> {
    cli.targets
        .iter()
        .filter_map(|target| {
            let spec = cli.target_spec(target).ok()?;
            let host = match spec.protocol {
                crate::cli::Protocol::Http(url) => crate::probe::url_host(&url)?,
                _ => spec.host,
            };
            Some(GeoHost {
                target: target.clone(),
                host,
            })
        })
        .collect()
}

pub(crate) struct GeoLookup {
    pub targets: Vec<TuiGeoIpTarget>,
    pub errors: Vec<String>,
}

pub(crate) async fn resolve_geoip_targets(
    manager: crate::geoip::GeoIpManager,
    hosts: Vec<GeoHost>,
) -> GeoLookup {
    let mut targets = Vec::new();
    let mut errors = Vec::new();
    for target in hosts {
        match crate::utils::resolve_host(&target.host, crate::utils::IpVersion::Any).await {
            Ok(addresses) => targets.extend(addresses.into_iter().filter_map(|address| {
                if crate::geoip::is_internal_ip(address) {
                    return Some(TuiGeoIpTarget {
                        label: crate::utils::target_label(&target.host, address),
                        target_ref: TuiTargetRef {
                            target: target.target.clone(),
                            host: target.host.clone(),
                            address: address.to_string(),
                        },
                        location: Some("internal node".into()),
                        country_code: None,
                        coordinates: None,
                    });
                }
                let record = manager.lookup(address)?;
                Some(TuiGeoIpTarget::from_record(
                    crate::utils::target_label(&target.host, address),
                    TuiTargetRef {
                        target: target.target.clone(),
                        host: target.host.clone(),
                        address: address.to_string(),
                    },
                    record,
                    manager.country_code(address),
                    manager
                        .lookup_coordinates(address)
                        .map(TuiGeoCoordinates::from_lookup),
                ))
            })),
            Err(error) => errors.push(format!("pingx: Failed to resolve {}: {error}", target.host)),
        }
    }
    GeoLookup { targets, errors }
}

fn navigate_ping(state: &mut PingState, delta: i8, wrap: bool) {
    let count = state.display_order.len();
    if count == 0 {
        return;
    }
    if state.show_all {
        let position = if delta < 0 { count - 1 } else { 0 };
        state.selected = state.display_order[position];
        state.show_all = false;
    } else {
        let current = ping::selected_position(state).unwrap_or(0);
        let position = if wrap {
            cycle_index(current, count, delta)
        } else {
            current.saturating_add_signed(delta as isize).min(count - 1)
        };
        state.selected = state.display_order[position];
    }
    ping::sync_scroll(state);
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
            target_refs,
        } => {
            state.protocol = protocol;
            state.samples = vec![BTreeMap::new(); addresses.len()];
            state.bar_slide = None;
            state.stats = vec![TuiPingStats::default(); addresses.len()];
            state.settled = vec![0; addresses.len()];
            state.latest = vec![0; addresses.len()];
            state.addresses = addresses;
            state.target_refs = target_refs;
            state.locations = locations;
            state.selected = 0;
            state.show_all = state.addresses.len() > 1;
            state.scroll = Default::default();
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
            if let Some(latest) = state.latest.get_mut(index) {
                *latest = (*latest).max(sequence);
            }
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
            if !state.show_all
                && index == state.selected
                && state
                    .samples
                    .get(index)
                    .and_then(|samples| samples.last_key_value())
                    .is_some_and(|(&previous, _)| sequence == previous.saturating_add(1))
            {
                state.bar_slide = Some((index, Instant::now()));
            }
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
                ping::sync_scroll(state);
            }
        }
        TuiEvent::Scroll {
            column,
            row,
            width,
            height,
            delta,
        } if width >= MIN_TERMINAL_WIDTH
            && height >= MIN_TERMINAL_HEIGHT
            && ping::contains_targets(state, Rect::new(0, 0, width, height), column, row) =>
        {
            navigate_ping(state, delta, false);
        }
        TuiEvent::Navigate(delta) => navigate_ping(state, delta, true),
        TuiEvent::ToggleAll => {
            if state.addresses.len() > 1 {
                state.show_all = !state.show_all;
                if state.show_all {
                    state.scroll = Default::default();
                } else {
                    ping::sync_scroll(state);
                }
            }
        }
        TuiEvent::ToggleSort => {
            if state.addresses.len() > 1 {
                state.sort_mode = state.sort_mode.next();
                refresh_ping_order(state);
                state.scroll = Default::default();
                ping::sync_scroll(state);
            }
        }
        TuiEvent::Tick => {
            if state.sort_mode != crate::cli::SortMode::Default {
                state.display_order = ping::sort_order(state, state.sort_mode);
                ping::sync_scroll(state);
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
        let first = state.latest[index]
            .saturating_sub(ping::MAX_STORED_SAMPLES - 1)
            .max(1);
        if sequence >= first {
            samples.insert(sequence, rtt.filter(|rtt| rtt.is_finite() && *rtt >= 0.0));
        }
        *samples = samples.split_off(&first);
    }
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

fn navigate_trace(state: &mut TraceState, delta: i8, wrap: bool) {
    let node_count = trace::row_count(state);
    if node_count == 0 {
        return;
    }
    state.selected = if wrap {
        cycle_index(state.selected, node_count, delta)
    } else {
        state
            .selected
            .saturating_add_signed(delta as isize)
            .min(node_count - 1)
    };
    trace::sync_scroll(state);
    refresh_trace_ripple(state);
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
            state.scroll = Default::default();
            state.ripple_selected = None;
            state.ripple_started_at = None;
            state.flow_phase = TraceFlowPhase::Probing;
            state.edge_animations.clear();
            state.route_nodes.clear();
            state.probe_finished = false;
            state.sent_hops = 0;
            state.settled_hops = None;
            state.hops.clear();
            state.endpoint = None;
            state.live = false;
            state.live_hops.clear();
            state.endpoint_stats = None;
            state.geo = None;
            state.map_view_cache.get_mut().take();
        }
        TuiEvent::TraceLiveUpdate {
            hops,
            sent_hops,
            settled_hops,
            terminal_hop,
            endpoint,
            status,
        } => {
            let selected = trace::selected_identity(state).map(|(ttl, ip)| (ttl, ip.to_owned()));
            let selected_ttl = trace::selected_row_ttl(state);
            let previous = trace::animated_route(state);
            if !state.live {
                state.live = true;
                state.geo = match crate::geoip::GeoIpManager::new() {
                    Ok(geo) => Some(geo),
                    Err(_) => {
                        state
                            .notifications
                            .error(crate::geoip::missing_database_message());
                        None
                    }
                };
            }
            for mut update in hops {
                let ttl = update.hop.ttl;
                let previous = state.live_hops.get(&ttl);
                for node in &mut update.hop.nodes {
                    let known =
                        previous.and_then(|hop| hop.hop.nodes.iter().find(|old| old.ip == node.ip));
                    annotate_trace_node(node, known, state.geo.as_ref());
                }
                if let Some(node) = state.route_nodes.get(&ttl) {
                    if !update.hop.nodes.iter().any(|current| current.ip == node.ip) {
                        update.hop.nodes.push(node.clone());
                    }
                } else if let Some(node) = update
                    .hop
                    .nodes
                    .iter()
                    .find(|node| node.latitude.is_some() && node.longitude.is_some())
                {
                    state.route_nodes.insert(ttl, node.clone());
                }
                state.live_hops.insert(ttl, update);
            }
            state.sent_hops = terminal_hop.map_or(sent_hops, |ttl| ttl.min(sent_hops));
            state.settled_hops = Some(settled_hops.min(state.sent_hops));
            state.hops = state
                .live_hops
                .range(..=state.sent_hops)
                .map(|(_, hop)| hop.hop.clone())
                .collect();
            state.endpoint_stats = endpoint
                .as_ref()
                .map(|endpoint| (endpoint.stats, endpoint.settled));
            state.endpoint = endpoint.map(|mut endpoint| {
                let known = state
                    .endpoint
                    .as_ref()
                    .filter(|old| old.ip == endpoint.node.ip);
                annotate_trace_node(&mut endpoint.node, known, state.geo.as_ref());
                endpoint.node
            });
            state.status = status;
            state.selected = selected
                .as_ref()
                .and_then(|(ttl, ip)| {
                    trace::row_for_identity(&state.hops, state.endpoint.as_ref(), *ttl, ip)
                })
                .or_else(|| selected_ttl.and_then(|ttl| trace::row_for_ttl(state, ttl)))
                .or_else(|| {
                    selected
                        .as_ref()
                        .filter(|(ttl, ip)| ttl.is_none() && *ip == state.target_ip)?;
                    trace::row_for_identity(&state.hops, None, terminal_hop, &state.target_ip)
                })
                .unwrap_or_else(|| {
                    state
                        .selected
                        .min(trace::row_count(state).saturating_sub(1))
                });
            trace::sync_scroll(state);
            refresh_trace_ripple(state);
            update_trace_animation(state, &previous);
        }
        TuiEvent::TraceUpdate {
            mut hops,
            sent_hops,
            settled_hops,
            endpoint,
        } => {
            let selected_identity =
                trace::selected_identity(state).map(|(ttl, ip)| (ttl, ip.to_string()));
            let previous = trace::animated_route(state);
            hops.sort_by_key(|hop| hop.ttl);
            state.hops = hops;
            state.sent_hops = sent_hops;
            state.settled_hops = settled_hops;
            state.endpoint = endpoint;
            let node_count = trace::row_count(state);
            let fallback = state.selected.min(node_count.saturating_sub(1));
            state.selected = selected_identity
                .as_ref()
                .and_then(|(ttl, ip)| {
                    trace::row_for_identity(&state.hops, state.endpoint.as_ref(), *ttl, ip)
                })
                .unwrap_or(fallback);
            trace::sync_scroll(state);
            refresh_trace_ripple(state);
            update_trace_animation(state, &previous);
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
                trace::sync_scroll(state);
                refresh_trace_ripple(state);
            }
        }
        TuiEvent::Scroll {
            column,
            row,
            width,
            height,
            delta,
        } if width >= MIN_TERMINAL_WIDTH
            && height >= MIN_TERMINAL_HEIGHT
            && trace::contains_hops(state, Rect::new(0, 0, width, height), column, row) =>
        {
            navigate_trace(state, delta, false);
        }
        TuiEvent::Navigate(delta) => navigate_trace(state, delta, true),
        TuiEvent::Tick => state.pulse = !state.pulse,
        TuiEvent::Finished(error) => {
            if let Some(error) = error {
                state.notifications.error(error);
                state.status = "Error".to_string();
            } else {
                state.status = "Finished".to_string();
            }
            let previous = trace::animated_route(state);
            state.probe_finished = true;
            state.map_view_cache.get_mut().take();
            update_trace_animation(state, &previous);
        }
        TuiEvent::Error(error) => state.notifications.error(error),
        _ => {}
    }
}

fn annotate_trace_node(
    node: &mut TuiTraceNode,
    known: Option<&TuiTraceNode>,
    geo: Option<&crate::geoip::GeoIpManager>,
) {
    if let Some(known) = known {
        node.location.clone_from(&known.location);
        node.latitude = known.latitude;
        node.longitude = known.longitude;
        node.country.clone_from(&known.country);
    } else if let Ok(ip) = node.ip.parse()
        && !crate::geoip::is_internal_ip(ip)
    {
        node.location = crate::geoip::ip_location_label(geo, ip);
        if let Some(geo) = geo {
            if let Some((latitude, longitude)) = geo.lookup_coordinates(ip) {
                node.latitude = Some(latitude);
                node.longitude = Some(longitude);
            }
            node.country = geo.country_code(ip);
        }
    }
}

fn navigate_geoip(state: &mut GeoIpState, delta: i8, wrap: bool) {
    let count = state.targets.len();
    if count == 0 {
        return;
    }
    if state.show_all {
        state.selected = if delta < 0 { count - 1 } else { 0 };
        state.show_all = false;
    } else {
        state.selected = if wrap {
            cycle_index(state.selected, count, delta)
        } else {
            state
                .selected
                .saturating_add_signed(delta as isize)
                .min(count - 1)
        };
    }
    geoip::sync_scroll(state);
    refresh_geoip_ripple(state);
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
                geoip::sync_scroll(state);
                refresh_geoip_ripple(state);
            }
        }
        TuiEvent::Scroll {
            column,
            row,
            width,
            height,
            delta,
        } if width >= MIN_TERMINAL_WIDTH
            && height >= MIN_TERMINAL_HEIGHT
            && geoip::contains_targets(state, Rect::new(0, 0, width, height), column, row) =>
        {
            navigate_geoip(state, delta, false);
        }
        TuiEvent::Navigate(delta) => navigate_geoip(state, delta, true),
        TuiEvent::ToggleAll => {
            if state.targets.len() > 1 {
                state.show_all = !state.show_all;
                if state.show_all {
                    state.scroll = Default::default();
                } else {
                    geoip::sync_scroll(state);
                }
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

fn update_trace_animation(state: &mut TraceState, previous: &[(f64, f64)]) {
    if state.live {
        sync_live_edge_animations(state, Instant::now());
        return;
    }
    let route = trace::animated_route(state);
    if route == previous
        && !(state.probe_finished && matches!(state.flow_phase, TraceFlowPhase::Waiting))
    {
        return;
    }
    let shared = previous
        .iter()
        .zip(&route)
        .take_while(|(before, after)| before == after)
        .count();
    let last_shared = shared.saturating_sub(1);
    let from = match state.flow_phase {
        TraceFlowPhase::Probing => 0,
        TraceFlowPhase::Drawing { to, .. } if to < shared => return,
        TraceFlowPhase::Drawing { from, .. } => from.min(last_shared),
        TraceFlowPhase::LiveDrawing => return,
        TraceFlowPhase::Waiting | TraceFlowPhase::Flowing { .. } => last_shared,
    };
    state.flow_phase = next_trace_phase(
        &route,
        from,
        Instant::now(),
        state.live || state.probe_finished,
    );
}

fn sync_live_edge_animations(state: &mut TraceState, now: Instant) {
    let edges = trace::animated_edges(state);
    let initial_drawing = !matches!(state.flow_phase, TraceFlowPhase::Flowing { .. });
    let previous_last_step = state.edge_animations.keys().map(|key| key.to_step).max();
    let mut tail_end = state
        .edge_animations
        .values()
        .map(|animation| animation.started_at + animation.duration)
        .max()
        .unwrap_or(now);
    let mut animations = BTreeMap::new();
    let mut added_edge = false;
    for TraceRouteEdge { key, from, to } in edges {
        let animation = state
            .edge_animations
            .remove(&key)
            .filter(|animation| same_point(animation.from, from) && same_point(animation.to, to))
            .unwrap_or_else(|| {
                added_edge = true;
                let started_at = if initial_drawing
                    && previous_last_step.is_none_or(|step| key.from_step >= step)
                {
                    now.max(tail_end)
                } else {
                    now
                };
                let duration = trace::drawing_duration(&[from, to]);
                tail_end = tail_end.max(started_at + duration);
                TraceEdgeAnimation {
                    from,
                    to,
                    started_at,
                    duration,
                }
            });
        animations.insert(key, animation);
    }
    state.edge_animations = animations;
    if initial_drawing && state.edge_animations.is_empty() {
        state.flow_phase = TraceFlowPhase::Probing;
    } else if added_edge && !matches!(state.flow_phase, TraceFlowPhase::Flowing { .. }) {
        state.flow_phase = TraceFlowPhase::LiveDrawing;
    }
}

fn same_point(left: (f64, f64), right: (f64, f64)) -> bool {
    left.0.to_bits() == right.0.to_bits() && left.1.to_bits() == right.1.to_bits()
}

fn next_trace_phase(
    route: &[(f64, f64)],
    from: usize,
    started_at: Instant,
    finished: bool,
) -> TraceFlowPhase {
    if !route.windows(2).any(|pair| pair[0] != pair[1]) {
        return TraceFlowPhase::Probing;
    }
    if route[from..].windows(2).any(|pair| pair[0] != pair[1]) {
        let duration = trace::drawing_duration(&route[from..]);
        return TraceFlowPhase::Drawing {
            from,
            to: route.len() - 1,
            started_at,
            duration,
        };
    }
    if finished {
        TraceFlowPhase::Flowing { started_at }
    } else {
        TraceFlowPhase::Waiting
    }
}

fn advance_trace_animation(state: &mut TraceState, now: Instant) {
    if state.live {
        if state.flow_phase == TraceFlowPhase::LiveDrawing
            && state.settled_hops.is_some_and(|ttl| ttl >= state.sent_hops)
            && (state.probe_finished
                || state.sent_hops >= state.max_hops
                || state
                    .hops
                    .iter()
                    .any(|hop| hop.nodes.iter().any(|node| node.destination)))
            && state
                .edge_animations
                .values()
                .all(|edge| now >= edge.started_at + edge.duration)
        {
            state.flow_phase = TraceFlowPhase::Flowing { started_at: now };
        }
        return;
    }
    if let TraceFlowPhase::Drawing {
        to,
        started_at,
        duration,
        ..
    } = state.flow_phase
        && now >= started_at + duration
    {
        state.flow_phase = next_trace_phase(
            &trace::animated_route(state),
            to,
            started_at + duration,
            state.live || state.probe_finished,
        );
    }
}
