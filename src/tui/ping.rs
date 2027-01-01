use super::*;
use crate::config::PingChartStyle;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Modifier;
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine, Points};
use ratatui::widgets::{Axis, Chart, Dataset, GraphType, List, ListItem, ListState, Paragraph};

type Segment = Vec<(f64, f64)>;
type Series = Vec<(usize, Vec<Segment>)>;
pub(super) const STAT_PANEL_HEIGHT: u16 = 4;
const BASE_SAMPLE_COUNT: u64 = 30;
const BASE_PLOT_WIDTH: u16 = 79;
pub(super) const MAX_STORED_SAMPLES: u64 = 1024;
const STAT_MIN_PANEL_WIDTH: u16 = 16;
const MIN_CHART_HEIGHT: u16 = 6;
const CHART_LOCATION_ROWS: u16 = 2;

struct StatPanel {
    title: &'static str,
    top: (&'static str, String),
    bottom: (&'static str, String),
    color: Color,
}

struct PingLayout {
    portrait: bool,
    header: Rect,
    chart: Rect,
    targets: Rect,
    statistics: Rect,
    footer: Rect,
}

fn ping_shortcuts(state: &PingState, width: u16) -> Vec<(&'static str, &'static str)> {
    let compact = width < 120;
    let mut shortcuts = vec![("↑/↓", if compact { "target" } else { "select target" })];
    if state.addresses.len() > 1 {
        shortcuts.push(("a", if compact { "all" } else { "toggle all" }));
        shortcuts.push(("s", if compact { "sort" } else { "cycle sort" }));
    }
    if !state.show_all && state.target_refs.get(state.selected).is_some() {
        shortcuts.push(("r", if compact { "trace" } else { "traceroute" }));
    }
    shortcuts.push(("g", "geoip"));
    shortcuts.push(("F2", "config"));
    shortcuts.push(("q", "quit"));
    shortcuts
}

fn ping_layout(area: Rect, state: &PingState) -> PingLayout {
    let area = viewport(area);
    let shortcuts = ping_shortcuts(state, area.width);
    let footer_height = footer_height(&shortcuts, area.width);
    let sections = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(footer_height),
    ])
    .split(area);
    let [content, horizontal_targets] =
        Layout::horizontal([Constraint::Min(0), Constraint::Percentage(LIST_PANEL_WIDTH)])
            .areas(sections[1]);
    let rows = statistics_rows(content.width, state.show_all);
    let [horizontal_chart, horizontal_statistics] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(STAT_PANEL_HEIGHT * rows),
    ])
    .areas(content);
    let portrait = horizontal_targets.width < MIN_LIST_PANEL_WIDTH || is_portrait(horizontal_chart);
    let (chart, targets, statistics) = if portrait {
        let rows = if state.show_all { 1 } else { 2 };
        let target_count = state.display_order.len();
        let statistics_height = STAT_PANEL_HEIGHT * rows;
        let target_height = targets::height(target_count).min(
            sections[1]
                .height
                .saturating_sub(statistics_height + MIN_CHART_HEIGHT),
        );
        let [targets, chart, statistics] = Layout::vertical([
            Constraint::Length(target_height),
            Constraint::Min(0),
            Constraint::Length(statistics_height),
        ])
        .areas(sections[1]);
        (chart, targets, statistics)
    } else {
        (horizontal_chart, horizontal_targets, horizontal_statistics)
    };
    PingLayout {
        portrait,
        header: sections[0],
        chart,
        targets,
        statistics,
        footer: sections[2],
    }
}

fn color(index: usize) -> Color {
    let theme = theme();
    if (theme.indexed_chart || theme.background.is_none()) && index >= theme.chart_count {
        return Color::Indexed((index + 16) as u8);
    }
    theme.chart[index % theme.chart_count]
}

pub(super) fn selected_position(state: &PingState) -> Option<usize> {
    state
        .display_order
        .iter()
        .position(|&index| index == state.selected)
}

pub(super) fn sync_scroll(state: &mut PingState) {
    if state.show_all {
        return;
    }
    let count = state.display_order.len();
    if let Some((pane, row)) =
        selected_position(state).and_then(|position| targets::locate(position, count))
    {
        state.scroll.select(pane, row);
    }
}

pub(super) fn sort_order(state: &PingState, mode: crate::cli::SortMode) -> Vec<usize> {
    crate::ordering::sort_order(mode, state.addresses.len(), |index| {
        let stats = state.stats.get(index).copied().unwrap_or_default();
        let loss = loss_percent(
            stats.received,
            state.settled.get(index).copied().unwrap_or(0),
        );
        (
            loss,
            stats.avg_ms.unwrap_or(f64::INFINITY),
            stats.mdev_ms.unwrap_or(f64::INFINITY),
        )
    })
}

#[cfg(test)]
pub(super) fn draw_ping(frame: &mut Frame, state: &PingState) {
    draw_ping_with_style(frame, state, PingChartStyle::default());
}

pub(super) fn draw_ping_with_style(
    frame: &mut Frame,
    state: &PingState,
    chart_style: PingChartStyle,
) {
    if draw_minimum_size_notice(frame) {
        return;
    }
    let layout = ping_layout(frame.area(), state);
    let elapsed = state
        .started_at
        .filter(|_| state.status == "Probing")
        .map(|started| started.elapsed().as_secs_f64() * 1000.0)
        .unwrap_or(state.elapsed_ms);
    let mut details = vec![state.protocol.clone()];
    details.push(format!("-i {:.2}s", state.interval_secs));
    draw_header(
        frame,
        layout.header,
        "PING",
        &details,
        &state.status,
        Some(format!("time {:.3} s", elapsed / 1000.0)),
    );
    draw_targets(frame, state, layout.targets, layout.portrait);
    draw_chart(frame, state, layout.chart, chart_style);
    let stats = if state.show_all {
        all_statistics(&state.stats)
    } else {
        state.stats.get(state.selected).copied().unwrap_or_default()
    };
    let settled = state.settled.get(state.selected).copied().unwrap_or(0);
    draw_statistics(frame, stats, settled, layout.statistics, state.show_all);
    let shortcuts = ping_shortcuts(state, layout.footer.width);
    draw_footer(frame, layout.footer, &shortcuts);
    state.notifications.draw(frame);
}

fn draw_targets(frame: &mut Frame, state: &PingState, area: Rect, grid: bool) {
    let selected = if state.show_all {
        None
    } else {
        selected_position(state)
    };
    let title = target_title(area.width, state.sort_mode);
    if grid {
        let count = state.display_order.len();
        let scroll = if state.show_all {
            targets::Scroll::default()
        } else {
            state.scroll
        };
        targets::Grid::new(
            area,
            targets::pane_rows(count),
            selected.and_then(|position| targets::locate(position, count)),
            &scroll,
        )
        .draw(frame, title, |pane, row, width| {
            let position = targets::global_index(pane, row, count)?;
            let &index = state.display_order.get(position)?;
            Some(Line::styled(
                truncate(&state.addresses[index], width),
                Style::default().fg(color(index)),
            ))
        });
        return;
    }
    let width = panel("").inner(area).width;
    let items = state.display_order.iter().map(|&index| {
        ListItem::new(truncate(&state.addresses[index], width))
            .style(Style::default().fg(color(index)))
    });
    let mut selection = ListState::default().with_selected(selected);
    frame.render_stateful_widget(
        List::new(items).block(panel(title)).highlight_style(
            Style::default()
                .add_modifier(Modifier::REVERSED)
                .add_modifier(Modifier::BOLD),
        ),
        area,
        &mut selection,
    );
    let inner = panel("").inner(area);
    targets::draw_scrollbar(
        frame,
        Rect::new(area.right().saturating_sub(2), inner.y, 1, inner.height),
        state.display_order.len(),
        selection.offset(),
    );
}

pub(super) fn hit_test_target(
    state: &PingState,
    area: Rect,
    column: u16,
    row: u16,
) -> Option<usize> {
    let layout = ping_layout(area, state);
    let selected = (!state.show_all)
        .then(|| selected_position(state))
        .flatten();
    if layout.portrait {
        let count = state.display_order.len();
        let scroll = if state.show_all {
            targets::Scroll::default()
        } else {
            state.scroll
        };
        let (pane, row) = targets::Grid::new(
            layout.targets,
            targets::pane_rows(count),
            selected.and_then(|position| targets::locate(position, count)),
            &scroll,
        )
        .hit_test(column, row)?;
        let position = targets::global_index(pane, row, count)?;
        return state.display_order.get(position).copied();
    }
    let inner = panel("Targets").inner(layout.targets);
    if column < inner.x || column >= inner.right() || row < inner.y || row >= inner.bottom() {
        return None;
    }
    let visible_height = usize::from(inner.height);
    if visible_height == 0 || state.addresses.is_empty() {
        return None;
    }
    let first_visible = selected.map_or(0, |index| (index + 1).saturating_sub(visible_height));
    let order_index = first_visible + usize::from(row - inner.y);
    state.display_order.get(order_index).copied()
}

pub(super) fn contains_targets(state: &PingState, area: Rect, column: u16, row: u16) -> bool {
    let targets = ping_layout(area, state).targets;
    targets.contains((column, row).into())
}

fn sample_count(plot_width: u16) -> u64 {
    (u64::from(plot_width) * BASE_SAMPLE_COUNT / u64::from(BASE_PLOT_WIDTH))
        .clamp(6, MAX_STORED_SAMPLES)
}

fn latency_sample_count(plot_width: u16, style: PingChartStyle) -> u64 {
    let count = match style {
        PingChartStyle::Braille => u64::from(plot_width),
        PingChartStyle::Line | PingChartStyle::Bar => u64::from(plot_width).div_ceil(2),
    };
    count.clamp(1, MAX_STORED_SAMPLES)
}

fn window(state: &PingState, count: u64, style: PingChartStyle) -> (u64, u64) {
    let latest = if state.show_all {
        state.latest.iter().copied().max().unwrap_or(0)
    } else if style != PingChartStyle::Line {
        state
            .samples
            .get(state.selected)
            .and_then(|samples| samples.last_key_value())
            .map_or(0, |(&sequence, _)| sequence)
    } else {
        state.latest.get(state.selected).copied().unwrap_or(0)
    };
    let first = latest.saturating_sub(count - 1).max(1);
    (first, first.saturating_add(count - 1))
}

fn visible_series(state: &PingState, (first, last): (u64, u64)) -> Series {
    state
        .samples
        .iter()
        .enumerate()
        .filter(|(index, _)| state.show_all || *index == state.selected)
        .map(|(index, samples)| {
            let mut segments = Vec::new();
            let mut segment = Vec::new();
            let mut previous = None;
            for (&sequence, &rtt) in samples.range(first..=last) {
                if (previous.is_some_and(|prev| sequence != prev + 1) || rtt.is_none())
                    && !segment.is_empty()
                {
                    segments.push(std::mem::take(&mut segment));
                }
                if let Some(rtt) = rtt {
                    segment.push((sequence as f64, rtt));
                }
                previous = Some(sequence);
            }
            if !segment.is_empty() {
                segments.push(segment);
            }
            (index, segments)
        })
        .collect()
}

fn y_bounds(series: &Series) -> [f64; 2] {
    let mut values = series
        .iter()
        .flat_map(|(_, segments)| segments.iter().flatten())
        .map(|point| point.1);
    let Some(first) = values.next() else {
        return [0.0, 10.0];
    };
    let (min, max) = values.fold((first, first), |(min, max), value| {
        (min.min(value), max.max(value))
    });
    [
        ((min / 10.0).floor() * 10.0 - 30.0).max(0.0),
        (max / 10.0).ceil() * 10.0 + 20.0,
    ]
}

fn x_ticks(first: u64, count: u64) -> impl Iterator<Item = u64> {
    let stride = (count / 6).max(1);
    (0..6)
        .map(move |index| index * stride)
        .take_while(move |offset| *offset < count)
        .map(move |offset| first + offset)
}

fn y_axis_ticks(bounds: [f64; 2], height: u16) -> Vec<(f64, u16)> {
    if height <= 1 {
        return Vec::new();
    }
    let max_row = height - 1;
    let row_step = max_row.div_ceil(6).max(2);
    (0..=max_row)
        .step_by(usize::from(row_step))
        .map(|offset| {
            let value =
                bounds[0] + f64::from(offset) / f64::from(max_row) * (bounds[1] - bounds[0]);
            (value, max_row - offset)
        })
        .collect()
}

fn y_axis_label(value: f64) -> String {
    format!("{value:.1}").trim_end_matches(".0").to_owned()
}

fn latency_column(slot: usize, plot_width: u16, style: PingChartStyle) -> u16 {
    let step = if style == PingChartStyle::Bar { 2 } else { 1 };
    let count = latency_sample_count(plot_width, style) as u16;
    let span = count.saturating_sub(1) * step + 1;
    plot_width.saturating_sub(span) / 2 + slot as u16 * step
}

fn bars_sliding(state: &PingState, first: u64, now: Instant) -> bool {
    first > 1
        && state.interval_secs >= 2.0 * PING_FRAME_INTERVAL.as_secs_f64()
        && state.bar_slide.is_some_and(|(index, started)| {
            index == state.selected && now.saturating_duration_since(started) < PING_FRAME_INTERVAL
        })
}

fn chart_plot(inner: Rect, label_width: u16, location_rows: u16) -> Rect {
    Rect::new(
        inner.x + label_width,
        inner.y + location_rows,
        inner.width.saturating_sub(label_width + 1),
        inner.height.saturating_sub(location_rows + 2),
    )
}

fn selected_location(state: &PingState) -> Option<&str> {
    if state.show_all {
        return None;
    }
    if state
        .target_refs
        .get(state.selected)
        .and_then(|target| target.address.parse().ok())
        .is_some_and(crate::geoip::is_internal_ip)
    {
        return Some("internal node");
    }
    match state.locations.get(state.selected) {
        Some(Some(location)) => Some(location),
        _ => Some("unknown location"),
    }
}

fn latency_color(rtt: f64, palette: [Color; 5]) -> Color {
    const STOPS: [(f64, usize); 5] = [(10.0, 0), (50.0, 1), (100.0, 2), (150.0, 3), (300.0, 4)];
    if rtt <= STOPS[0].0 {
        return palette[0];
    }
    for pair in STOPS.windows(2) {
        let (start, start_color) = pair[0];
        let (end, end_color) = pair[1];
        if rtt <= end {
            let amount = (rtt - start) / (end - start);
            return theme::mix_rgb(palette[start_color], palette[end_color], amount);
        }
    }
    palette[4]
}

fn latency_bar_glyph(units: usize, row: usize, rows: usize) -> Option<char> {
    const PARTIAL: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let full = units / 8;
    let remainder = units % 8;
    let from_bottom = rows.checked_sub(row + 1)?;
    if remainder == 0 {
        return (from_bottom < full).then(|| {
            if from_bottom + 1 == full {
                '█'
            } else {
                '▆'
            }
        });
    }
    if from_bottom < full {
        Some('▆')
    } else if from_bottom == full {
        Some(PARTIAL[remainder - 1])
    } else {
        None
    }
}

fn latency_row_rtt(row: usize, rows: usize, bounds: [f64; 2]) -> f64 {
    let fraction = (row as f64 + 0.5) / rows as f64;
    bounds[1] - fraction * (bounds[1] - bounds[0])
}

fn latency_bar_height(rtt: f64, bounds: [f64; 2], total_units: usize) -> usize {
    if total_units == 0 {
        return 0;
    }
    let value = rtt.clamp(bounds[0], bounds[1]);
    let fraction = (value - bounds[0]) / (bounds[1] - bounds[0]);
    (fraction * total_units as f64)
        .round()
        .clamp(1.0, total_units as f64) as usize
}

fn braille_bar_glyph(filled_rows: usize, sliding: bool) -> Option<char> {
    let glyphs = if sliding {
        ['⢀', '⢠', '⢰', '⢸']
    } else {
        ['⡀', '⡄', '⡆', '⡇']
    };
    glyphs.get(filled_rows.checked_sub(1)?).copied()
}

fn draw_latency_bars(
    buffer: &mut Buffer,
    plot: Rect,
    series: &Series,
    bounds: [f64; 2],
    first: u64,
    style: PingChartStyle,
    sliding: bool,
) {
    let columns = usize::from(plot.width);
    let rows = usize::from(plot.height);
    if columns == 0 || rows == 0 {
        return;
    }
    let mut heights = vec![None; columns];
    let bar_count = latency_sample_count(plot.width, style) as usize;
    let units_per_row = if style == PingChartStyle::Braille {
        4
    } else {
        8
    };
    for (_, segments) in series {
        for segment in segments {
            for &(sequence, rtt) in segment {
                let slot = (sequence - first as f64).round();
                if slot < 0.0 || slot >= bar_count as f64 {
                    continue;
                }
                let column = if sliding && style == PingChartStyle::Bar {
                    if slot as usize + 1 == bar_count {
                        columns - 1
                    } else {
                        usize::from(
                            latency_column(slot as usize, plot.width, style).saturating_sub(1),
                        )
                    }
                } else {
                    usize::from(latency_column(slot as usize, plot.width, style))
                };
                heights[column] = Some(latency_bar_height(rtt, bounds, rows * units_per_row));
            }
        }
    }
    let palette = theme().latency;
    for row in 0..rows {
        let color = latency_color(latency_row_rtt(row, rows, bounds), palette);
        for column in 0..columns {
            let Some(units) = heights[column] else {
                continue;
            };
            let glyph = if style == PingChartStyle::Braille {
                let from_bottom = rows - row - 1;
                braille_bar_glyph(units.saturating_sub(from_bottom * 4).min(4), sliding)
            } else {
                latency_bar_glyph(units, row, rows)
            };
            let Some(glyph) = glyph else { continue };
            let cell = &mut buffer[(plot.x + column as u16, plot.y + row as u16)];
            cell.set_char(glyph);
            cell.set_fg(color);
        }
    }
}

fn draw_builtin_latency_line(
    frame: &mut Frame,
    plot: Rect,
    series: &Series,
    bounds: [f64; 2],
    first: u64,
    last: u64,
) {
    let palette = theme().latency;
    let mut lines = Vec::new();
    for (_, segments) in series {
        for segment in segments {
            for pair in segment.windows(2) {
                let columns = (pair[1].0 - pair[0].0).abs() / (last - first) as f64
                    * (f64::from(plot.width) * 2.0 - 1.0);
                let rows = (pair[1].1 - pair[0].1).abs() / (bounds[1] - bounds[0])
                    * (f64::from(plot.height) * 4.0 - 1.0);
                let subdivisions = columns.max(rows).ceil().max(1.0) as usize;
                let point = |step: usize| {
                    let fraction = step as f64 / subdivisions as f64;
                    (
                        pair[0].0 + (pair[1].0 - pair[0].0) * fraction,
                        pair[0].1 + (pair[1].1 - pair[0].1) * fraction,
                    )
                };
                for step in 0..subdivisions {
                    lines.push([point(step), point(step + 1)]);
                }
            }
        }
    }
    let mut datasets: Vec<_> = lines
        .iter()
        .map(|line| {
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(latency_color((line[0].1 + line[1].1) / 2.0, palette)))
                .data(line)
        })
        .collect();
    for (_, segments) in series {
        for segment in segments {
            for point in segment {
                datasets.push(
                    Dataset::default()
                        .marker(Marker::Braille)
                        .graph_type(GraphType::Scatter)
                        .style(Style::default().fg(latency_color(point.1, palette)))
                        .data(std::slice::from_ref(point)),
                );
            }
        }
    }
    let background = theme().background.unwrap_or(Color::Reset);
    frame.render_widget(
        Chart::new(datasets)
            .x_axis(Axis::default().bounds([first as f64, last as f64]))
            .y_axis(Axis::default().bounds(bounds))
            .style(Style::default().bg(background))
            .legend_position(None),
        plot,
    );
}

fn draw_chart(frame: &mut Frame, state: &PingState, area: Rect, chart_style: PingChartStyle) {
    let block = panel("Latency (ms)");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let location =
        selected_location(state).filter(|_| area.height >= MIN_CHART_HEIGHT + CHART_LOCATION_ROWS);
    let location_rows = if location.is_some() {
        CHART_LOCATION_ROWS
    } else {
        0
    };
    let mut label_width = 4;
    let (plot, count, (first, last), series, bounds, ticks) = loop {
        let plot = chart_plot(inner, label_width, location_rows);
        if plot.width < 4 || plot.height < 2 {
            return;
        }
        let count = if state.show_all {
            sample_count(plot.width)
        } else {
            latency_sample_count(plot.width, chart_style)
        };
        let range = window(state, count, chart_style);
        let series = visible_series(state, range);
        let bounds = y_bounds(&series);
        let ticks = y_axis_ticks(bounds, plot.height);
        let required_width = ticks
            .iter()
            .map(|(value, _)| y_axis_label(*value).len() as u16 + 1)
            .max()
            .unwrap_or(4);
        if required_width <= label_width {
            break (plot, count, range, series, bounds, ticks);
        }
        label_width = required_width;
    };
    let sliding = !state.show_all
        && chart_style != PingChartStyle::Line
        && bars_sliding(state, first, Instant::now());
    if state.show_all {
        frame.render_widget(
            Canvas::default()
                .background_color(theme().background.unwrap_or(Color::Reset))
                .marker(Marker::Braille)
                .x_bounds([first as f64, last as f64])
                .y_bounds(bounds)
                .paint(|context| {
                    for (index, segments) in &series {
                        for segment in segments {
                            let points = pchip(
                                segment,
                                (usize::from(plot.width) * 2 / (count as usize - 1)).max(3),
                            );
                            if points.len() == 1 {
                                context.draw(&Points {
                                    coords: &points,
                                    color: color(*index),
                                });
                            }
                            for pair in points.windows(2) {
                                context.draw(&CanvasLine {
                                    x1: pair[0].0,
                                    y1: pair[0].1,
                                    x2: pair[1].0,
                                    y2: pair[1].1,
                                    color: color(*index),
                                });
                            }
                        }
                    }
                }),
            plot,
        );
    } else {
        match chart_style {
            PingChartStyle::Line => {
                draw_builtin_latency_line(frame, plot, &series, bounds, first, last);
            }
            PingChartStyle::Braille | PingChartStyle::Bar => {
                draw_latency_bars(
                    frame.buffer_mut(),
                    plot,
                    &series,
                    bounds,
                    first,
                    chart_style,
                    sliding,
                );
            }
        }
    }
    let buffer = frame.buffer_mut();
    let axis_style = Style::default().fg(theme().border);
    for row in plot.y..plot.bottom() {
        buffer.set_string(plot.x - 1, row, "│", axis_style);
    }
    for column in plot.x..plot.right() {
        buffer.set_string(column, plot.bottom(), "─", axis_style);
    }
    buffer.set_string(plot.x - 1, plot.bottom(), "└", axis_style);
    for (value, row) in ticks {
        let label = format!(
            "{:>width$}",
            y_axis_label(value),
            width = usize::from(label_width - 1)
        );
        buffer.set_string(
            inner.x,
            plot.y + row,
            label,
            Style::default().fg(theme().secondary),
        );
    }
    let mut occupied_until = plot.x;
    for sequence in x_ticks(first, count) {
        let offset = if !state.show_all && chart_style != PingChartStyle::Line {
            let slot = (sequence - first) as usize;
            if sliding && chart_style == PingChartStyle::Bar {
                if slot + 1 == count as usize {
                    plot.width - 1
                } else {
                    latency_column(slot, plot.width, chart_style).saturating_sub(1)
                }
            } else {
                latency_column(slot, plot.width, chart_style)
            }
        } else {
            ((sequence - first) as f64 / (count - 1) as f64
                * f64::from(plot.width.saturating_sub(1)))
            .round() as u16
        };
        let column = plot.x + offset;
        let label = sequence.to_string();
        if column >= occupied_until && column + label.len() as u16 <= inner.right() {
            buffer.set_string(
                column,
                plot.bottom() + 1,
                &label,
                Style::default().fg(theme().secondary),
            );
            occupied_until = column + label.len() as u16 + 1;
        }
    }
    if let Some(location) = location {
        location::draw(frame, location, area);
    }
}

// PCHIP slopes preserve extrema and monotonicity within each contiguous run.
fn pchip(points: &[(f64, f64)], subdivisions: usize) -> Vec<(f64, f64)> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let widths: Vec<_> = points.windows(2).map(|p| p[1].0 - p[0].0).collect();
    let slopes: Vec<_> = points
        .windows(2)
        .zip(&widths)
        .map(|(p, h)| (p[1].1 - p[0].1) / h)
        .collect();
    let mut derivatives = vec![0.0; points.len()];
    for index in 1..points.len() - 1 {
        let (left, right) = (slopes[index - 1], slopes[index]);
        if left * right > 0.0 {
            let w1 = 2.0 * widths[index] + widths[index - 1];
            let w2 = widths[index] + 2.0 * widths[index - 1];
            derivatives[index] = (w1 + w2) / (w1 / left + w2 / right);
        }
    }
    derivatives[0] = endpoint_slope(widths[0], widths[1], slopes[0], slopes[1]);
    let last = slopes.len() - 1;
    derivatives[last + 1] = endpoint_slope(
        widths[last],
        widths[last - 1],
        slopes[last],
        slopes[last - 1],
    );
    let subdivisions = subdivisions.max(1);
    let mut result = Vec::with_capacity(slopes.len() * subdivisions + 1);
    for index in 0..slopes.len() {
        for part in 0..subdivisions {
            let t = part as f64 / subdivisions as f64;
            let t2 = t * t;
            let t3 = t2 * t;
            let y = (2.0 * t3 - 3.0 * t2 + 1.0) * points[index].1
                + (t3 - 2.0 * t2 + t) * widths[index] * derivatives[index]
                + (-2.0 * t3 + 3.0 * t2) * points[index + 1].1
                + (t3 - t2) * widths[index] * derivatives[index + 1];
            result.push((points[index].0 + t * widths[index], y));
        }
    }
    result.push(*points.last().unwrap());
    result
}

fn endpoint_slope(h0: f64, h1: f64, d0: f64, d1: f64) -> f64 {
    let slope = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
    if slope * d0 <= 0.0 {
        0.0
    } else if d0 * d1 <= 0.0 && slope.abs() > 3.0 * d0.abs() {
        3.0 * d0
    } else {
        slope
    }
}

fn metric(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.3} ms"))
        .unwrap_or_else(|| "-".into())
}

fn target_title(width: u16, sort_mode: crate::cli::SortMode) -> &'static str {
    let (full, medium, compact) = match sort_mode {
        crate::cli::SortMode::Default => (
            "Targets (default order)",
            "Targets [DEFAULT]",
            "Sort: DEFAULT",
        ),
        crate::cli::SortMode::Loss => ("Targets (sort by loss)", "Targets [LOSS]", "Sort: LOSS"),
        crate::cli::SortMode::Avg => ("Targets (sort by avg)", "Targets [AVG]", "Sort: AVG"),
        crate::cli::SortMode::Mdev => ("Targets (sort by mdev)", "Targets [MDEV]", "Sort: MDEV"),
    };
    if u16::try_from(full.width() + 4).is_ok_and(|needed| width >= needed) {
        full
    } else if u16::try_from(medium.width() + 4).is_ok_and(|needed| width >= needed) {
        medium
    } else {
        compact
    }
}

fn fit_stat_value(value: &str, width: usize) -> String {
    if value.width() <= width {
        return value.to_string();
    }
    for suffix in [" ms", " %"] {
        let Some(number) = value
            .strip_suffix(suffix)
            .and_then(|number| number.parse::<f64>().ok())
        else {
            continue;
        };
        for decimals in (0..=3).rev() {
            let compact = format!("{number:.decimals$}{suffix}");
            if compact.width() <= width {
                return compact;
            }
        }
    }
    truncate(value, width as u16)
}

fn all_statistics(stats: &[TuiPingStats]) -> TuiPingStats {
    TuiPingStats {
        sent: stats.iter().map(|stats| stats.sent).sum(),
        received: stats.iter().map(|stats| stats.received).sum(),
        min_ms: stats
            .iter()
            .filter_map(|stats| stats.min_ms)
            .reduce(f64::min),
        max_ms: stats
            .iter()
            .filter_map(|stats| stats.max_ms)
            .reduce(f64::max),
        ..Default::default()
    }
}

fn loss_percent(received: u64, settled: u64) -> f64 {
    if settled == 0 {
        0.0
    } else {
        settled.saturating_sub(received) as f64 * 100.0 / settled as f64
    }
}

pub(super) fn statistics_rows(width: u16, show_all: bool) -> u16 {
    let panel_count = if show_all { 2 } else { 4 };
    if panel_count <= 2 || width >= STAT_MIN_PANEL_WIDTH * panel_count {
        1
    } else {
        2
    }
}

pub(super) fn draw_statistics(
    frame: &mut Frame,
    stats: TuiPingStats,
    settled: u64,
    area: Rect,
    show_all: bool,
) {
    let loss = loss_percent(stats.received, settled);
    let panels = [
        StatPanel {
            title: "Packets",
            top: ("send", stats.sent.to_string()),
            bottom: ("recv", stats.received.to_string()),
            color: theme().success,
        },
        StatPanel {
            title: "Rtt",
            top: ("max", metric(stats.max_ms)),
            bottom: ("min", metric(stats.min_ms)),
            color: theme().primary,
        },
        StatPanel {
            title: "Stat",
            top: ("avg", metric(stats.avg_ms)),
            bottom: ("loss", format!("{loss:.1} %")),
            color: theme().warning,
        },
        StatPanel {
            title: "Wave",
            top: ("jitter", metric(stats.jitter_ms)),
            bottom: ("mdev", metric(stats.mdev_ms)),
            color: theme().wave,
        },
    ];
    let panels = if show_all { &panels[..2] } else { &panels[..] };
    let rows = if show_all {
        1
    } else {
        (area.height / STAT_PANEL_HEIGHT).clamp(1, 2)
    };
    let row_areas = if rows == 1 {
        vec![area]
    } else {
        Layout::vertical([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
            .split(area)
            .to_vec()
    };
    let panels_per_row = panels.len().div_ceil(rows as usize);
    for (row_index, row) in row_areas.iter().enumerate() {
        let first = row_index * panels_per_row;
        if first >= panels.len() {
            break;
        }
        let row_panels = &panels[first..(first + panels_per_row).min(panels.len())];
        let columns = Layout::horizontal(vec![
            Constraint::Ratio(1, row_panels.len() as u32);
            row_panels.len()
        ])
        .split(*row);
        for (stat_panel, column) in row_panels.iter().zip(columns.iter()) {
            draw_stat_panel(frame, stat_panel, *column);
        }
    }
}

fn draw_stat_panel(frame: &mut Frame, stat_panel: &StatPanel, area: Rect) {
    let block = panel(stat_panel.title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let top = &stat_panel.top;
    let bottom = &stat_panel.bottom;
    let label_width = top.0.width().max(bottom.0.width());
    let value_width = top.1.width().max(bottom.1.width());
    let group_width = label_width + 1 + value_width;
    let box_width = group_width.min(usize::from(inner.width));
    let group_area = Rect::new(
        inner.x + (inner.width / 2).saturating_sub((box_width / 2) as u16),
        inner.y,
        box_width as u16,
        2.min(inner.height),
    );
    let lines = [top, bottom].map(|(label, value)| {
        let value_width = if group_width <= box_width {
            value_width
        } else {
            box_width.saturating_sub(label.width() + 1)
        };
        let value = fit_stat_value(value, value_width);
        let gap = box_width.saturating_sub(label.width() + value.width());
        Line::from(vec![
            Span::styled(*label, Style::default().fg(theme().secondary)),
            Span::raw(" ".repeat(gap)),
            Span::styled(
                value,
                Style::default()
                    .fg(stat_panel.color)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    });
    frame.render_widget(Paragraph::new(lines.to_vec()), group_area);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_text(buffer: &ratatui::buffer::Buffer, text: &str) -> Option<(u16, u16)> {
        let width = text.chars().count();
        (0..buffer.area.height).find_map(|row| {
            let cells: Vec<&str> = (0..buffer.area.width)
                .map(|column| buffer[(column, row)].symbol())
                .collect();
            cells
                .windows(width)
                .position(|window| window.concat() == text)
                .map(|column| (column as u16, row))
        })
    }

    fn state() -> PingState {
        let mut state = PingState::default();
        update_ping(
            &mut state,
            TuiEvent::PingSetup {
                target: "example.com".into(),
                protocol: "ICMP".into(),
                addresses: vec![
                    "example.com (1.2.3.4)".into(),
                    "example.com (1.2.3.5)".into(),
                ],
                interval_secs: 1.0,
                sort_mode: crate::cli::SortMode::Default,
                locations: vec![
                    Some("Guangzhou, Guangdong, China".into()),
                    Some("Shanghai, Shanghai, China".into()),
                ],
                target_refs: vec![
                    TuiTargetRef {
                        target: "example.com".into(),
                        host: "example.com".into(),
                        address: "1.2.3.4".into(),
                    },
                    TuiTargetRef {
                        target: "example.com".into(),
                        host: "example.com".into(),
                        address: "1.2.3.5".into(),
                    },
                ],
            },
        );
        state
    }

    #[test]
    fn rolling_window_out_of_order_and_shared_axes() {
        let mut state = state();
        for sequence in (1..=41).rev() {
            record_sample(&mut state, 0, sequence, Some(sequence as f64));
        }
        record_sample(&mut state, 1, 20, Some(19.0));
        assert_eq!(state.samples[0].len(), 41);
        assert_eq!(window(&state, 30, PingChartStyle::Line), (12, 41));
        assert_eq!(
            x_ticks(12, 30).collect::<Vec<_>>(),
            vec![12, 17, 22, 27, 32, 37]
        );
        assert_eq!(
            y_bounds(&visible_series(
                &state,
                window(&state, 30, PingChartStyle::Line)
            )),
            [0.0, 70.0]
        );
        state.show_all = false;
        state.selected = 1;
        assert_eq!(window(&state, 30, PingChartStyle::Line), (1, 30));
        assert_eq!(
            y_bounds(&visible_series(
                &state,
                window(&state, 30, PingChartStyle::Line)
            )),
            [0.0, 40.0]
        );
    }

    #[test]
    fn y_axis_labels_use_equal_visual_spacing() {
        for bounds in [[0.0, 50.0], [0.0, 100.0], [140.0, 260.0], [0.0, 600.0]] {
            for height in 2..=40 {
                let ticks = y_axis_ticks(bounds, height);
                assert_eq!(ticks[0], (bounds[0], height - 1));
                let row_step = (height - 1).div_ceil(6).max(2);
                for pair in ticks.windows(2) {
                    assert_eq!(pair[0].1 - pair[1].1, row_step);
                }
                for (value, row) in ticks {
                    let expected_row =
                        (bounds[1] - value) / (bounds[1] - bounds[0]) * f64::from(height - 1);
                    assert!((expected_row - f64::from(row)).abs() < 1e-10);
                    let label_value: f64 = y_axis_label(value).parse().unwrap();
                    assert!((label_value - value).abs() <= 0.05 + 1e-10);
                }
            }
        }
        assert!(y_axis_ticks([0.0, 10.0], 0).is_empty());
        assert!(y_axis_ticks([0.0, 10.0], 1).is_empty());
    }

    #[test]
    fn wider_plot_displays_more_history_at_the_same_sample_density() {
        assert_eq!(sample_count(BASE_PLOT_WIDTH), BASE_SAMPLE_COUNT);
        assert!(sample_count(BASE_PLOT_WIDTH * 2) > BASE_SAMPLE_COUNT);
        assert!(sample_count(BASE_PLOT_WIDTH / 2) < BASE_SAMPLE_COUNT);
        let mut state = state();
        for sequence in 1..=120 {
            record_sample(&mut state, 0, sequence, Some(sequence as f64));
        }
        assert_eq!(
            window(
                &state,
                sample_count(BASE_PLOT_WIDTH * 2),
                PingChartStyle::Line
            ),
            (61, 120)
        );
    }

    #[test]
    fn plot_fills_available_space_and_history_depends_on_width() {
        let state = state();
        let standard = ping_layout(Rect::new(0, 0, 120, 30), &state);
        let inner = panel("Latency (ms)").inner(standard.chart);
        assert_eq!(sample_count(chart_plot(inner, 4, 0).width), 30);
        for location_rows in [0, 2] {
            let short = chart_plot(Rect::new(2, 4, 76, 18), 4, location_rows);
            let tall = chart_plot(Rect::new(2, 4, 76, 90), 4, location_rows);
            assert_eq!(short.width, tall.width);
            assert_eq!(sample_count(short.width), sample_count(tall.width));
            assert_eq!((tall.x, tall.y), (6, 4 + location_rows));
            assert_eq!(tall.right(), 77);
            assert_eq!(tall.bottom(), 92);
        }
        assert_eq!(sample_count(u16::MAX), MAX_STORED_SAMPLES);
    }

    #[test]
    fn vertical_layout_uses_the_horizontal_chart_aspect() {
        let mut state = state();
        state.show_all = false;
        let horizontal = ping_layout(Rect::new(0, 0, 80, 43), &state);
        assert!(!horizontal.portrait);
        assert_eq!(horizontal.chart.height * 2, horizontal.chart.width);
        assert_eq!(horizontal.chart.right(), horizontal.targets.x);

        let vertical = ping_layout(Rect::new(0, 0, 80, 44), &state);
        assert!(vertical.portrait);
        assert_eq!(vertical.targets.y, vertical.header.bottom());
        assert_eq!(vertical.targets.bottom(), vertical.chart.y);
    }

    #[test]
    fn minimum_terminal_keeps_the_plot_and_targets_visible() {
        let mut state = state();
        state.show_all = false;
        state.addresses = (0..12).map(|index| format!("host-{index}")).collect();
        state.display_order = (0..state.addresses.len()).collect();
        let area = Rect::new(0, 0, MIN_TERMINAL_WIDTH, MIN_TERMINAL_HEIGHT);
        let layout = ping_layout(area, &state);
        let plot = chart_plot(panel("Latency (ms)").inner(layout.chart), 4, 0);
        assert!(layout.portrait);
        assert!(layout.targets.height >= 3);
        assert!(plot.height >= 2);
    }

    #[test]
    fn portrait_targets_align_with_statistics_and_follow_selection() {
        let mut state = state();
        state.addresses = (0..6).map(|index| format!("host-{index}")).collect();
        state.display_order = vec![5, 4, 3, 2, 1, 0];
        let area = Rect::new(0, 0, 81, 68);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        for show_all in [true, false] {
            state.show_all = show_all;
            state.selected = 0;
            terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
            let layout = ping_layout(area, &state);
            let buffer = terminal.backend().buffer();
            let titles = ["Packets", "Rtt"].map(|title| find_text(buffer, title).unwrap());
            let first = "host-5";
            let second = "host-2";
            for (label, (stat_x, _)) in [first, second].into_iter().zip(titles) {
                let (x, y) = find_text(buffer, label).unwrap();
                assert_eq!(x, stat_x);
                assert_eq!(y, layout.targets.y + 1);
            }
            assert_eq!(layout.targets.y, layout.header.bottom());
            assert_eq!(layout.targets.bottom(), layout.chart.y);
            assert_eq!(layout.chart.width, area.width);
            assert_eq!(layout.chart.bottom(), layout.statistics.y);
            assert_eq!(layout.statistics.bottom(), layout.footer.y);
            assert_eq!(layout.targets.height, 5);
            let selected = if show_all { "host-2" } else { "host-0" };
            let (x, y) = find_text(buffer, selected).unwrap();
            assert_eq!(
                hit_test_target(&state, area, x, y),
                Some(if show_all { 2 } else { 0 })
            );
            assert_eq!(
                buffer[(x, y)].modifier.contains(Modifier::REVERSED),
                !show_all
            );
            assert_eq!(find_text(buffer, "Stat").is_some(), !show_all);
            if !show_all {
                assert_eq!(
                    find_text(buffer, "Wave").unwrap().1,
                    titles[1].1 + STAT_PANEL_HEIGHT
                );
            }
        }
    }

    #[test]
    fn portrait_target_height_scales_with_count() {
        for (count, height) in [(0, 3), (1, 3), (2, 3), (3, 4), (12, 8), (13, 8)] {
            assert_eq!(targets::height(count), height);
        }
        assert_eq!(targets::pane_rows(5), [3, 2]);
        assert_eq!(targets::pane_rows(16), [8, 8]);
    }

    #[test]
    fn portrait_target_panes_scroll_independently() {
        let mut state = state();
        state.addresses = (0..14).map(|index| format!("host-{index}")).collect();
        state.display_order = (0..14).collect();
        state.show_all = false;
        let area = Rect::new(0, 0, 76, 59);
        let layout = ping_layout(area, &state);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        let target_area = panel("Targets").inner(layout.targets);
        let row_text = |terminal: &Terminal<ratatui::backend::TestBackend>, row: u16| {
            (target_area.x..target_area.right())
                .map(|column| terminal.backend().buffer()[(column, row)].symbol())
                .collect::<String>()
        };

        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let first_row = row_text(&terminal, target_area.y);
        assert!(first_row.contains("host-0"));
        assert!(first_row.contains("host-7"));

        for _ in 0..6 {
            update_ping(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 6);
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let first_row = row_text(&terminal, target_area.y);
        assert!(first_row.contains("host-1"));
        assert!(first_row.contains("host-7"));

        update_ping(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 7);
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let first_row = row_text(&terminal, target_area.y);
        assert!(first_row.contains("host-1"));
        assert!(first_row.contains("host-7"));

        for _ in 0..6 {
            update_ping(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 13);
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let first_row = row_text(&terminal, target_area.y);
        assert!(first_row.contains("host-1"));
        assert!(first_row.contains("host-8"));
    }

    #[test]
    fn latency_spike_is_drawn_and_axis_follows_the_history_window() {
        let mut state = state();
        for sequence in 1..=29 {
            record_sample(&mut state, 0, sequence, Some(30.0));
        }
        record_sample(&mut state, 0, 30, Some(500.0));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 100)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let layout = ping_layout(Rect::new(0, 0, 80, 100), &state);
        let buffer = terminal.backend().buffer();
        let inner = panel("Latency (ms)").inner(layout.chart);
        let (axis_x, axis_y) = find_text(buffer, "└").unwrap();
        let plot = chart_plot(inner, axis_x + 1 - inner.x, 0);
        assert_eq!(plot.bottom(), axis_y);
        let bounds = y_bounds(&visible_series(
            &state,
            window(&state, sample_count(plot.width), PingChartStyle::Line),
        ));
        for (value, row) in y_axis_ticks(bounds, plot.height) {
            let label = y_axis_label(value);
            let column = axis_x - label.len() as u16;
            for (offset, character) in label.chars().enumerate() {
                assert_eq!(
                    buffer[(column + offset as u16, plot.y + row)].symbol(),
                    character.to_string()
                );
            }
        }
        assert!((plot.y..plot.y + 4).any(|row| {
            (plot.x..plot.right())
                .any(|x| buffer[(x, row)].fg == color(0) && buffer[(x, row)].symbol() != " ")
        }));

        for sequence in 31..=60 {
            record_sample(&mut state, 0, sequence, Some(30.0));
        }
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        assert!(find_text(buffer, "500").is_none());
        assert!((plot.y..plot.y + 4).all(|row| {
            (plot.x..plot.right()).all(|column| {
                buffer[(column, row)].fg != color(0) || buffer[(column, row)].symbol() == " "
            })
        }));
    }

    #[test]
    fn missing_and_timeout_sequences_break_curves() {
        let mut state = state();
        for (sequence, rtt) in [(1, Some(1.0)), (2, None), (3, Some(3.0)), (5, Some(5.0))] {
            record_sample(&mut state, 0, sequence, rtt);
        }
        let series = visible_series(&state, window(&state, 30, PingChartStyle::Line));
        assert_eq!(series[0].1.len(), 3);
        assert!(series[0].1.iter().all(|segment| segment.len() == 1));
        assert_eq!(
            y_bounds(&visible_series(&PingState::default(), (1, 30))),
            [0.0, 10.0]
        );
    }

    #[test]
    fn latency_colors_anchor_and_interpolate_rtt() {
        let palette = theme().latency;
        for (rtt, expected) in [
            (0.0, palette[0]),
            (10.0, palette[0]),
            (50.0, palette[1]),
            (100.0, palette[2]),
            (150.0, palette[3]),
            (300.0, palette[4]),
            (1000.0, palette[4]),
        ] {
            assert_eq!(latency_color(rtt, palette), expected, "rtt {rtt}");
        }
        for (rtt, start, end) in [
            (30.0, palette[0], palette[1]),
            (75.0, palette[1], palette[2]),
            (125.0, palette[2], palette[3]),
            (225.0, palette[3], palette[4]),
        ] {
            let expected = theme::mix_rgb(start, end, 0.5);
            assert_eq!(latency_color(rtt, palette), expected, "rtt {rtt}");
            assert_ne!(expected, start);
            assert_ne!(expected, end);
        }
        assert_ne!(latency_color(49.0, palette), palette[1]);
        assert_ne!(latency_color(51.0, palette), palette[1]);
    }

    #[test]
    fn latency_bars_leave_missing_samples_empty() {
        let plot = Rect::new(10, 10, 4, 1);
        let mut buffer = Buffer::empty(plot);
        let series = vec![(0, vec![vec![(2.0, 100.0)]])];
        draw_latency_bars(
            &mut buffer,
            plot,
            &series,
            [0.0, 100.0],
            1,
            PingChartStyle::Bar,
            false,
        );
        assert_eq!(buffer[(plot.x, plot.y)].symbol(), " ");
        assert_eq!(buffer[(plot.x + 2, plot.y)].symbol(), "█");
        assert_eq!(buffer[(plot.x + 3, plot.y)].symbol(), " ");
    }

    #[test]
    fn latency_bars_show_low_rtt_replies_and_leave_gaps_empty() {
        let plot = Rect::new(10, 10, 8, 12);
        let series = vec![(0, vec![vec![(1.0, 0.0), (2.0, 0.1)], vec![(4.0, 0.05)]])];
        for style in [PingChartStyle::Braille, PingChartStyle::Bar] {
            let mut buffer = Buffer::empty(plot);
            draw_latency_bars(&mut buffer, plot, &series, [0.0, 30.0], 1, style, false);
            let expected = if style == PingChartStyle::Braille {
                "\u{2840}"
            } else {
                "▁"
            };
            for slot in 0..4 {
                let column = plot.x + latency_column(slot, plot.width, style);
                assert_eq!(
                    buffer[(column, plot.bottom() - 1)].symbol(),
                    if slot == 2 { " " } else { expected }
                );
            }
        }
        assert_eq!(latency_bar_height(0.1, [0.0, 30.0], 0), 0);
    }

    #[test]
    fn latency_bars_and_ticks_share_columns_at_even_and_odd_widths() {
        let mut state = state();
        state.show_all = false;
        for sequence in 1..=80 {
            record_sample(&mut state, 0, sequence, Some(100.0));
        }
        for width in 70..=85 {
            for style in [PingChartStyle::Braille, PingChartStyle::Bar] {
                let mut terminal =
                    Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
                terminal
                    .draw(|frame| draw_chart(frame, &state, frame.area(), style))
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let (axis_x, axis_y) = find_text(buffer, "└").unwrap();
                let inner = panel("Latency (ms)").inner(buffer.area);
                let plot = chart_plot(inner, axis_x + 1 - inner.x, 2);
                let count = latency_sample_count(plot.width, style);
                let (first, _) = window(&state, count, style);
                for sequence in x_ticks(first, count) {
                    let column =
                        plot.x + latency_column((sequence - first) as usize, plot.width, style);
                    assert_ne!(buffer[(column, axis_y - 1)].symbol(), " ");
                    for (offset, character) in sequence.to_string().chars().enumerate() {
                        assert_eq!(
                            buffer[(column + offset as u16, axis_y + 1)].symbol(),
                            character.to_string()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn latency_bars_clip_samples_and_handle_small_areas() {
        for style in [PingChartStyle::Braille, PingChartStyle::Bar] {
            for (width, height) in [(0, 0), (1, 0), (0, 1), (1, 1), (2, 2)] {
                let plot = Rect::new(0, 0, width, height);
                let mut buffer = Buffer::empty(plot);
                let series = vec![(0, vec![vec![(0.0, 100.0), (1.0, 100.0), (100.0, 100.0)]])];
                draw_latency_bars(&mut buffer, plot, &series, [0.0, 100.0], 1, style, false);
                if width > 0 && height > 0 {
                    assert_ne!(buffer[(0, height - 1)].symbol(), " ");
                }
            }
        }
        for count in 1..=6 {
            assert!(x_ticks(10, count).all(|sequence| sequence < 10 + count));
        }
    }

    #[test]
    fn latency_bars_render_block_cells_with_row_gradients() {
        let plot = Rect::new(10, 10, 4, 4);
        let mut buffer = Buffer::empty(plot);
        let series = vec![(0, vec![vec![(2.0, 50.0)]])];
        let bounds = [0.0, 100.0];
        draw_latency_bars(
            &mut buffer,
            plot,
            &series,
            bounds,
            1,
            PingChartStyle::Bar,
            false,
        );
        for row in 0..4 {
            assert_eq!(buffer[(plot.x, plot.y + row)].symbol(), " ");
            let symbol = buffer[(plot.x + 2, plot.y + row)].symbol();
            assert_eq!(
                symbol,
                match row {
                    0 | 1 => " ",
                    2 => "█",
                    _ => "▆",
                }
            );
            if row >= 2 {
                let rtt = latency_row_rtt(usize::from(row), 4, bounds);
                assert_eq!(
                    buffer[(plot.x + 2, plot.y + row)].fg,
                    latency_color(rtt, theme().latency)
                );
            }
        }
    }

    #[test]
    fn latency_bar_tops_use_scaled_eighth_remainders() {
        assert_eq!(latency_bar_height(3.125, [0.0, 100.0], 32), 1);
        assert_eq!(latency_bar_height(21.875, [0.0, 100.0], 32), 7);
        assert_eq!(latency_bar_height(25.0, [0.0, 100.0], 32), 8);
        assert_eq!(latency_bar_height(28.125, [0.0, 100.0], 32), 9);
        assert_eq!(latency_bar_glyph(1, 3, 4), Some('▁'));
        assert_eq!(latency_bar_glyph(7, 3, 4), Some('▇'));
        assert_eq!(latency_bar_glyph(8, 3, 4), Some('█'));
        assert_eq!(latency_bar_glyph(9, 3, 4), Some('▆'));
        assert_eq!(latency_bar_glyph(9, 2, 4), Some('▁'));
    }

    #[test]
    fn latency_bars_keep_even_horizontal_spacing() {
        let plot = Rect::new(10, 10, 9, 1);
        let mut buffer = Buffer::empty(plot);
        let series = vec![(
            0,
            vec![(1..=5).map(|sequence| (sequence as f64, 100.0)).collect()],
        )];
        draw_latency_bars(
            &mut buffer,
            plot,
            &series,
            [0.0, 100.0],
            1,
            PingChartStyle::Bar,
            false,
        );
        for column in 0..9 {
            let expected = if column % 2 == 0 { "█" } else { " " };
            assert_eq!(
                buffer[(plot.x + column, plot.y)].symbol(),
                expected,
                "column {column}"
            );
        }
    }

    #[test]
    fn braille_bars_use_one_dot_column_and_adjacent_cells() {
        let plot = Rect::new(10, 10, 9, 1);
        let mut buffer = Buffer::empty(plot);
        let series = vec![(
            0,
            vec![(1..=9).map(|sequence| (sequence as f64, 100.0)).collect()],
        )];
        draw_latency_bars(
            &mut buffer,
            plot,
            &series,
            [0.0, 100.0],
            1,
            PingChartStyle::Braille,
            false,
        );
        for column in 0..9 {
            assert_eq!(
                buffer[(plot.x + column, plot.y)].symbol(),
                "\u{2847}",
                "column {column}"
            );
        }
    }

    #[test]
    fn bars_slide_one_cell_before_settling_at_their_final_columns() {
        let plot = Rect::new(10, 10, 9, 1);
        let series = vec![(
            0,
            vec![(1..=5).map(|sequence| (sequence as f64, 100.0)).collect()],
        )];
        let mut buffer = Buffer::empty(plot);
        draw_latency_bars(
            &mut buffer,
            plot,
            &series,
            [0.0, 100.0],
            1,
            PingChartStyle::Bar,
            true,
        );
        for column in 0..9 {
            let expected = if [0, 1, 3, 5, 8].contains(&column) {
                "█"
            } else {
                " "
            };
            assert_eq!(buffer[(plot.x + column, plot.y)].symbol(), expected);
        }
        let mut buffer = Buffer::empty(plot);
        draw_latency_bars(
            &mut buffer,
            plot,
            &series,
            [0.0, 100.0],
            1,
            PingChartStyle::Bar,
            false,
        );
        for column in 0..9 {
            let expected = if column % 2 == 0 { "█" } else { " " };
            assert_eq!(buffer[(plot.x + column, plot.y)].symbol(), expected);
        }
    }

    #[test]
    fn braille_bar_tops_use_scaled_dot_rows() {
        assert_eq!(latency_bar_height(6.25, [0.0, 100.0], 16), 1);
        assert_eq!(latency_bar_height(12.5, [0.0, 100.0], 16), 2);
        assert_eq!(latency_bar_height(18.75, [0.0, 100.0], 16), 3);
        assert_eq!(latency_bar_height(25.0, [0.0, 100.0], 16), 4);
        assert_eq!(braille_bar_glyph(0, false), None);
        assert_eq!(braille_bar_glyph(1, false), Some('⡀'));
        assert_eq!(braille_bar_glyph(2, false), Some('⡄'));
        assert_eq!(braille_bar_glyph(3, false), Some('⡆'));
        assert_eq!(braille_bar_glyph(4, false), Some('⡇'));
        assert_eq!(braille_bar_glyph(1, true), Some('⢀'));
    }

    #[test]
    fn selected_target_dispatches_configured_chart_style() {
        let mut state = state();
        state.show_all = false;
        record_sample(&mut state, 0, 1, Some(300.0));
        for (style, expected) in [
            (PingChartStyle::Braille, "\u{2847}"),
            (PingChartStyle::Bar, "▆"),
        ] {
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 100)).unwrap();
            terminal
                .draw(|frame| draw_ping_with_style(frame, &state, style))
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert!(
                buffer
                    .content()
                    .iter()
                    .any(|cell| cell.symbol() == expected),
                "{style:?}"
            );
        }
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 100)).unwrap();
        terminal
            .draw(|frame| draw_ping_with_style(frame, &state, PingChartStyle::Line))
            .unwrap();
        assert!(
            !terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .any(|cell| cell.symbol() == "▆")
        );
    }

    #[test]
    fn all_targets_render_identically_for_every_configured_chart_style() {
        let mut state = state();
        for sequence in 1..=40 {
            record_sample(&mut state, 0, sequence, Some(20.0 + sequence as f64));
            record_sample(&mut state, 1, sequence, Some(100.0 - sequence as f64));
        }
        let mut expected = None;
        for style in [
            PingChartStyle::Line,
            PingChartStyle::Braille,
            PingChartStyle::Bar,
        ] {
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
            terminal
                .draw(|frame| draw_chart(frame, &state, frame.area(), style))
                .unwrap();
            let buffer = terminal.backend().buffer();
            if let Some(expected) = &expected {
                assert_eq!(buffer, expected);
            } else {
                expected = Some(buffer.clone());
            }
        }
    }

    #[test]
    fn selected_target_uses_rtt_gradient_line() {
        let mut state = state();
        state.show_all = false;
        for sequence in 1..=29 {
            record_sample(&mut state, 0, sequence, Some(5.0));
        }
        record_sample(&mut state, 0, 30, Some(350.0));
        record_sample(&mut state, 0, 31, Some(5.0));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 100)).unwrap();
        terminal
            .draw(|frame| draw_ping_with_style(frame, &state, PingChartStyle::Line))
            .unwrap();
        let layout = ping_layout(Rect::new(0, 0, 80, 100), &state);
        let plot = chart_plot(panel("Latency (ms)").inner(layout.chart), 4, 2);
        let palette = theme().latency;
        let buffer = terminal.backend().buffer();
        assert!((plot.y..plot.bottom()).any(|row| {
            (plot.x..plot.right()).any(|column| {
                buffer[(column, row)].fg == palette[4] && buffer[(column, row)].symbol() != " "
            })
        }));
        assert!((plot.y..plot.bottom()).any(|row| {
            (plot.x..plot.right()).any(|column| {
                buffer[(column, row)].fg == palette[0] && buffer[(column, row)].symbol() != " "
            })
        }));
    }

    #[test]
    fn latency_line_colors_interpolate_between_samples_and_preserve_endpoints() {
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(21, 40)).unwrap();
        let series = vec![(0, vec![vec![(1.0, 5.0), (2.0, 350.0), (3.0, 5.0)]])];
        terminal
            .draw(|frame| {
                draw_builtin_latency_line(frame, frame.area(), &series, [0.0, 370.0], 1, 3)
            })
            .unwrap();
        let palette = theme().latency;
        let cells: Vec<_> = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .filter(|cell| cell.symbol() != " ")
            .collect();
        assert!(cells.iter().any(|cell| cell.fg == palette[0]));
        assert!(cells.iter().any(|cell| cell.fg == palette[4]));
        let colors: std::collections::HashSet<_> = cells.iter().map(|cell| cell.fg).collect();
        assert!(colors.len() > palette.len());
        for row in 0..10 {
            for column in 0..21 {
                let cell = &terminal.backend().buffer()[(column, row)];
                if cell.symbol() != " " {
                    assert_ne!(cell.fg, palette[0]);
                }
            }
        }
    }

    #[test]
    fn latency_line_keeps_missing_samples_disconnected() {
        let mut state = state();
        state.show_all = false;
        record_sample(&mut state, 0, 1, Some(10.0));
        record_sample(&mut state, 0, 2, None);
        record_sample(&mut state, 0, 3, Some(10.0));
        let series = visible_series(&state, (1, 3));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(9, 10)).unwrap();
        terminal
            .draw(|frame| {
                draw_builtin_latency_line(frame, frame.area(), &series, [0.0, 30.0], 1, 3)
            })
            .unwrap();
        assert!((0..10).all(|row| terminal.backend().buffer()[(4, row)].symbol() == " "));
        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .any(|cell| cell.symbol() != " ")
        );
    }

    #[test]
    fn pchip_preserves_points_and_never_overshoots() {
        for values in [
            [1.0, 10.0, 2.0, 2.0],
            [10.0, 2.0, 1.0, 0.0],
            [0.0, 1.0, 1.0, 20.0],
        ] {
            let points: Vec<_> = values
                .iter()
                .enumerate()
                .map(|(i, y)| (i as f64, *y))
                .collect();
            let curve = pchip(&points, 16);
            assert_eq!(curve.first(), points.first());
            assert_eq!(curve.last(), points.last());
            for (x, y) in curve {
                let i = (x.floor() as usize).min(2);
                assert!(
                    y >= values[i].min(values[i + 1]) - 1e-10
                        && y <= values[i].max(values[i + 1]) + 1e-10
                );
            }
            assert_eq!(pchip(&points[..1], 10), points[..1]);
            assert_eq!(pchip(&points[..2], 10), points[..2]);
        }
    }

    #[test]
    fn statistics_snapshot_survives_a_late_reply_outside_window() {
        let mut state = state();
        record_sample(&mut state, 0, MAX_STORED_SAMPLES + 100, Some(50.0));
        update_ping(
            &mut state,
            TuiEvent::PingProbe {
                index: 0,
                sequence: 1,
                rtt_ms: Some(10.0),
                stats: TuiPingStats {
                    sent: 100,
                    received: 100,
                    avg_ms: Some(30.0),
                    last_ms: Some(50.0),
                    ..Default::default()
                },
            },
        );
        assert!(!state.samples[0].contains_key(&1));
        assert_eq!(state.stats[0].received, 100);
        assert_eq!(state.stats[0].last_ms, Some(50.0));
    }

    #[test]
    fn loss_changes_only_when_a_probe_settles() {
        let mut state = state();
        let stats = |sent, received| TuiPingStats {
            sent,
            received,
            ..Default::default()
        };

        update_ping(
            &mut state,
            TuiEvent::PingSent {
                index: 0,
                sequence: 1,
                stats: stats(1, 0),
            },
        );
        assert_eq!(state.settled[0], 0);
        assert_eq!(loss_percent(state.stats[0].received, state.settled[0]), 0.0);

        update_ping(
            &mut state,
            TuiEvent::PingProbe {
                index: 0,
                sequence: 1,
                rtt_ms: None,
                stats: stats(1, 0),
            },
        );
        assert_eq!(state.settled[0], 1);
        assert_eq!(
            loss_percent(state.stats[0].received, state.settled[0]),
            100.0
        );

        update_ping(
            &mut state,
            TuiEvent::PingSent {
                index: 0,
                sequence: 2,
                stats: stats(2, 0),
            },
        );
        assert_eq!(state.settled[0], 1);
        assert_eq!(
            loss_percent(state.stats[0].received, state.settled[0]),
            100.0
        );

        update_ping(
            &mut state,
            TuiEvent::PingProbe {
                index: 0,
                sequence: 2,
                rtt_ms: Some(20.0),
                stats: stats(2, 1),
            },
        );
        assert_eq!(state.settled[0], 2);
        assert_eq!(
            loss_percent(state.stats[0].received, state.settled[0]),
            50.0
        );
    }

    #[test]
    fn selection_switches_between_all_and_addresses() {
        let mut state = state();
        assert!(state.show_all);
        update_ping(&mut state, TuiEvent::Navigate(1));
        assert!(!state.show_all);
        assert_eq!(state.selected, 0);
        update_ping(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 1);
        update_ping(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 0);
        update_ping(&mut state, TuiEvent::Navigate(-1));
        assert_eq!(state.selected, 1);
        update_ping(&mut state, TuiEvent::ToggleAll);
        assert!(state.show_all);
        update_ping(&mut state, TuiEvent::ToggleAll);
        assert!(!state.show_all);
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn each_sort_mode_uses_its_own_precedence() {
        let mut state = state();
        state.addresses = ["slow", "lossy", "jittery", "fast"]
            .map(str::to_string)
            .to_vec();
        state.stats = vec![
            TuiPingStats {
                received: 10,
                avg_ms: Some(30.0),
                mdev_ms: Some(1.0),
                ..Default::default()
            },
            TuiPingStats {
                received: 5,
                avg_ms: Some(10.0),
                mdev_ms: Some(1.0),
                ..Default::default()
            },
            TuiPingStats {
                received: 10,
                avg_ms: Some(10.0),
                mdev_ms: Some(5.0),
                ..Default::default()
            },
            TuiPingStats {
                received: 10,
                avg_ms: Some(10.0),
                mdev_ms: Some(2.0),
                ..Default::default()
            },
        ];
        state.settled = vec![10; 4];
        assert_eq!(
            sort_order(&state, crate::cli::SortMode::Default),
            [0, 1, 2, 3]
        );
        assert_eq!(sort_order(&state, crate::cli::SortMode::Loss), [3, 2, 0, 1]);
        assert_eq!(sort_order(&state, crate::cli::SortMode::Avg), [3, 2, 1, 0]);
        assert_eq!(sort_order(&state, crate::cli::SortMode::Mdev), [1, 0, 3, 2]);
    }

    #[test]
    fn sort_shortcut_cycles_order_and_targets_title() {
        let mut state = state();
        state.stats[0] = TuiPingStats {
            received: 1,
            avg_ms: Some(40.0),
            ..Default::default()
        };
        state.stats[1] = TuiPingStats {
            received: 1,
            avg_ms: Some(10.0),
            ..Default::default()
        };
        state.settled = vec![1, 1];
        update_ping(&mut state, TuiEvent::ToggleSort);
        assert_eq!(state.sort_mode, crate::cli::SortMode::Loss);
        assert_eq!(state.display_order, [1, 0]);

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(160, 50)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Targets (sort by loss)"));
        assert!(text.contains("cycle sort"));

        update_ping(&mut state, TuiEvent::ToggleSort);
        assert_eq!(state.sort_mode, crate::cli::SortMode::Avg);
        update_ping(&mut state, TuiEvent::ToggleSort);
        assert_eq!(state.sort_mode, crate::cli::SortMode::Mdev);
        update_ping(&mut state, TuiEvent::ToggleSort);
        assert_eq!(state.sort_mode, crate::cli::SortMode::Default);
        assert_eq!(state.display_order, [0, 1]);
    }

    #[test]
    fn target_title_keeps_the_sort_mode_visible_at_narrow_widths() {
        assert_eq!(
            target_title(160, crate::cli::SortMode::Loss),
            "Targets (sort by loss)"
        );
        assert_eq!(
            target_title(24, crate::cli::SortMode::Loss),
            "Targets [LOSS]"
        );
        assert_eq!(target_title(17, crate::cli::SortMode::Loss), "Sort: LOSS");

        let mut state = state();
        state.sort_mode = crate::cli::SortMode::Loss;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(92, 30)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Targets [LOSS]"), "{text}");
    }

    #[test]
    fn sort_order_refreshes_on_the_one_second_tick() {
        let mut state = state();
        state.sort_mode = crate::cli::SortMode::Loss;
        state.stats[0] = TuiPingStats {
            received: 1,
            avg_ms: Some(40.0),
            ..Default::default()
        };
        state.settled[0] = 1;
        update_ping(
            &mut state,
            TuiEvent::PingProbe {
                index: 1,
                sequence: 1,
                rtt_ms: Some(10.0),
                stats: TuiPingStats {
                    sent: 1,
                    received: 1,
                    avg_ms: Some(10.0),
                    ..Default::default()
                },
            },
        );
        assert_eq!(state.display_order, [0, 1]);

        update_ping(&mut state, TuiEvent::Tick);
        assert_eq!(state.display_order, [1, 0]);
    }

    #[test]
    fn mouse_target_hit_test_and_selection_work() {
        let mut state = state();
        let area = Rect::new(0, 0, 120, 30);
        let inner = panel("Targets").inner(ping_layout(area, &state).targets);
        assert_eq!(hit_test_target(&state, area, inner.x, inner.y), Some(0));
        assert_eq!(hit_test_target(&state, area, inner.x, inner.y + 1), Some(1));
        update_ping(
            &mut state,
            TuiEvent::Mouse {
                column: inner.x,
                row: inner.y + 1,
                width: area.width,
                height: area.height,
            },
        );
        assert_eq!(state.selected, 1);
        assert!(!state.show_all);
    }

    #[test]
    fn wheel_navigates_only_while_over_the_targets_panel() {
        let mut state = state();
        let area = Rect::new(0, 0, 120, 30);
        let targets = ping_layout(area, &state).targets;
        update_ping(
            &mut state,
            TuiEvent::Scroll {
                column: targets.x + 1,
                row: targets.y,
                width: area.width,
                height: area.height,
                delta: 1,
            },
        );
        assert_eq!((state.selected, state.show_all), (0, false));
        update_ping(
            &mut state,
            TuiEvent::Scroll {
                column: targets.x + 1,
                row: targets.y,
                width: area.width,
                height: area.height,
                delta: 1,
            },
        );
        assert_eq!(state.selected, 1);
        update_ping(
            &mut state,
            TuiEvent::Scroll {
                column: targets.x + 1,
                row: targets.y,
                width: area.width,
                height: area.height,
                delta: 1,
            },
        );
        assert_eq!(state.selected, 1);
        update_ping(
            &mut state,
            TuiEvent::Scroll {
                column: targets.x.saturating_sub(1),
                row: targets.y,
                width: area.width,
                height: area.height,
                delta: -1,
            },
        );
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn selected_targets_use_reverse_video() {
        let mut state = state();
        state.show_all = false;
        state.selected = 1;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .any(|cell| cell.modifier.contains(Modifier::REVERSED))
        );
    }

    #[test]
    fn a_single_address_uses_its_target_view_without_all_mode() {
        let mut state = PingState::default();
        update_ping(
            &mut state,
            TuiEvent::PingSetup {
                target: "example.com".into(),
                protocol: "ICMP".into(),
                addresses: vec!["example.com".into()],
                interval_secs: 1.0,
                sort_mode: crate::cli::SortMode::Default,
                locations: vec![None],
                target_refs: Vec::new(),
            },
        );
        assert!(!state.show_all);
        assert_eq!(state.selected, 0);
        update_ping(&mut state, TuiEvent::ToggleAll);
        assert!(!state.show_all);
        update_ping(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 0);

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(160, 50)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("avg"));
        assert!(text.contains("loss"));
        assert!(!text.contains("toggle all"));
        assert!(!text.contains("cycle sort"));
        assert!(text.contains("Targets (default order)"));
        assert!(!text.contains("Ctrl+C"));
    }

    #[test]
    fn selected_location_switches_with_target_and_hides_in_all_view() {
        let mut state = state();
        state.show_all = false;
        state.selected = 0;
        let area = Rect::new(0, 0, 120, 30);
        let chart_area = ping_layout(area, &state).chart;
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();

        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let (column, row) =
            find_text(terminal.backend().buffer(), "Guangzhou, Guangdong, China").unwrap();
        assert_eq!(row, chart_area.y + 1);
        assert_eq!(
            column + "Guangzhou, Guangdong, China".len() as u16,
            chart_area.right() - 2
        );
        let left = column - 2;
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(left, chart_area.y)].symbol(), "┬");
        assert_eq!(buffer[(left, chart_area.y + 2)].symbol(), "╰");
        assert_eq!(buffer[(chart_area.right() - 1, chart_area.y)].symbol(), "╮");
        assert_eq!(
            buffer[(chart_area.right() - 1, chart_area.y + 2)].symbol(),
            "┤"
        );

        state.selected = 1;
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        assert!(find_text(terminal.backend().buffer(), "Shanghai, Shanghai, China").is_some());
        assert!(find_text(terminal.backend().buffer(), "Guangzhou, Guangdong, China").is_none());

        state.show_all = true;
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!text.contains("Shanghai, Shanghai, China"));
        assert!(!text.contains("unknown location"));
    }

    #[test]
    fn missing_location_placeholder_and_long_labels_are_handled() {
        let mut state = state();
        state.show_all = false;
        state.selected = 0;
        state.locations[0] = None;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        assert!(find_text(terminal.backend().buffer(), "unknown location").is_some());

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(20, 5)).unwrap();
        terminal
            .draw(|frame| location::draw(frame, &"A".repeat(40), frame.area()))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("..."));
    }

    #[test]
    fn rounded_english_panels_and_both_statistics_layouts() {
        let mut state = state();
        state.stats[0] = TuiPingStats {
            sent: 128,
            received: 126,
            min_ms: Some(38.1),
            max_ms: Some(72.0),
            avg_ms: Some(52.8),
            mdev_ms: Some(3.245),
            jitter_ms: Some(6.4),
            time_ms: 128_000.0,
            ..Default::default()
        };
        state.settled[0] = 128;
        state.elapsed_ms = 128_000.0;
        state.stats[1] = TuiPingStats {
            sent: 2,
            received: 1,
            min_ms: Some(20.0),
            max_ms: Some(90.0),
            ..Default::default()
        };
        state.settled[1] = 2;
        update_ping(&mut state, TuiEvent::Finished(None));
        let mut all_terminal = Terminal::new(ratatui::backend::TestBackend::new(160, 50)).unwrap();
        all_terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let all_text: String = all_terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(all_text.contains(" Latency (ms) "));
        assert!(all_text.contains("Packets"));
        assert!(all_text.contains("Rtt"));
        assert!(all_text.contains("send"));
        assert!(all_text.contains("recv"));
        assert!(all_text.contains("max"));
        assert!(all_text.contains("min"));
        assert!(!all_text.contains("Stat"));
        assert!(!all_text.contains("Wave"));
        assert!(!all_text.contains("avg"));
        assert!(!all_text.contains("loss"));
        assert!(!all_text.contains("jitter"));
        assert!(!all_text.contains("mdev"));
        let body_text: String = (3..47)
            .flat_map(|row| (0..160).map(move |column| (column, row)))
            .map(|(column, row)| all_terminal.backend().buffer()[(column, row)].symbol())
            .collect();
        assert!(!body_text.contains("all"));
        assert!(!all_text.contains("PINGX"));
        let all_header: String = (0..160)
            .map(|column| all_terminal.backend().buffer()[(column, 1)].symbol())
            .collect();
        assert!(!all_header.contains("example.com"));
        assert!(all_header.contains("-i 1.00s"));
        assert!(!all_header.contains("-w "));
        assert!(!all_header.contains("-c "));
        assert!(
            all_header.ends_with(&format!("time {:.3} s │", state.elapsed_ms / 1000.0)),
            "unexpected header: {all_header:?}"
        );
        assert_eq!(all_statistics(&state.stats).sent, 130);
        assert_eq!(all_statistics(&state.stats).received, 127);
        assert_eq!(all_statistics(&state.stats).min_ms, Some(20.0));
        assert_eq!(all_statistics(&state.stats).max_ms, Some(90.0));

        state.show_all = false;
        state.selected = 1;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(160, 50)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("Packets"));
        assert!(text.contains("Rtt"));
        assert!(text.contains("Stat"));
        assert!(text.contains("Wave"));
        assert!(text.contains("send"));
        assert!(text.contains("recv"));
        assert!(text.contains("max"));
        assert!(text.contains("min"));
        assert!(text.contains("avg"));
        assert!(text.contains("loss"));
        assert!(text.contains("jitter"));
        assert!(text.contains("mdev"));
        assert!(!text.contains("last 50.000"));
        assert!(text.contains('╭'));
        assert!(!text.contains("探测"));
        let header: String = (0..buffer.area.width)
            .map(|column| buffer[(column, 1)].symbol())
            .collect();
        assert!(!header.contains("PINGX"));
        assert!(header.contains("PING"));
        assert!(!header.contains("example.com"));
        assert!(
            header.ends_with(&format!("time {:.3} s │", state.elapsed_ms / 1000.0)),
            "unexpected header: {header:?}"
        );
        assert!(buffer.content().iter().any(|cell| cell.symbol() == "P"
            && cell.fg == theme().primary
            && cell.modifier.contains(Modifier::BOLD)));
        assert!(buffer.content().iter().any(|cell| cell.fg == color(1)));
        let titles =
            ["Packets", "Rtt", "Stat", "Wave"].map(|title| find_text(buffer, title).unwrap());
        assert!(titles.iter().all(|(_, row)| *row == titles[0].1));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(60, 20)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Terminal too small"));
    }

    #[test]
    fn statistics_panels_align_metrics_and_wrap() {
        let stats = TuiPingStats {
            sent: 128,
            received: 126,
            min_ms: Some(38.1),
            max_ms: Some(72.0),
            avg_ms: Some(52.8),
            mdev_ms: Some(3.245),
            jitter_ms: Some(6.4),
            ..Default::default()
        };
        let area = Rect::new(0, 0, 100, 4);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| draw_statistics(frame, stats, 128, area, false))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert_eq!(statistics_rows(100, false), 1);
        assert_eq!(text.matches('╭').count(), 4);
        let titles =
            ["Packets", "Rtt", "Stat", "Wave"].map(|title| find_text(buffer, title).unwrap());
        assert!(titles.iter().all(|(_, row)| *row == titles[0].1));
        let avg = find_text(buffer, "avg").unwrap();
        let loss = find_text(buffer, "loss").unwrap();
        let avg_value = find_text(buffer, "52.800 ms").unwrap();
        let loss_value = find_text(buffer, "1.6 %").unwrap();
        assert_eq!(avg.0, loss.0);
        assert_eq!(
            avg_value.0 + "52.800 ms".len() as u16,
            loss_value.0 + "1.6 %".len() as u16
        );
        assert!(buffer.content().iter().any(|cell| cell.symbol() == "1"
            && cell.fg == theme().success
            && cell.modifier.contains(Modifier::BOLD)));

        let narrow = Rect::new(0, 0, 60, 8);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(
            narrow.width,
            narrow.height,
        ))
        .unwrap();
        terminal
            .draw(|frame| draw_statistics(frame, stats, 128, narrow, false))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert_eq!(statistics_rows(60, false), 2);
        assert_eq!(text.matches('╭').count(), 4);
        let packets = find_text(buffer, "Packets").unwrap();
        let rtt = find_text(buffer, "Rtt").unwrap();
        let stat = find_text(buffer, "Stat").unwrap();
        let wave = find_text(buffer, "Wave").unwrap();
        assert_eq!(packets.1, rtt.1);
        assert_eq!(stat.1, wave.1);
        assert!(packets.1 < stat.1);
    }

    #[test]
    fn address_colors_remain_distinct_beyond_the_base_palette() {
        let colors: std::collections::HashSet<_> = (0..64).map(color).collect();
        assert_eq!(colors.len(), 64);
        for left in 0..theme().chart.len() {
            for right in left + 1..theme().chart.len() {
                let (
                    Color::Rgb(left_red, left_green, left_blue),
                    Color::Rgb(right_red, right_green, right_blue),
                ) = (color(left), color(right))
                else {
                    unreachable!()
                };
                let distance = (f64::from(left_red) - f64::from(right_red)).powi(2)
                    + (f64::from(left_green) - f64::from(right_green)).powi(2)
                    + (f64::from(left_blue) - f64::from(right_blue)).powi(2);
                assert!(distance.sqrt() >= 90.0);
            }
        }
    }

    #[test]
    fn preset_chart_colors_cycle_after_their_palette() {
        super::super::theme::set_active(crate::cli::ThemeName::GruvboxLight, true);
        assert_eq!(color(0), color(7));
        super::super::theme::set_active(crate::cli::ThemeName::Default, true);
    }

    #[test]
    fn compact_statistics_keep_the_loss_unit_at_narrow_widths() {
        let stats = TuiPingStats {
            sent: 2000,
            received: 1841,
            min_ms: Some(250.141),
            max_ms: Some(491.145),
            avg_ms: Some(326.231),
            mdev_ms: Some(19.73),
            jitter_ms: Some(11.27),
            ..Default::default()
        };
        for width in 60..=100 {
            let area = Rect::new(0, 0, width, 4);
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(width, 4)).unwrap();
            terminal
                .draw(|frame| draw_statistics(frame, stats, stats.sent, area, false))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(text.contains("8.0 %"), "width {width}: {text}");
        }
    }

    #[test]
    fn narrow_statistics_never_drop_leading_digits_silently() {
        let stats = TuiPingStats {
            max_ms: Some(137.238),
            min_ms: Some(126.791),
            jitter_ms: Some(4.321),
            ..Default::default()
        };
        let area = Rect::new(0, 0, 70, 4);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(70, 4)).unwrap();
        terminal
            .draw(|frame| draw_statistics(frame, stats, 0, area, false))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();

        assert!(text.contains("max 137.24 ms"), "{text}");
        assert!(text.contains("min 126.79 ms"), "{text}");
        assert!(text.contains("jitter 4.3 ms"), "{text}");
        assert!(!text.contains("37.238 ms"), "{text}");
        assert!(!text.contains("26.791 ms"), "{text}");
    }

    #[test]
    fn footer_offers_geoip_switch() {
        let state = state();
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("geoip"), "{text}");
    }

    #[test]
    fn footer_only_offers_traceroute_for_a_selected_address() {
        let mut state = state();
        state.show_all = false;
        state.selected = 0;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        assert!(
            find_text(terminal.backend().buffer(), "traceroute").is_some(),
            "selected view should offer traceroute"
        );

        state.show_all = true;
        terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        assert!(
            find_text(terminal.backend().buffer(), "traceroute").is_none(),
            "all view should not offer traceroute"
        );
    }
}
