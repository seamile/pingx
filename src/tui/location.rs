use super::*;

pub(super) fn draw(frame: &mut Frame, location: &str, area: Rect) {
    let available_width = area.width.saturating_sub(2);
    if available_width < 8 || area.height < 3 {
        return;
    }
    let location = truncate(location, available_width.saturating_sub(4));
    let width = location.width() as u16 + 4;
    let left = area.right() - width;
    let bottom = area.y + 2;
    let text_area = Rect::new(left + 2, area.y + 1, width - 4, 1);
    let border_style = Style::default().fg(theme().border);
    let blank = " ".repeat(usize::from(width - 2));
    let border = "─".repeat(usize::from(width - 2));
    let buffer = frame.buffer_mut();
    for row in area.y + 1..=bottom {
        buffer.set_string(left + 1, row, &blank, Style::default());
    }
    buffer.set_string(left, area.y, "┬", border_style);
    for row in area.y + 1..bottom {
        buffer.set_string(left, row, "│", border_style);
    }
    buffer.set_string(left, bottom, "╰", border_style);
    buffer.set_string(left + 1, bottom, &border, border_style);
    buffer.set_string(area.right() - 1, bottom, "┤", border_style);
    frame.render_widget(
        Paragraph::new(location)
            .alignment(Alignment::Center)
            .style(Style::default().fg(theme().primary)),
        text_area,
    );
}
