use super::*;

const COLUMNS: usize = 2;

pub(super) fn height(count: usize) -> u16 {
    2 + count.div_ceil(COLUMNS).clamp(1, 2) as u16
}

pub(super) struct Grid {
    area: Rect,
    inner: Rect,
    columns: [Rect; COLUMNS],
    first_row: usize,
    selected: Option<usize>,
}

impl Grid {
    pub(super) fn new(area: Rect, selected: Option<usize>) -> Self {
        let inner = panel("").inner(area);
        let columns =
            Layout::horizontal([Constraint::Ratio(1, COLUMNS as u32); COLUMNS]).areas(area);
        let first_row = selected
            .map(|index| (index / COLUMNS + 1).saturating_sub(usize::from(inner.height)))
            .unwrap_or(0);
        Self {
            area,
            inner,
            columns,
            first_row,
            selected,
        }
    }

    pub(super) fn draw<'a>(
        &self,
        frame: &mut Frame,
        title: impl Into<String>,
        item: impl Fn(usize) -> Option<(&'a str, Style)>,
    ) {
        frame.render_widget(panel(title), self.area);
        for row in 0..self.inner.height {
            for (column, cell) in self.columns.iter().enumerate() {
                let index = self.index(column, row);
                let Some((label, style)) = item(index) else {
                    continue;
                };
                let style = if self.selected == Some(index) {
                    style.add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    style
                };
                let width = cell.width.saturating_sub(4);
                let text = truncate(label, width);
                frame.render_widget(
                    Paragraph::new(text).style(style),
                    Rect::new(cell.x + 2, self.inner.y + row, width, 1),
                );
            }
        }
    }

    pub(super) fn hit_test(&self, column: u16, row: u16) -> Option<usize> {
        if !self.inner.contains((column, row).into()) {
            return None;
        }
        let grid_column = usize::from(column >= self.columns[1].x);
        Some(self.index(grid_column, row - self.inner.y))
    }

    fn index(&self, column: usize, row: u16) -> usize {
        (self.first_row + usize::from(row)) * COLUMNS + column
    }
}
