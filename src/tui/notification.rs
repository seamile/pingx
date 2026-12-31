use super::{theme, truncate, viewport};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

const DEFAULT_DISPLAY_DURATION: Duration = Duration::from_secs(5);
const MAX_CONTENT_WIDTH: u16 = 32;

#[derive(Default)]
pub(super) struct Notifications {
    active: Option<Notification>,
}

struct Notification {
    message: String,
    started_at: Instant,
    duration: Duration,
    background: Option<Color>,
}

impl Notification {
    fn active_message(&self, now: Instant) -> Option<&str> {
        (now.saturating_duration_since(self.started_at) < self.duration)
            .then_some(self.message.as_str())
    }
}

impl Notifications {
    #[cfg(test)]
    pub(super) fn has_active(&self, now: Instant) -> bool {
        self.active
            .as_ref()
            .is_some_and(|notification| notification.active_message(now).is_some())
    }

    pub(super) fn error(&mut self, message: impl Into<String>) {
        self.active = Some(Notification {
            message: message.into(),
            started_at: Instant::now(),
            duration: DEFAULT_DISPLAY_DURATION,
            background: None,
        });
    }

    #[cfg(test)]
    pub(super) fn error_with(
        &mut self,
        message: impl Into<String>,
        background: Color,
        duration: Duration,
    ) {
        self.active = Some(Notification {
            message: message.into(),
            started_at: Instant::now(),
            duration,
            background: Some(background),
        });
    }

    pub(super) fn draw(&self, frame: &mut Frame) {
        let Some(notification) = &self.active else {
            return;
        };
        let Some(message) = notification.active_message(Instant::now()) else {
            return;
        };
        let background = notification
            .background
            .unwrap_or_else(|| theme().error_background);
        let viewport = viewport(frame.area());
        if viewport.width < 8 || viewport.height < 4 {
            return;
        }
        let inner_width = viewport.width.saturating_sub(6).clamp(1, MAX_CONTENT_WIDTH);
        let width = inner_width.saturating_add(4);
        let lines = wrap_words(message, inner_width);
        let line_count = u16::try_from(lines.len()).unwrap_or(u16::MAX);
        let height = line_count.saturating_add(2).min(viewport.height);
        let area = Rect::new(
            viewport.right().saturating_sub(width + 1),
            viewport
                .y
                .saturating_add(4)
                .min(viewport.bottom().saturating_sub(height)),
            width,
            height,
        );

        frame.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme().destination))
            .style(Style::default().bg(background))
            .padding(Padding::horizontal(1))
            .title(Line::from(Span::styled(
                " ERROR ",
                Style::default()
                    .fg(theme().destination)
                    .add_modifier(Modifier::BOLD),
            )));
        frame.render_widget(
            Paragraph::new(lines.join("\n"))
                .style(Style::default().fg(theme().text).bg(background))
                .block(block),
            area,
        );
    }
}

pub(super) fn wrap_words(message: &str, max_width: u16) -> Vec<String> {
    let max_width = usize::from(max_width.max(1));
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in message.split_whitespace() {
        let word = truncate(word, max_width as u16);
        if line.is_empty() {
            line = word;
        } else if line.width() + 1 + word.width() <= max_width {
            line.push(' ');
            line.push_str(&word);
        } else {
            lines.push(std::mem::take(&mut line));
            line = word;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn notifications_expire_after_five_seconds() {
        let started_at = Instant::now();
        let notification = Notification {
            message: "failed".into(),
            started_at,
            duration: Duration::from_secs(3),
            background: Some(theme().error_background),
        };
        assert_eq!(
            notification.active_message(started_at + Duration::from_secs(2)),
            Some("failed")
        );
        assert_eq!(
            notification.active_message(started_at + Duration::from_secs(3)),
            None
        );
    }

    #[test]
    fn notification_draws_the_message() {
        let mut notifications = Notifications::default();
        let background = Color::Rgb(20, 40, 70);
        notifications.error_with("pingx: bad target", background, Duration::from_secs(2));
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| notifications.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("ERROR"));
        assert!(text.contains("pingx: bad target"));
        assert!(buffer.content().iter().any(|cell| cell.bg == background));
    }

    #[test]
    fn notification_wraps_at_word_boundaries_within_thirty_two_columns() {
        assert_eq!(
            wrap_words("alpha beta gamma delta", 11),
            ["alpha beta", "gamma delta"]
        );
        let message = "pingx: verylonghostname.example: Failed to resolve host";
        let lines = wrap_words(message, MAX_CONTENT_WIDTH);
        assert!(lines.iter().all(|line| line.width() <= 32));
        assert_eq!(
            lines
                .iter()
                .map(|line| line.split_whitespace().count())
                .sum::<usize>(),
            message.split_whitespace().count()
        );
    }

    #[test]
    fn overlength_words_are_truncated_without_splitting() {
        let lines = wrap_words("short supercalifragilisticexpialidocious end", 12);
        assert_eq!(lines, ["short", "supercali...", "end"]);
        assert!(lines.iter().all(|line| line.width() <= 12));
    }
}
