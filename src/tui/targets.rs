use super::*;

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
