use super::*;
use ratatui::widgets::{Scrollbar, ScrollbarOrientation, ScrollbarState};

pub(super) fn draw_scrollbar(frame: &mut Frame, area: Rect, count: usize, offset: usize) {
    let visible = usize::from(area.height);
    if area.width == 0 || visible == 0 || count <= visible {
        return;
    }
    let mut state = ScrollbarState::new(count - visible + 1)
        .position(offset.min(count - visible))
        .viewport_content_length(visible);
    frame.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .thumb_symbol("┃")
            .track_symbol(Some("│"))
            .track_style(Style::default().fg(theme().border))
            .thumb_style(Style::default().fg(theme().secondary)),
        area,
        &mut state,
    );
}

pub(super) const COLUMNS: usize = 2;
const MAX_ROWS: usize = 6;

pub(super) fn height(count: usize) -> u16 {
    height_for_rows(count.div_ceil(COLUMNS))
}

pub(super) fn height_for_rows(rows: usize) -> u16 {
    2 + rows.clamp(1, MAX_ROWS) as u16
}

pub(super) fn pane_rows(count: usize) -> [usize; COLUMNS] {
    let left = count.div_ceil(COLUMNS);
    [left, count - left]
}

pub(super) fn locate(index: usize, count: usize) -> Option<(usize, usize)> {
    let [left, right] = pane_rows(count);
    if index < left {
        Some((0, index))
    } else if index < left + right {
        Some((1, index - left))
    } else {
        None
    }
}

pub(super) fn global_index(pane: usize, row: usize, count: usize) -> Option<usize> {
    if pane >= COLUMNS {
        return None;
    }
    let [left, right] = pane_rows(count);
    let rows = if pane == 0 { left } else { right };
    (row < rows).then_some(if pane == 0 { row } else { left + row })
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Scroll {
    selected: [usize; COLUMNS],
}

impl Scroll {
    pub(super) fn select(&mut self, pane: usize, row: usize) {
        if let Some(selected) = self.selected.get_mut(pane) {
            *selected = row;
        }
    }

    fn row(&self, pane: usize) -> usize {
        self.selected[pane]
    }
}

pub(super) struct Grid {
    area: Rect,
    inner: Rect,
    columns: [Rect; COLUMNS],
    offsets: [usize; COLUMNS],
    rows: [usize; COLUMNS],
    selected: Option<(usize, usize)>,
}

impl Grid {
    pub(super) fn new(
        area: Rect,
        rows: [usize; COLUMNS],
        selected: Option<(usize, usize)>,
        scroll: &Scroll,
    ) -> Self {
        let inner = panel("").inner(area);
        let columns =
            Layout::horizontal([Constraint::Ratio(1, COLUMNS as u32); COLUMNS]).areas(area);
        let visible = usize::from(inner.height);
        let offsets = std::array::from_fn(|pane| {
            if rows[pane] == 0 || visible == 0 {
                return 0;
            }
            let row = selected
                .filter(|(selected_pane, _)| *selected_pane == pane)
                .map(|(_, row)| row)
                .unwrap_or_else(|| scroll.row(pane));
            row.min(rows[pane] - 1)
                .saturating_add(1)
                .saturating_sub(visible)
        });
        Self {
            area,
            inner,
            columns,
            offsets,
            rows,
            selected,
        }
    }

    pub(super) fn draw(
        &self,
        frame: &mut Frame,
        title: impl Into<String>,
        item: impl Fn(usize, usize, u16) -> Option<Line<'static>>,
    ) {
        frame.render_widget(panel(title), self.area);
        for pane in 0..COLUMNS {
            let width = self.columns[pane].width.saturating_sub(4);
            for visible_row in 0..self.inner.height {
                let row = self.offsets[pane] + usize::from(visible_row);
                if row >= self.rows[pane] {
                    continue;
                }
                let Some(line) = item(pane, row, width) else {
                    continue;
                };
                let line = if self.selected == Some((pane, row)) {
                    line.patch_style(
                        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD),
                    )
                } else {
                    line
                };
                frame.render_widget(
                    Paragraph::new(line),
                    Rect::new(
                        self.columns[pane].x + 2,
                        self.inner.y + visible_row,
                        width,
                        1,
                    ),
                );
            }
            draw_scrollbar(
                frame,
                Rect::new(
                    self.columns[pane].right().saturating_sub(2),
                    self.inner.y,
                    1,
                    self.inner.height,
                ),
                self.rows[pane],
                self.offsets[pane],
            );
        }
    }

    pub(super) fn hit_test(&self, column: u16, row: u16) -> Option<(usize, usize)> {
        if !self.inner.contains((column, row).into()) {
            return None;
        }
        let pane = usize::from(column >= self.columns[1].x);
        let local = self.offsets[pane] + usize::from(row - self.inner.y);
        (local < self.rows[pane]).then_some((pane, local))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollbar_only_appears_when_content_overflows_and_reaches_both_ends() {
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(6, 4)).unwrap();
        for count in [0, 3, 4] {
            terminal
                .draw(|frame| draw_scrollbar(frame, frame.area(), count, 0))
                .unwrap();
            assert!(
                terminal
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .all(|cell| cell.symbol() == " ")
            );
        }
        terminal
            .draw(|frame| draw_scrollbar(frame, frame.area(), 12, 0))
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(5, 0)].symbol(), "┃");
        terminal
            .draw(|frame| draw_scrollbar(frame, frame.area(), 12, 8))
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(5, 3)].symbol(), "┃");
        assert_eq!(terminal.backend().buffer()[(5, 0)].symbol(), "│");
    }

    #[test]
    fn grid_scrollbars_follow_each_pane_independently() {
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(40, 6)).unwrap();
        terminal
            .draw(|frame| {
                let grid = Grid::new(frame.area(), [12, 4], Some((0, 11)), &Scroll::default());
                grid.draw(frame, "Targets", |_, _, _| Some(Line::from("target")));
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(18, 4)].symbol(), "┃");
        assert_eq!(buffer[(18, 1)].symbol(), "│");
        assert_eq!(buffer[(38, 1)].symbol(), " ");
        terminal
            .draw(|frame| {
                let mut scroll = Scroll::default();
                scroll.select(0, 11);
                Grid::new(frame.area(), [12, 12], Some((1, 0)), &scroll).draw(
                    frame,
                    "Targets",
                    |_, _, _| Some(Line::from("target")),
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(18, 4)].symbol(), "┃");
        assert_eq!(buffer[(38, 1)].symbol(), "┃");
    }
}
