use super::{
    notification::wrap_words, panel, shortcut_lines, targets, theme, theme_names, truncate,
};
use crate::cli::{CliOverrides, ThemeName};
use crate::config::{Config, ConfigManager, encode_headers, sensitive_header};
use anyhow::Result;
use clap::ValueEnum;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const GROUPS: [&str; 4] = ["General", "Ping", "Traceroute", "GeoIP"];
const META_LABEL_WIDTH: usize = 7;
const MIN_WIDTH: u16 = 36;
const MIN_HEIGHT: u16 = 18;

enum Kind {
    Theme,
    Choice(&'static [(&'static str, &'static str)]),
    Text,
    Token,
    Headers,
}

struct Field {
    key: &'static str,
    group: usize,
    description: &'static str,
    kind: Kind,
}

impl Field {
    fn label(&self) -> &str {
        self.key.rsplit('.').next().unwrap()
    }
}

const FIELDS: [Field; 20] = [
    Field {
        key: "theme",
        group: 0,
        description: "Color palette for the terminal interface.",
        kind: Kind::Theme,
    },
    Field {
        key: "output",
        group: 0,
        description: "Default output mode for the next invocation.",
        kind: Kind::Choice(&[
            ("tui", "Interactive terminal interface."),
            ("text", "Print results in the terminal."),
            ("json", "Write results to a JSON file."),
        ]),
    },
    Field {
        key: "background",
        group: 0,
        description: "Background colors for the terminal interface.",
        kind: Kind::Choice(&[
            ("true", "Paint the selected theme background."),
            ("false", "Use the terminal's own background."),
        ]),
    },
    Field {
        key: "ping.count",
        group: 1,
        description: "Probes per resolved address in text and JSON output. Unset runs continuously.",
        kind: Kind::Text,
    },
    Field {
        key: "ping.interval",
        group: 1,
        description: "Seconds between probes. For example, 0.5 sends two probes per second.",
        kind: Kind::Text,
    },
    Field {
        key: "ping.deadline",
        group: 1,
        description: "Stop text and JSON Ping after this many seconds. Unset disables the deadline.",
        kind: Kind::Text,
    },
    Field {
        key: "ping.ttl",
        group: 1,
        description: "IP Time to Live for Ping probes.",
        kind: Kind::Text,
    },
    Field {
        key: "ping.timestamp",
        group: 1,
        description: "Timestamps for text and JSON results.",
        kind: Kind::Choice(&[
            ("true", "Include the time each result is prepared."),
            ("false", "Omit the timestamp."),
        ]),
    },
    Field {
        key: "ping.timestamp_format",
        group: 1,
        description: "Format used when timestamps are enabled.",
        kind: Kind::Choice(&[
            ("unix", "Unix seconds with microsecond precision."),
            ("iso", "UTC RFC 3339 with microsecond precision."),
        ]),
    },
    Field {
        key: "ping.sort",
        group: 1,
        description: "Sort priority for Ping targets and final results.",
        kind: Kind::Choice(&[
            ("default", "Keep the default order."),
            ("loss", "Prioritize packet loss."),
            ("avg", "Prioritize average RTT."),
            ("mdev", "Prioritize RTT standard deviation."),
        ]),
    },
    Field {
        key: "ping.chart_style",
        group: 1,
        description: "How the single-target Ping chart displays RTT samples.",
        kind: Kind::Choice(&[
            ("line", "Draw a continuous latency line."),
            ("braille", "Draw bars using Braille characters."),
            ("bar", "Draw bars using block characters."),
        ]),
    },
    Field {
        key: "ping.header",
        group: 1,
        description: "HTTP request headers. Enter each as Name: value.",
        kind: Kind::Headers,
    },
    Field {
        key: "ping.size",
        group: 1,
        description: "ICMP and UDP Ping payload size in bytes.",
        kind: Kind::Text,
    },
    Field {
        key: "ping.timeout",
        group: 1,
        description: "Seconds to wait for each Ping response.",
        kind: Kind::Text,
    },
    Field {
        key: "traceroute.max_hops",
        group: 2,
        description: "Maximum number of traceroute hops, from 1 through 255.",
        kind: Kind::Text,
    },
    Field {
        key: "traceroute.size",
        group: 2,
        description: "Total IP packet size in bytes. The default depends on protocol and address family.",
        kind: Kind::Text,
    },
    Field {
        key: "traceroute.timeout",
        group: 2,
        description: "Seconds to wait for each traceroute response.",
        kind: Kind::Text,
    },
    Field {
        key: "geo.token",
        group: 3,
        description: "IP2Location download token. Input and saved values are masked.",
        kind: Kind::Token,
    },
    Field {
        key: "geo.ipv4_db",
        group: 3,
        description: "IPv4 GeoIP database filename.",
        kind: Kind::Text,
    },
    Field {
        key: "geo.ipv6_db",
        group: 3,
        description: "IPv6 GeoIP database filename.",
        kind: Kind::Text,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    None,
    Save,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Field(usize),
    Choice(usize),
    Input,
    Header(usize),
}

struct Row {
    line: Line<'static>,
    hit: Option<Hit>,
}

impl Row {
    fn blank() -> Self {
        Self {
            line: Line::default(),
            hit: None,
        }
    }
}

struct Input {
    text: Vec<char>,
    cursor: usize,
    header: Option<usize>,
    masked: bool,
}

impl Input {
    fn new(value: &str, header: Option<usize>, masked: bool) -> Self {
        let text: Vec<_> = value.chars().collect();
        Self {
            cursor: text.len(),
            text,
            header,
            masked,
        }
    }

    fn visible(&self, width: u16) -> String {
        let shown = |character: char| if self.masked { '•' } else { character };
        let available = usize::from(width.saturating_sub(3));
        let mut start = self.cursor;
        let mut cells = 0;
        for character in self.text[..self.cursor].iter().rev() {
            cells += shown(*character).width().unwrap_or(0);
            if cells > available {
                break;
            }
            start -= 1;
        }
        let mut text = String::from("> ");
        text.extend(self.text[start..self.cursor].iter().copied().map(shown));
        text.push('│');
        text.extend(self.text[self.cursor..].iter().copied().map(shown));
        text
    }
}

pub(super) struct ConfigEditor {
    original: ConfigManager,
    draft: ConfigManager,
    selected: usize,
    header: usize,
    input: Option<Input>,
    left_scroll: usize,
    right_scroll: usize,
    reveal_field: bool,
    reveal_detail: Option<Hit>,
    panes: [Rect; 2],
    hits: Vec<(Rect, Hit)>,
    error: Option<String>,
    appearance: (ThemeName, bool),
    overrides: CliOverrides,
    themes: Vec<ThemeName>,
    pub(super) restart_notice_shown: bool,
}

impl ConfigEditor {
    pub(super) fn new(
        manager: ConfigManager,
        appearance: (ThemeName, bool),
        overrides: CliOverrides,
    ) -> Self {
        let mut editor = Self {
            draft: manager.clone(),
            original: manager,
            selected: 0,
            header: 0,
            input: None,
            left_scroll: 0,
            right_scroll: 0,
            reveal_field: true,
            reveal_detail: None,
            panes: [Rect::ZERO; 2],
            hits: Vec::new(),
            error: None,
            appearance,
            overrides,
            themes: theme_names(),
            restart_notice_shown: false,
        };
        editor.select(0);
        editor
    }

    pub(super) fn config(&self) -> &Config {
        &self.draft.config
    }

    pub(super) fn has_changes(&self) -> bool {
        FIELDS.iter().any(|field| self.modified(field))
    }

    pub(super) fn preview(&self) -> (ThemeName, bool) {
        let name = if self.modified(&FIELDS[0]) {
            self.config().theme.unwrap_or_default()
        } else {
            self.appearance.0
        };
        let background = if self.modified(&FIELDS[2]) {
            self.config().background.unwrap_or(true)
        } else {
            self.appearance.1
        };
        (name, background)
    }

    pub(super) fn save(&mut self) -> Result<Option<Config>> {
        let changes: Vec<_> = FIELDS
            .iter()
            .filter(|field| self.modified(field))
            .map(|field| (field.key, self.config().value(field.key)))
            .collect();
        if changes.is_empty() {
            return Ok(None);
        }
        let values: Vec<_> = changes
            .iter()
            .map(|(key, value)| (*key, value.as_deref()))
            .collect();
        self.original.update_values(&values)?;
        Ok(Some(self.original.config.clone()))
    }

    pub(super) fn failed(&mut self, message: String) {
        self.error = Some(message);
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Esc => return Action::Discard,
            KeyCode::F(10) => {
                return if self.commit_input() {
                    Action::Save
                } else {
                    Action::None
                };
            }
            _ => {}
        }
        if let Some(input) = &mut self.input {
            match key.code {
                KeyCode::Enter => {
                    self.commit_input();
                }
                KeyCode::Left => input.cursor = input.cursor.saturating_sub(1),
                KeyCode::Right => input.cursor = (input.cursor + 1).min(input.text.len()),
                KeyCode::Home => input.cursor = 0,
                KeyCode::End => input.cursor = input.text.len(),
                KeyCode::Backspace if input.cursor > 0 => {
                    input.cursor -= 1;
                    input.text.remove(input.cursor);
                }
                KeyCode::Delete if input.cursor < input.text.len() => {
                    input.text.remove(input.cursor);
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.text.clear();
                    input.cursor = 0;
                }
                KeyCode::Char(character)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && !character.is_control() =>
                {
                    input.text.insert(input.cursor, character);
                    input.cursor += 1;
                }
                _ => {}
            }
            if let Some(input) = &mut self.input {
                input.masked |= input.header.is_some()
                    && sensitive_header(&input.text.iter().collect::<String>());
            }
            return Action::None;
        }

        let field = &FIELDS[self.selected];
        match key.code {
            KeyCode::Up => self.select(self.selected.saturating_sub(1)),
            KeyCode::Down => self.select((self.selected + 1).min(FIELDS.len() - 1)),
            KeyCode::Home => self.select(0),
            KeyCode::End => self.select(FIELDS.len() - 1),
            KeyCode::Left | KeyCode::Right => {
                let group = if key.code == KeyCode::Left {
                    field.group.saturating_sub(1)
                } else {
                    (field.group + 1).min(GROUPS.len() - 1)
                };
                self.select(
                    FIELDS
                        .iter()
                        .position(|field| field.group == group)
                        .unwrap(),
                );
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let backwards =
                    key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
                if matches!(field.kind, Kind::Headers) {
                    self.header = cycle(self.header, self.headers().len() + 1, backwards);
                    self.reveal_detail = Some(Hit::Header(self.header));
                } else if let Some(index) = self.selected_choice() {
                    let count = match field.kind {
                        Kind::Theme => self.themes.len(),
                        Kind::Choice(options) => options.len(),
                        _ => unreachable!(),
                    };
                    self.choose(cycle(index, count, backwards));
                }
            }
            KeyCode::Enter => self.begin_input(),
            KeyCode::Delete => {
                self.restart_notice_shown = false;
                self.draft
                    .delete_value(field.key)
                    .expect("known configuration field");
                self.select(self.selected);
            }
            KeyCode::Backspace if matches!(field.kind, Kind::Headers) => {
                let mut headers = self.headers().to_vec();
                if self.header < headers.len() {
                    headers.remove(self.header);
                    self.set_value(&encode_headers(&headers));
                    self.reveal_detail = Some(Hit::Header(self.header));
                }
            }
            _ => {}
        }
        Action::None
    }

    pub(super) fn handle_mouse(&mut self, mouse: MouseEvent) {
        let position = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let delta = if mouse.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                };
                if self.panes[0].contains(position) {
                    self.left_scroll = self.left_scroll.saturating_add_signed(delta);
                    self.reveal_field = false;
                } else if self.panes[1].contains(position) {
                    self.right_scroll = self.right_scroll.saturating_add_signed(delta);
                    self.reveal_detail = None;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let hit = self
                    .hits
                    .iter()
                    .find_map(|(area, hit)| area.contains(position).then_some(*hit));
                if let Some(hit) = hit {
                    if hit == Hit::Input && self.input.is_some() || !self.commit_input() {
                        return;
                    }
                    match hit {
                        Hit::Field(index) => self.select(index),
                        Hit::Choice(index) => self.choose(index),
                        Hit::Input => self.begin_input(),
                        Hit::Header(index) => {
                            self.header = index;
                            self.begin_input();
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn draw(&mut self, frame: &mut Frame, notice: Option<&str>) {
        let area = frame.area();
        self.hits.clear();
        self.panes = [Rect::ZERO; 2];
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            frame.render_widget(
                Paragraph::new(format!(
                    "Resize to {MIN_WIDTH}x{MIN_HEIGHT}
F10 Save   Esc Discard"
                ))
                .block(panel("PingX / Config")),
                area,
            );
            return;
        }
        let status = self.error.as_deref().or(notice);
        let status_lines = status
            .map(|text| wrap_words(text, area.width - 4))
            .unwrap_or_default();
        let status_height = status_lines.len().min(3) as u16;
        let mut shortcuts = if self.input.is_some() {
            vec![("Enter", "apply"), ("Ctrl+U", "clear")]
        } else if matches!(FIELDS[self.selected].kind, Kind::Headers) {
            vec![("Tab", "row"), ("Enter", "edit"), ("Backspace", "remove")]
        } else {
            vec![
                ("↑↓", "key"),
                ("←→", "group"),
                ("Tab", "value"),
                ("Enter", "edit"),
            ]
        };
        shortcuts.extend([("F10", "save"), ("Esc", "discard"), ("Del", "reset")]);
        let mut lines = shortcut_lines(&shortcuts, area.width.saturating_sub(4));
        let shortcut_height = u16::try_from(lines.len().max(1)).unwrap_or(u16::MAX);
        let footer_height = shortcut_height
            .saturating_add(2)
            .saturating_add(status_height);
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(2),
            Constraint::Length(footer_height),
        ])
        .areas(area);
        let modified = FIELDS.iter().filter(|field| self.modified(field)).count();
        let title = format!("PingX / Config · {modified} modified");
        frame.render_widget(
            Paragraph::new(self.original.path().display().to_string()).block(panel(title)),
            header,
        );

        let [left, right] = if body.width >= 88 {
            Layout::horizontal([Constraint::Percentage(36), Constraint::Percentage(64)]).areas(body)
        } else {
            Layout::vertical([Constraint::Percentage(42), Constraint::Percentage(58)]).areas(body)
        };
        self.panes = [left, right];
        let left_block = panel("Settings");
        let right_block = panel(FIELDS[self.selected].key);
        let left_inner = left_block.inner(left);
        let right_inner = right_block.inner(right);
        frame.render_widget(left_block, left);
        frame.render_widget(right_block, right);
        let left_rows = self.field_rows(left_inner.width);
        let right_rows = self.detail_rows(right_inner.width);
        self.left_scroll = visible_offset(
            self.left_scroll,
            left_rows.len(),
            left_inner.height,
            self.reveal_field.then_some(Hit::Field(self.selected)),
            &left_rows,
        );
        self.right_scroll = visible_offset(
            self.right_scroll,
            right_rows.len(),
            right_inner.height,
            self.reveal_detail.take(),
            &right_rows,
        );
        self.reveal_field = false;
        render_rows(
            frame,
            left_inner,
            left_rows,
            self.left_scroll,
            &mut self.hits,
        );
        render_rows(
            frame,
            right_inner,
            right_rows,
            self.right_scroll,
            &mut self.hits,
        );

        let color = if self.error.is_some() {
            theme().destination
        } else {
            theme().warning
        };
        lines.extend(
            status_lines
                .into_iter()
                .take(status_height as usize)
                .map(|text| Line::styled(text, Style::default().fg(color))),
        );
        frame.render_widget(Paragraph::new(lines).block(panel("")), footer);
        self.restart_notice_shown = notice.is_some() && self.error.is_none();
    }

    fn field_rows(&self, width: u16) -> Vec<Row> {
        let mut rows = Vec::new();
        for (group, label) in GROUPS.iter().enumerate() {
            if group > 0 {
                rows.push(Row::blank());
            }
            rows.push(Row {
                line: Line::styled(
                    *label,
                    Style::default()
                        .fg(theme().primary)
                        .add_modifier(Modifier::BOLD),
                ),
                hit: None,
            });
            for (index, field) in FIELDS
                .iter()
                .enumerate()
                .filter(|(_, field)| field.group == group)
            {
                let selected = index == self.selected;
                let modified = self.modified(field);
                let selected_background = theme().text;
                let selected_foreground = theme().background.unwrap_or(Color::Reset);
                let modified_selected_style = modified_selection_style(
                    selected_background,
                    theme().warning,
                    theme().destination,
                );
                let marker_style = if selected {
                    Style::default()
                        .fg(selected_foreground)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme().secondary)
                };
                let key_style = if selected {
                    Style::default()
                        .fg(selected_foreground)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme().text)
                };
                let value_style = if modified && selected {
                    modified_selected_style
                } else if modified {
                    Style::default()
                        .fg(theme().warning)
                        .add_modifier(Modifier::BOLD)
                } else if selected {
                    Style::default()
                        .fg(selected_foreground)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme().secondary)
                };
                let value_width = width.saturating_sub(21);
                let value = display_value(self.config(), field);
                let value = truncate(&value, value_width);
                let mut line = Line::from(vec![
                    Span::styled(if selected { ">" } else { " " }, marker_style),
                    Span::raw(" "),
                    Span::styled(format!("{:<16}", field.label()), key_style),
                    Span::raw(" "),
                    Span::styled(
                        if modified { "*" } else { " " },
                        if modified && selected {
                            modified_selected_style
                        } else if modified {
                            Style::default()
                                .fg(theme().warning)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme().secondary)
                        },
                    ),
                    Span::raw(" "),
                    Span::styled(value, value_style),
                ]);
                if selected {
                    line = line.style(
                        Style::default()
                            .bg(selected_background)
                            .add_modifier(Modifier::BOLD),
                    );
                }
                rows.push(Row {
                    line,
                    hit: Some(Hit::Field(index)),
                });
            }
        }
        rows
    }

    fn detail_rows(&self, width: u16) -> Vec<Row> {
        let field = &FIELDS[self.selected];
        let mut rows = Vec::new();
        rows.push(Row::blank());
        add_styled_text(
            &mut rows,
            vec![(
                field.description.to_owned(),
                Style::default().fg(theme().text),
            )],
            width,
            None,
        );
        rows.push(Row::blank());
        let saved = display_value(&self.original.config, field);
        let origin = if self.original.config.value(field.key).is_some() {
            "file"
        } else {
            "default"
        };
        add_metadata(
            &mut rows,
            "Default",
            Config::default_value(field.key),
            None,
            Style::default()
                .fg(theme().text)
                .add_modifier(Modifier::BOLD),
            width,
        );
        add_metadata(
            &mut rows,
            "Saved",
            &saved,
            Some(&format!(" ({origin})")),
            Style::default()
                .fg(theme().primary)
                .add_modifier(Modifier::BOLD),
            width,
        );
        if overridden(field.key, self.overrides) {
            add_styled_text(
                &mut rows,
                vec![
                    (
                        "·".to_owned(),
                        Style::default()
                            .fg(theme().warning)
                            .add_modifier(Modifier::BOLD),
                    ),
                    (
                        "CLI override".to_owned(),
                        Style::default()
                            .fg(theme().warning)
                            .add_modifier(Modifier::BOLD),
                    ),
                    (
                        "This value wins for this invocation.".to_owned(),
                        Style::default().fg(theme().secondary),
                    ),
                ],
                width,
                None,
            );
        }
        rows.push(Row::blank());
        match field.kind {
            Kind::Theme => {
                let current = self.config().theme.unwrap_or_default();
                add_section_title(&mut rows, "Options", width);
                rows.push(Row::blank());
                let preview_count = usize::from(width.saturating_sub(31)).clamp(1, 4);
                for (index, &name) in self.themes.iter().enumerate() {
                    let palette = theme::Theme::from_name(name);
                    let tone = match palette.background {
                        Some(ratatui::style::Color::Rgb(r, g, b))
                            if 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)
                                >= 128_000 =>
                        {
                            "Light"
                        }
                        _ => "Dark",
                    };
                    let selected = name == current;
                    let marker = if selected { "[x]" } else { "[ ]" };
                    let mut spans = vec![
                        Span::styled(
                            marker,
                            if selected {
                                Style::default()
                                    .fg(theme().success)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(theme().secondary)
                            },
                        ),
                        Span::raw(" "),
                        Span::styled(
                            format!("{:<20}", name_of(name)),
                            if selected {
                                Style::default()
                                    .fg(theme().primary)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default()
                                    .fg(theme().text)
                                    .add_modifier(Modifier::BOLD)
                            },
                        ),
                        Span::raw(" "),
                        Span::styled(format!("{tone:<5}"), Style::default().fg(theme().secondary)),
                        Span::raw(" "),
                    ];
                    spans.extend(
                        palette
                            .chart
                            .iter()
                            .take(preview_count)
                            .map(|color| Span::styled("■", Style::default().fg(*color))),
                    );
                    rows.push(Row {
                        line: Line::from(spans),
                        hit: Some(Hit::Choice(index)),
                    });
                }
            }
            Kind::Choice(options) => {
                let chosen = self.selected_choice();
                add_section_title(&mut rows, "Options", width);
                rows.push(Row::blank());
                let value_column = options
                    .iter()
                    .map(|(value, _)| value.width())
                    .max()
                    .unwrap_or(0);
                let description_column = 3 + 1 + value_column + 2;
                for (index, (value, description)) in options.iter().enumerate() {
                    let selected = Some(index) == chosen;
                    let marker = if selected { "[x]" } else { "[ ]" };
                    let marker_span = Span::styled(
                        marker,
                        if selected {
                            Style::default()
                                .fg(theme().success)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme().secondary)
                        },
                    );
                    let value_span = Span::styled(
                        format!(
                            "{value}{}",
                            " ".repeat(value_column.saturating_sub(value.width()))
                        ),
                        if selected {
                            Style::default()
                                .fg(theme().primary)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                                .fg(theme().text)
                                .add_modifier(Modifier::BOLD)
                        },
                    );
                    let description_width = width.saturating_sub(description_column as u16).max(1);
                    let mut description_lines = wrapped_spans(
                        vec![(
                            (*description).to_owned(),
                            Style::default().fg(theme().secondary),
                        )],
                        description_width,
                    )
                    .into_iter();
                    if let Some(description_spans) = description_lines.next() {
                        let mut line =
                            vec![marker_span, Span::raw(" "), value_span, Span::raw("  ")];
                        line.extend(description_spans);
                        rows.push(Row {
                            line: Line::from(line),
                            hit: Some(Hit::Choice(index)),
                        });
                    }
                    rows.extend(description_lines.map(|description_spans| {
                        let mut spans = vec![Span::raw(" ".repeat(description_column))];
                        spans.extend(description_spans);
                        Row {
                            line: Line::from(spans),
                            hit: Some(Hit::Choice(index)),
                        }
                    }));
                }
            }
            Kind::Headers => {
                add_section_title(&mut rows, "Headers", width);
                rows.push(Row::blank());
                for (index, header) in self.headers().iter().enumerate() {
                    let text = if sensitive_header(header) {
                        format!("{}: <redacted>", header.split_once(':').unwrap().0)
                    } else {
                        header.escape_debug().to_string()
                    };
                    let selected = self.header == index;
                    rows.push(Row {
                        line: Line::from(vec![
                            Span::styled(
                                if selected { "[x]" } else { "[ ]" },
                                if selected {
                                    Style::default()
                                        .fg(theme().success)
                                        .add_modifier(Modifier::BOLD)
                                } else {
                                    Style::default().fg(theme().secondary)
                                },
                            ),
                            Span::raw(" "),
                            Span::styled(
                                text,
                                if selected {
                                    Style::default()
                                        .fg(theme().primary)
                                        .add_modifier(Modifier::BOLD)
                                } else {
                                    Style::default()
                                        .fg(theme().text)
                                        .add_modifier(Modifier::BOLD)
                                },
                            ),
                        ]),
                        hit: Some(Hit::Header(index)),
                    });
                }
                let index = self.headers().len();
                let selected = self.header == index;
                rows.push(Row {
                    line: Line::styled(
                        "+ Add header",
                        if selected {
                            Style::default()
                                .fg(theme().primary)
                                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                        } else {
                            Style::default()
                                .fg(theme().primary)
                                .add_modifier(Modifier::BOLD)
                        },
                    ),
                    hit: Some(Hit::Header(index)),
                });
            }
            Kind::Text | Kind::Token if self.input.is_none() => {
                let value = display_value(self.config(), field);
                let modified = self.modified(field);
                rows.push(Row {
                    line: Line::from(vec![
                        Span::styled(
                            "[ Edit ]",
                            Style::default()
                                .fg(theme().primary)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            value,
                            if modified {
                                Style::default()
                                    .fg(theme().warning)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default()
                                    .fg(theme().text)
                                    .add_modifier(Modifier::BOLD)
                            },
                        ),
                    ]),
                    hit: Some(Hit::Input),
                });
            }
            Kind::Text | Kind::Token => {}
        }
        if let Some(input) = &self.input {
            rows.push(Row {
                line: Line::styled(
                    input.visible(width),
                    Style::default()
                        .fg(theme().primary)
                        .add_modifier(Modifier::BOLD),
                ),
                hit: Some(Hit::Input),
            });
        }
        rows
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.header = self.headers().len();
        self.reveal_field = true;
        self.right_scroll = 0;
        self.reveal_detail = self.selected_choice().map(Hit::Choice);
        self.error = None;
    }

    fn selected_choice(&self) -> Option<usize> {
        let field = &FIELDS[self.selected];
        match field.kind {
            Kind::Theme => self
                .themes
                .iter()
                .position(|&name| name == self.config().theme.unwrap_or_default()),
            Kind::Choice(options) => {
                let value = self.config().value(field.key);
                options.iter().position(|(choice, _)| {
                    *choice == value.as_deref().unwrap_or(Config::default_value(field.key))
                })
            }
            _ => None,
        }
    }

    fn choose(&mut self, index: usize) {
        let value = match FIELDS[self.selected].kind {
            Kind::Theme => name_of(self.themes[index]),
            Kind::Choice(options) => options[index].0.to_owned(),
            _ => return,
        };
        self.set_value(&value);
        self.reveal_detail = Some(Hit::Choice(index));
    }

    fn begin_input(&mut self) {
        let field = &FIELDS[self.selected];
        self.input = match field.kind {
            Kind::Text => Some(Input::new(
                &self.config().value(field.key).unwrap_or_default(),
                None,
                false,
            )),
            Kind::Token => Some(Input::new("", None, true)),
            Kind::Headers => {
                let header = self.headers().get(self.header);
                let value = header.map(String::as_str).unwrap_or_default();
                Some(Input::new(
                    value,
                    Some(self.header),
                    sensitive_header(value),
                ))
            }
            _ => None,
        };
        if self.input.is_some() {
            self.error = None;
            self.reveal_detail = Some(Hit::Input);
        }
    }

    fn commit_input(&mut self) -> bool {
        let Some(input) = self.input.take() else {
            return true;
        };
        let text: String = input.text.iter().collect();
        let valid = if let Some(index) = input.header {
            let mut headers = self.headers().to_vec();
            if index == headers.len() {
                headers.push(text);
            } else {
                headers[index] = text;
            }
            self.set_value(&encode_headers(&headers))
        } else if text.is_empty() {
            // A blank replacement for a masked token leaves the saved token in place.
            true
        } else {
            self.set_value(&text)
        };
        if !valid {
            self.input = Some(input);
            self.reveal_detail = Some(Hit::Input);
        }
        valid
    }

    fn set_value(&mut self, value: &str) -> bool {
        let field = &FIELDS[self.selected];
        self.restart_notice_shown = false;
        match self.draft.set_value(field.key, value) {
            Ok(()) => {
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(if matches!(field.kind, Kind::Headers) {
                    "Invalid HTTP header. Use Name: value.".to_owned()
                } else {
                    format!("{error:#}")
                });
                false
            }
        }
    }

    fn modified(&self, field: &Field) -> bool {
        self.config().value(field.key) != self.original.config.value(field.key)
    }

    fn headers(&self) -> &[String] {
        self.config().ping.header.as_deref().unwrap_or_default()
    }
}

fn modified_selection_style(background: Color, warning: Color, destination: Color) -> Style {
    let foreground =
        if contrast_ratio(warning, background) >= contrast_ratio(destination, background) {
            warning
        } else {
            destination
        };
    Style::default().fg(foreground).add_modifier(Modifier::BOLD)
}

fn contrast_ratio(first: Color, second: Color) -> f64 {
    let first = relative_luminance(first);
    let second = relative_luminance(second);
    (first.max(second) + 0.05) / (first.min(second) + 0.05)
}

fn relative_luminance(color: Color) -> f64 {
    let Color::Rgb(red, green, blue) = color else {
        return 0.0;
    };
    let channel = |value: u8| {
        let value = f64::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(red) + 0.7152 * channel(green) + 0.0722 * channel(blue)
}

fn add_section_title(rows: &mut Vec<Row>, title: &str, width: u16) {
    add_styled_text(
        rows,
        vec![(
            title.to_owned(),
            Style::default()
                .fg(theme().primary)
                .add_modifier(Modifier::BOLD),
        )],
        width,
        None,
    );
}

fn add_metadata(
    rows: &mut Vec<Row>,
    label: &str,
    value: &str,
    note: Option<&str>,
    value_style: Style,
    width: u16,
) {
    let indent = META_LABEL_WIDTH + 3;
    let value_width = width.saturating_sub(indent as u16).max(1);
    let mut parts = vec![(value.to_owned(), value_style)];
    if let Some(note) = note {
        parts.push((note.to_owned(), Style::default().fg(theme().secondary)));
    }
    for (line_index, spans) in wrapped_spans(parts, value_width).into_iter().enumerate() {
        let mut line = if line_index == 0 {
            vec![
                Span::styled(
                    "·".to_owned(),
                    Style::default()
                        .fg(theme().primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    format!("{label:<META_LABEL_WIDTH$}"),
                    Style::default().fg(theme().secondary),
                ),
                Span::raw(" "),
            ]
        } else {
            vec![Span::raw(" ".repeat(indent))]
        };
        line.extend(spans);
        rows.push(Row {
            line: Line::from(line),
            hit: None,
        });
    }
}

fn add_styled_text(rows: &mut Vec<Row>, parts: Vec<(String, Style)>, width: u16, hit: Option<Hit>) {
    for spans in wrapped_spans(parts, width) {
        rows.push(Row {
            line: Line::from(spans),
            hit,
        });
    }
}

fn wrapped_spans(parts: Vec<(String, Style)>, width: u16) -> Vec<Vec<Span<'static>>> {
    let width = usize::from(width.max(1));
    let mut words = Vec::new();
    for (text, style) in parts {
        for word in text.split_whitespace() {
            words.push((truncate(word, width as u16), style));
        }
    }
    if words.is_empty() {
        return vec![Vec::new()];
    }
    let mut lines = Vec::new();
    let mut line: Vec<Span<'static>> = Vec::new();
    let mut line_width = 0usize;
    for (word, style) in words {
        let word_width = word.width();
        if line_width > 0 && line_width + 1 + word_width > width {
            lines.push(std::mem::take(&mut line));
            line_width = 0;
        }
        if line_width > 0 {
            line.push(Span::raw(" "));
            line_width += 1;
        }
        line.push(Span::styled(word, style));
        line_width += word_width;
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn render_rows(
    frame: &mut Frame,
    area: Rect,
    rows: Vec<Row>,
    scroll: usize,
    hits: &mut Vec<(Rect, Hit)>,
) {
    let count = rows.len();
    for (offset, row) in rows
        .into_iter()
        .skip(scroll)
        .take(usize::from(area.height))
        .enumerate()
    {
        let line = Rect::new(area.x, area.y + offset as u16, area.width, 1);
        frame.render_widget(row.line, line);
        if let Some(hit) = row.hit {
            hits.push((line, hit));
        }
    }
    let scrollbar = Rect::new(area.right(), area.y, 1, area.height);
    targets::draw_scrollbar(frame, scrollbar, count, scroll);
}

fn visible_offset(
    offset: usize,
    count: usize,
    height: u16,
    reveal: Option<Hit>,
    rows: &[Row],
) -> usize {
    let height = usize::from(height);
    let mut offset = offset.min(count.saturating_sub(height));
    if height != 0
        && let Some(row) = rows
            .iter()
            .position(|row| reveal.is_some() && reveal == row.hit)
    {
        offset = offset.max((row + 1).saturating_sub(height)).min(row);
    }
    offset
}

fn cycle(index: usize, count: usize, backwards: bool) -> usize {
    (index + if backwards { count - 1 } else { 1 }) % count
}

fn name_of(value: impl ValueEnum) -> String {
    value.to_possible_value().unwrap().get_name().to_owned()
}

fn display_value(config: &Config, field: &Field) -> String {
    match field.kind {
        Kind::Token if config.geo.token.is_some() => "<redacted>".to_owned(),
        Kind::Headers => config
            .ping
            .header
            .as_ref()
            .map(|headers| format!("{} headers", headers.len()))
            .unwrap_or_else(|| "[]".to_owned()),
        _ => config
            .value(field.key)
            .map(|value| value.escape_debug().to_string())
            .unwrap_or_else(|| Config::default_value(field.key).to_owned()),
    }
}

fn overridden(key: &str, options: CliOverrides) -> bool {
    match key {
        "output" => options.output,
        "theme" => options.theme,
        "ping.count" => options.ping_count,
        "ping.interval" => options.ping_interval,
        "ping.timeout" => options.ping_timeout,
        "ping.deadline" => options.ping_deadline,
        "ping.ttl" => options.ping_ttl,
        "ping.size" => options.ping_size,
        "ping.sort" => options.ping_sort,
        "ping.timestamp" => options.ping_timestamp,
        "ping.timestamp_format" => options.ping_timestamp_format,
        "ping.header" => options.ping_headers,
        "traceroute.max_hops" => options.trace_max_hops,
        "traceroute.size" => options.trace_size,
        "traceroute.timeout" => options.trace_timeout,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn editor(path: &std::path::Path) -> ConfigEditor {
        ConfigEditor::new(
            ConfigManager::from_path(path.to_path_buf()).unwrap(),
            (ThemeName::Default, true),
            CliOverrides::default(),
        )
    }

    fn key(editor: &mut ConfigEditor, code: KeyCode) -> Action {
        editor.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_text(editor: &mut ConfigEditor, text: &str) {
        for character in text.chars() {
            key(editor, KeyCode::Char(character));
        }
    }

    fn mouse(editor: &mut ConfigEditor, area: Rect, kind: MouseEventKind) {
        editor.handle_mouse(MouseEvent {
            kind,
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        });
    }

    #[test]
    fn scrolled_keys_and_wrapped_choices_use_the_rendered_hit_areas() {
        let temp = tempfile::tempdir().unwrap();
        for (width, height) in [(100, 30), (52, 36)] {
            let mut editor = editor(&temp.path().join("config.toml"));
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| editor.draw(frame, None)).unwrap();
            assert_eq!(editor.panes[0].y == editor.panes[1].y, width >= 88);

            let mut checked = [false; FIELDS.len()];
            for _ in 0..FIELDS.len() {
                let hits = editor.hits.clone();
                for (area, hit) in hits {
                    if let Hit::Field(index) = hit {
                        mouse(&mut editor, area, MouseEventKind::Down(MouseButton::Left));
                        assert_eq!(editor.selected, index);
                        checked[index] = true;
                    }
                }
                let pane = editor.panes[0];
                mouse(&mut editor, pane, MouseEventKind::ScrollDown);
                terminal.draw(|frame| editor.draw(frame, None)).unwrap();
            }
            assert!(checked.into_iter().all(|seen| seen));

            for field in [0, 1, 2, 7, 8, 9, 10] {
                editor.select(field);
                let count = match FIELDS[field].kind {
                    Kind::Theme => editor.themes.len(),
                    Kind::Choice(options) => options.len(),
                    _ => unreachable!(),
                };
                for index in 0..count {
                    editor.reveal_detail = Some(Hit::Choice(index));
                    terminal.draw(|frame| editor.draw(frame, None)).unwrap();
                    let (area, _) = editor
                        .hits
                        .iter()
                        .rev()
                        .find(|(_, hit)| *hit == Hit::Choice(index))
                        .copied()
                        .unwrap();
                    mouse(&mut editor, area, MouseEventKind::Down(MouseButton::Left));
                    assert_eq!(editor.selected_choice(), Some(index));
                }
            }
        }
    }

    #[test]
    fn draft_validates_edits_masks_secrets_and_applies_header_rows() {
        let temp = tempfile::tempdir().unwrap();
        let mut editor = editor(&temp.path().join("config.toml"));
        editor.select(4);
        key(&mut editor, KeyCode::Enter);
        type_text(&mut editor, "oops");
        assert_eq!(key(&mut editor, KeyCode::F(10)), Action::None);
        assert!(editor.error.as_deref().unwrap().contains("ping.interval"));
        editor.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_text(&mut editor, "0.5");
        key(&mut editor, KeyCode::Enter);
        assert_eq!(editor.config().ping.interval, Some(0.5));
        key(&mut editor, KeyCode::Delete);
        assert_eq!(editor.config().ping.interval, None);

        editor.select(17);
        key(&mut editor, KeyCode::Enter);
        type_text(&mut editor, "hidden-token");
        assert!(
            !editor
                .input
                .as_ref()
                .unwrap()
                .visible(80)
                .contains("hidden-token")
        );
        key(&mut editor, KeyCode::Enter);
        assert_eq!(display_value(editor.config(), &FIELDS[17]), "<redacted>");

        editor.select(11);
        key(&mut editor, KeyCode::Enter);
        type_text(&mut editor, "Authorization: private-test-value");
        assert!(
            !editor
                .input
                .as_ref()
                .unwrap()
                .visible(80)
                .contains("private-test-value")
        );
        key(&mut editor, KeyCode::Enter);
        assert_eq!(editor.headers(), ["Authorization: private-test-value"]);
        assertions_no_secret(&editor);
        key(&mut editor, KeyCode::Enter);
        editor.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_text(&mut editor, "User-Agent: pingx");
        key(&mut editor, KeyCode::Enter);
        assert_eq!(editor.headers(), ["User-Agent: pingx"]);
        key(&mut editor, KeyCode::Backspace);
        assert!(editor.headers().is_empty());
        assert_eq!(key(&mut editor, KeyCode::Esc), Action::Discard);
        assert!(!editor.original.path().exists());
    }

    fn assertions_no_secret(editor: &ConfigEditor) {
        let rows = editor.detail_rows(80);
        assert!(
            rows.iter()
                .any(|row| row.line.to_string().contains("<redacted>"))
        );
        assert!(
            !rows
                .iter()
                .any(|row| row.line.to_string().contains("private-test-value"))
        );
    }

    #[test]
    fn sensitive_header_input_stays_masked_after_renaming() {
        let temp = tempfile::tempdir().unwrap();
        let mut editor = editor(&temp.path().join("config.toml"));
        editor.select(11);
        key(&mut editor, KeyCode::Enter);
        type_text(&mut editor, "Authorization: review-secret");
        key(&mut editor, KeyCode::Home);
        key(&mut editor, KeyCode::Delete);
        assert!(
            !editor
                .input
                .as_ref()
                .unwrap()
                .visible(80)
                .contains("review-secret")
        );
        let input = editor.input.as_ref().unwrap();
        assert!(input.masked);
        assert!(!sensitive_header(&input.text.iter().collect::<String>()));
    }

    #[test]
    fn editor_fields_share_configuration_defaults() {
        let keys: Vec<_> = FIELDS.iter().map(|field| field.key).collect();
        let config_keys: Vec<_> = crate::config::CONFIG_DEFAULTS
            .iter()
            .map(|(key, _)| *key)
            .collect();
        assert_eq!(keys, config_keys);
        let config = Config::default();
        for field in &FIELDS {
            assert_eq!(
                display_value(&config, field),
                Config::default_value(field.key)
            );
        }
    }

    #[test]
    fn editor_uses_spaced_sections_and_theme_aware_text_hierarchy() {
        let temp = tempfile::tempdir().unwrap();
        let mut editor = editor(&temp.path().join("config.toml"));

        editor.select(5);
        let rows = editor.detail_rows(80);
        let text: Vec<_> = rows.iter().map(|row| row.line.to_string()).collect();
        assert_eq!(text[0], "");
        assert_eq!(text[1], FIELDS[5].description);
        assert_eq!(text[2], "");
        assert!(text.iter().any(|line| line == "· Default unset"));
        assert!(text.iter().any(|line| line == "· Saved   unset (default)"));
        for prefix in ["· Default", "· Saved"] {
            let row = rows
                .iter()
                .find(|row| row.line.to_string().starts_with(prefix))
                .unwrap();
            let value_column: usize = row
                .line
                .spans
                .iter()
                .take(4)
                .map(|span| span.content.width())
                .sum();
            assert_eq!(value_column, 10);
        }
        let edit = text
            .iter()
            .position(|line| line == "[ Edit ] unset")
            .unwrap();
        assert_eq!(text[edit - 1], "");
        assert!(
            rows[edit].line.spans[0]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert_eq!(rows[edit].line.spans[0].style.fg, Some(theme().primary));
        assert_eq!(rows[edit].line.spans[2].style.fg, Some(theme().text));
        assert!(
            rows[edit].line.spans[2]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );

        editor.select(1);
        let rows = editor.detail_rows(80);
        let text: Vec<_> = rows.iter().map(|row| row.line.to_string()).collect();
        assert!(text.iter().any(|line| line == "Options"));
        assert!(text.iter().any(|line| line.starts_with("[x] tui")));
        assert!(text.iter().any(|line| line.starts_with("[ ] text")));
        assert!(
            !text
                .iter()
                .any(|line| line.contains("(*)") || line.contains("( )"))
        );
        let selected = rows
            .iter()
            .find(|row| row.line.to_string().starts_with("[x] tui"))
            .unwrap();
        assert_eq!(selected.line.spans[0].style.fg, Some(theme().success));
        assert_eq!(selected.line.spans[2].style.fg, Some(theme().primary));

        editor.select(9);
        let option_rows: Vec<_> = editor
            .detail_rows(100)
            .into_iter()
            .filter(|row| matches!(row.hit, Some(Hit::Choice(_))))
            .collect();
        assert_eq!(option_rows.len(), 4);
        for row in option_rows {
            let description_column: usize = row
                .line
                .spans
                .iter()
                .take(4)
                .map(|span| span.content.width())
                .sum();
            assert_eq!(description_column, 13);
            assert!(!row.line.to_string().contains(" — "));
        }

        editor.select(0);
        let theme_rows: Vec<_> = editor
            .detail_rows(80)
            .into_iter()
            .filter(|row| matches!(row.hit, Some(Hit::Choice(_))))
            .collect();
        assert!(!theme_rows.is_empty());
        for row in theme_rows {
            let swatch_column: usize = row
                .line
                .spans
                .iter()
                .take_while(|span| !span.content.contains('■'))
                .map(|span| span.content.width())
                .sum();
            assert_eq!(swatch_column, 31);
        }

        let fields = editor.field_rows(80);
        let selected = fields
            .iter()
            .find(|row| row.hit == Some(Hit::Field(0)))
            .unwrap();
        assert_eq!(selected.line.style.bg, Some(theme().text));
        assert!(selected.line.style.add_modifier.contains(Modifier::BOLD));
        assert!(
            !selected
                .line
                .style
                .add_modifier
                .contains(Modifier::REVERSED)
        );
        assert!(
            selected
                .line
                .spans
                .iter()
                .all(|span| span.style.bg.is_none())
        );
        let mut terminal = Terminal::new(TestBackend::new(100, 36)).unwrap();
        terminal.draw(|frame| editor.draw(frame, None)).unwrap();
        let (area, _) = editor
            .hits
            .iter()
            .find(|(_, hit)| *hit == Hit::Field(0))
            .copied()
            .unwrap();
        let buffer = terminal.backend().buffer();
        for column in area.x..area.right() {
            assert_eq!(buffer[(column, area.y)].bg, theme().text);
        }

        key(&mut editor, KeyCode::Tab);
        let fields = editor.field_rows(80);
        let modified = fields
            .iter()
            .find(|row| row.hit == Some(Hit::Field(0)))
            .unwrap();
        assert_eq!(modified.line.style.bg, Some(theme().text));
        let modified_foreground =
            modified_selection_style(theme().text, theme().warning, theme().destination).fg;
        let text = modified.line.to_string();
        assert!(text.find('*').unwrap() > text.find("theme").unwrap());
        assert_eq!(modified.line.spans[4].content, "*");
        assert_eq!(modified.line.spans[4].style.fg, modified_foreground);
        assert_eq!(modified.line.spans[4].style.bg, None);
        assert_eq!(modified.line.spans[6].style.fg, modified_foreground);
        assert_eq!(modified.line.spans[6].style.bg, None);
    }

    #[test]
    fn modified_selection_text_uses_the_highest_contrast_accent() {
        for name in theme_names() {
            let palette = theme::Theme::from_name(name);
            let style =
                modified_selection_style(palette.text, palette.warning, palette.destination);
            let foreground = style.fg.unwrap();
            let chosen = contrast_ratio(foreground, palette.text);
            let available = contrast_ratio(palette.warning, palette.text)
                .max(contrast_ratio(palette.destination, palette.text));
            assert!((chosen - available).abs() < f64::EPSILON, "{name:?}");
            assert!(chosen > 1.2, "{name:?}: contrast {chosen:.2}");
        }
    }

    #[test]
    fn save_failure_keeps_draft_and_retry_merges_latest_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let mut editor = editor(&path);
        key(&mut editor, KeyCode::Tab);
        let theme = editor.preview().0;
        assert_ne!(theme, ThemeName::Default);
        assert!(!path.exists());
        editor.select(2);
        key(&mut editor, KeyCode::Tab);
        assert_eq!(editor.preview(), (theme, false));
        std::fs::write(&path, "[invalid").unwrap();
        assert!(editor.save().is_err());
        assert_eq!(editor.preview(), (theme, false));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[invalid");
        std::fs::write(
            &path,
            "custom_key = true
[ping]
timeout = 2.0
",
        )
        .unwrap();
        let saved = editor.save().unwrap().unwrap();
        assert_eq!(saved.theme, Some(theme));
        assert_eq!(saved.background, Some(false));
        assert_eq!(saved.ping.timeout, Some(2.0));
        let saved_table: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
        assert_eq!(saved_table["custom_key"].as_bool(), Some(true));
    }

    #[test]
    fn every_configuration_field_can_be_edited_saved_and_reset() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let mut editor = editor(&path);
        let values = [
            "nord",
            "json",
            "false",
            "10",
            "0.5",
            "30",
            "128",
            "true",
            "iso",
            "loss",
            "bar",
            "[\"User-Agent: pingx\"]",
            "120",
            "2",
            "24",
            "60",
            "3",
            "test-token",
            "ipv4.bin",
            "ipv6.bin",
        ];
        for (index, value) in values.iter().enumerate() {
            editor.select(index);
            assert!(editor.set_value(value), "{}", FIELDS[index].key);
        }
        let saved = editor.save().unwrap().unwrap();
        for (field, value) in FIELDS.iter().zip(values) {
            assert_eq!(
                saved.value(field.key).as_deref(),
                Some(value),
                "{}",
                field.key
            );
        }
        for (index, field) in FIELDS.iter().enumerate() {
            editor.select(index);
            key(&mut editor, KeyCode::Delete);
            assert!(editor.config().value(field.key).is_none());
        }
        editor.save().unwrap().unwrap();
        let reloaded = ConfigManager::from_path(path).unwrap();
        assert!(
            FIELDS
                .iter()
                .all(|field| reloaded.config.value(field.key).is_none())
        );
    }

    #[test]
    fn empty_save_creates_no_file_and_a_write_failure_preserves_the_draft() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let mut editor = editor(&path);
        assert!(editor.save().unwrap().is_none());
        assert!(!path.exists());
        key(&mut editor, KeyCode::Tab);
        std::fs::create_dir(path.with_extension("toml.lock")).unwrap();
        assert!(editor.save().is_err());
        assert!(editor.has_changes());
        assert!(!path.exists());
    }

    #[test]
    fn footer_uses_one_line_when_wide_and_wraps_when_narrow() {
        let temp = tempfile::tempdir().unwrap();
        let mut editor = editor(&temp.path().join("config.toml"));
        let expected = [
            "↑↓ key",
            "←→ group",
            "Tab value",
            "Enter edit",
            "F10 save",
            "Esc discard",
            "Del reset",
        ];

        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| editor.draw(frame, None)).unwrap();
        let buffer = terminal.backend().buffer();
        let row: String = (0..buffer.area.width)
            .map(|column| buffer[(column, 28)].symbol())
            .collect();
        for item in expected {
            assert!(row.contains(item), "{item} missing: {row}");
        }

        let mut terminal = Terminal::new(TestBackend::new(40, 24)).unwrap();
        terminal.draw(|frame| editor.draw(frame, None)).unwrap();
        let buffer = terminal.backend().buffer();
        let find = |text: &str| -> Option<(u16, u16)> {
            let width = text.chars().count();
            (0..buffer.area.height).find_map(|row| {
                let row_text: Vec<_> = (0..buffer.area.width)
                    .map(|column| buffer[(column, row)].symbol())
                    .collect();
                row_text
                    .windows(width)
                    .position(|window| window.concat() == text)
                    .map(|column| (column as u16, row))
            })
        };
        for item in expected {
            assert!(find(item).is_some(), "{item} missing");
        }
        assert_ne!(find("↑↓ key").unwrap().1, find("Del reset").unwrap().1);
    }
}
