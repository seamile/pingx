use super::*;
use ratatui::layout::{Alignment, Constraint, Layout};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine, Points};
use ratatui::widgets::{Cell, Row, Table, TableState};

const RIPPLE_PERIOD_SECS: f64 = 1.8;
const RIPPLE_SAMPLE_COUNT: usize = 96;
const RIPPLE_MAX_ROWS: f64 = 3.0;
const RIPPLE_MAX_AREA_FRACTION: f64 = 0.2;
const RIPPLE_MIN_PROGRESS: f64 = 0.02;
const RIPPLE_MAX_PROGRESS: f64 = 0.98;
const FLOW_ROWS_PER_SEC: f64 = 6.0;
const FLOW_SPAWN_INTERVAL_SECS: f64 = 1.0;

#[derive(Clone, Copy)]
struct MapMarker {
    priority: u8,
    longitude: f64,
    latitude: f64,
    symbol: &'static str,
    color: Color,
    selected: bool,
}

struct FlowSegment {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    length: f64,
}

struct TraceLayout {
    header: Rect,
    map: Rect,
    hops: Rect,
    footer: Rect,
}

pub(super) struct MapViewCache {
    locations: Vec<(f64, f64, Option<String>)>,
    size: Rect,
    cell_ratio_bits: u64,
    view: map::View,
}

fn cached_map_view(
    locations: &[(f64, f64, &TuiTraceNode)],
    size: Rect,
    cell_ratio: f64,
    cache: &std::cell::RefCell<Option<MapViewCache>>,
) -> map::View {
    let keys = locations
        .iter()
        .map(|(longitude, latitude, node)| (*longitude, *latitude, node.country.clone()))
        .collect::<Vec<_>>();
    let mut cache = cache.borrow_mut();
    if let Some(cached) = cache.as_ref()
        && cached.locations == keys
        && cached.size == size
        && cached.cell_ratio_bits == cell_ratio.to_bits()
    {
        return cached.view;
    }
    let view = map::view(locations, size, cell_ratio);
    *cache = Some(MapViewCache {
        locations: keys,
        size,
        cell_ratio_bits: cell_ratio.to_bits(),
        view,
    });
    view
}

fn trace_layout(area: Rect) -> TraceLayout {
    let area = viewport(area);
    let sections = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(3),
    ])
    .split(area);
    let body =
        Layout::horizontal([Constraint::Min(0), Constraint::Percentage(30)]).split(sections[1]);
    TraceLayout {
        header: sections[0],
        map: body[0],
        hops: body[1],
        footer: sections[2],
    }
}

pub(super) fn row_count(state: &TraceState) -> usize {
    state
        .hops
        .iter()
        .map(|hop| hop.nodes.len().max(1))
        .sum::<usize>()
        + usize::from(state.endpoint.is_some())
}

pub(super) fn selected_node(state: &TraceState) -> Option<&TuiTraceNode> {
    let mut row = 0;
    for hop in &state.hops {
        for node in &hop.nodes {
            if row == state.selected {
                return Some(node);
            }
            row += 1;
        }
        if hop.nodes.is_empty() {
            if row == state.selected {
                return None;
            }
            row += 1;
        }
    }
    state.endpoint.as_ref().filter(|_| row == state.selected)
}

pub(super) fn selected_identity(state: &TraceState) -> Option<(Option<u8>, &str)> {
    let mut row = 0;
    for hop in &state.hops {
        for node in &hop.nodes {
            if row == state.selected {
                return Some((Some(hop.ttl), &node.ip));
            }
            row += 1;
        }
        if hop.nodes.is_empty() {
            if row == state.selected {
                return None;
            }
            row += 1;
        }
    }
    state
        .endpoint
        .as_ref()
        .filter(|_| row == state.selected)
        .map(|node| (None, node.ip.as_str()))
}

pub(super) fn row_for_identity(
    hops: &[TuiTraceHop],
    endpoint: Option<&TuiTraceNode>,
    ttl: Option<u8>,
    ip: &str,
) -> Option<usize> {
    let mut row = 0;
    for hop in hops {
        for node in &hop.nodes {
            if Some(hop.ttl) == ttl && node.ip == ip {
                return Some(row);
            }
            row += 1;
        }
        if hop.nodes.is_empty() {
            row += 1;
        }
    }
    endpoint
        .filter(|node| ttl.is_none() && node.ip == ip)
        .map(|_| row)
}

pub(super) fn draw_trace(frame: &mut Frame, state: &TraceState) {
    if draw_minimum_size_notice(frame) {
        return;
    }
    let layout = trace_layout(frame.area());
    draw_header(
        frame,
        layout.header,
        "TRACEROUTE",
        &[
            trace_target_label(&state.target, &state.target_ip),
            state.protocol.clone(),
        ],
        &state.status,
        None,
    );
    draw_map(frame, state, layout.map);
    draw_hops(frame, state, layout.hops);
    draw_footer(
        frame,
        layout.footer,
        &[("↑/↓", "select hop"), ("q/esc", "quit")],
    );
    state.notifications.draw(frame);
}

fn draw_map(frame: &mut Frame, state: &TraceState, area: ratatui::layout::Rect) {
    let block = panel(format!(
        "Map · {} · {}/{} hops",
        state.protocol, state.sent_hops, state.max_hops
    ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let nodes = state
        .hops
        .iter()
        .flat_map(|hop| hop.nodes.iter())
        .chain(state.endpoint.iter());
    let locations: Vec<_> = nodes
        .filter_map(|node| Some((node.longitude?, node.latitude?, node)))
        .collect();
    let cell = cell_dimensions();
    let view = cached_map_view(&locations, inner, cell.0 / cell.1, &state.map_view_cache);
    let route = trace_route(state);
    map::draw_base(frame, inner, view, &state.map_cache);
    let selected = selected_node(state);
    let pulse = state.pulse;
    let ripple_started_at = state.ripple_started_at;
    let flow_started_at = state.flow_started_at;
    let now = Instant::now();
    let mut markers = BTreeMap::new();
    for (longitude, latitude, node) in &locations {
        let longitude = view.longitude(*longitude);
        let (column, row) = marker_cell(longitude, *latitude, view, inner);
        let is_start = route.first() == Some(&(node.longitude.unwrap(), *latitude));
        let is_selected = selected.is_some_and(|selected| std::ptr::eq(selected, *node));
        let (priority, symbol, color) = if node.destination {
            (2, "▲", DESTINATION)
        } else if is_start {
            (1, "●", START)
        } else {
            (0, "●", INTERMEDIATE)
        };
        let marker = markers.entry((column, row)).or_insert(MapMarker {
            priority,
            longitude,
            latitude: *latitude,
            symbol,
            color,
            selected: false,
        });
        if priority > marker.priority {
            marker.priority = priority;
            marker.longitude = longitude;
            marker.latitude = *latitude;
            marker.symbol = symbol;
            marker.color = color;
        }
        marker.selected |= is_selected;
    }
    let ripple_marker = markers.values().find(|marker| marker.selected).copied();
    let ripples = ripple_marker
        .zip(ripple_started_at)
        .map(|(marker, started_at)| ripple_rings(marker, started_at, now, view, inner, cell))
        .unwrap_or_default();
    let moving_dashes = flow_dashes(&route, flow_started_at, now, view, inner, cell);
    frame.render_widget(
        Canvas::default()
            .x_bounds(view.x)
            .y_bounds(view.y)
            .paint(move |context| {
                for pair in route.windows(2) {
                    let x1 = view.longitude(pair[0].0);
                    let x2 = x1 + (pair[1].0 - pair[0].0 + 180.0).rem_euclid(360.0) - 180.0;
                    for shift in [-360.0, 0.0, 360.0] {
                        context.draw(&CanvasLine {
                            x1: x1 + shift,
                            y1: pair[0].1,
                            x2: x2 + shift,
                            y2: pair[1].1,
                            color: ROUTE,
                        });
                    }
                }
                for (x1, y1, x2, y2) in &moving_dashes {
                    for shift in [-360.0, 0.0, 360.0] {
                        context.draw(&CanvasLine {
                            x1: x1 + shift,
                            y1: *y1,
                            x2: x2 + shift,
                            y2: *y2,
                            color: FLOW,
                        });
                    }
                }
                for (points, color) in &ripples {
                    context.draw(&Points::new(points, *color));
                }
                for ((column, row), marker) in &markers {
                    if marker.selected && pulse {
                        continue;
                    }
                    let (longitude, latitude) = marker_label_position(*column, *row, view, inner);
                    context.print(
                        longitude,
                        latitude,
                        Line::from(Span::styled(
                            marker.symbol,
                            Style::default().fg(marker.color),
                        )),
                    );
                }
            }),
        inner,
    );
}

fn marker_cell(longitude: f64, latitude: f64, view: map::View, area: Rect) -> (u16, u16) {
    let width = f64::from(area.width.max(1));
    let height = f64::from(area.height.max(1));
    let dot_x = ((longitude - view.x[0]) / (view.x[1] - view.x[0]) * (width * 2.0 - 1.0)).round();
    let dot_y = ((view.y[1] - latitude) / (view.y[1] - view.y[0]) * (height * 4.0 - 1.0)).round();
    let column = (dot_x / 2.0).floor().max(0.0) as u16;
    let row = (dot_y / 4.0).floor().max(0.0) as u16;
    (
        column.min(area.width.saturating_sub(1)),
        row.min(area.height.saturating_sub(1)),
    )
}

fn marker_label_position(column: u16, row: u16, view: map::View, area: Rect) -> (f64, f64) {
    let columns = f64::from(area.width.max(1).saturating_sub(1).max(1));
    let rows = f64::from(area.height.max(1).saturating_sub(1).max(1));
    let x = ((f64::from(column) + 0.5) / columns).clamp(0.0, 1.0);
    let y = ((f64::from(row) + 0.5) / rows).clamp(0.0, 1.0);
    (
        view.x[0] + x * (view.x[1] - view.x[0]),
        view.y[1] - y * (view.y[1] - view.y[0]),
    )
}

fn flow_dashes(
    route: &[(f64, f64)],
    started_at: Option<Instant>,
    now: Instant,
    view: map::View,
    area: Rect,
    cell: (f64, f64),
) -> Vec<(f64, f64, f64, f64)> {
    let Some(started_at) = started_at else {
        return Vec::new();
    };
    if route.len() < 2 {
        return Vec::new();
    }
    let (x_units_per_pixel, y_units_per_pixel) = screen_units_per_pixel(view, area, cell);
    let mut segments = Vec::with_capacity(route.len() - 1);
    let mut total_length = 0.0;
    for pair in route.windows(2) {
        let x1 = view.longitude(pair[0].0);
        let x2 = x1 + (pair[1].0 - pair[0].0 + 180.0).rem_euclid(360.0) - 180.0;
        let y1 = pair[0].1;
        let y2 = pair[1].1;
        let length = ((x2 - x1) / x_units_per_pixel).hypot((y2 - y1) / y_units_per_pixel);
        if length.is_finite() && length > 0.0 {
            segments.push(FlowSegment {
                x1,
                y1,
                x2,
                y2,
                length,
            });
            total_length += length;
        }
    }
    if total_length <= 0.0 {
        return Vec::new();
    }
    let dash_pixels = (cell.1 * 0.35).clamp(2.0, 6.0).min(total_length / 12.0);
    let elapsed = now.saturating_duration_since(started_at).as_secs_f64();
    let speed = flow_pixels_per_second(cell);
    if speed <= 0.0 {
        return Vec::new();
    }
    let travel_secs = total_length / speed;
    let latest_spawn = (elapsed / FLOW_SPAWN_INTERVAL_SECS).floor() as u64;
    let first_spawn = ((elapsed - travel_secs).max(0.0) / FLOW_SPAWN_INTERVAL_SECS).ceil() as u64;
    let mut dashes =
        Vec::with_capacity(latest_spawn.saturating_sub(first_spawn).saturating_add(1) as usize);
    for spawn in first_spawn..=latest_spawn {
        let mut remaining = (elapsed - spawn as f64 * FLOW_SPAWN_INTERVAL_SECS) * speed;
        if remaining < 0.0 || remaining > total_length {
            continue;
        }
        for segment in &segments {
            if remaining <= segment.length {
                let local = remaining.min(segment.length);
                let start = (local - dash_pixels / 2.0).max(0.0);
                let end = (local + dash_pixels / 2.0).min(segment.length);
                let start_fraction = start / segment.length;
                let end_fraction = end / segment.length;
                dashes.push((
                    segment.x1 + (segment.x2 - segment.x1) * start_fraction,
                    segment.y1 + (segment.y2 - segment.y1) * start_fraction,
                    segment.x1 + (segment.x2 - segment.x1) * end_fraction,
                    segment.y1 + (segment.y2 - segment.y1) * end_fraction,
                ));
                break;
            }
            remaining -= segment.length;
        }
    }
    dashes
}

fn flow_pixels_per_second(cell: (f64, f64)) -> f64 {
    FLOW_ROWS_PER_SEC * cell.1
}

fn ripple_rings(
    marker: MapMarker,
    started_at: Instant,
    now: Instant,
    view: map::View,
    area: Rect,
    cell: (f64, f64),
) -> Vec<(Vec<(f64, f64)>, Color)> {
    let elapsed = now.saturating_duration_since(started_at).as_secs_f64();
    let mut ripples = Vec::new();
    for phase in [0.0, 0.5] {
        let progress = (elapsed / RIPPLE_PERIOD_SECS + phase).rem_euclid(1.0);
        if !(RIPPLE_MIN_PROGRESS..=RIPPLE_MAX_PROGRESS).contains(&progress) {
            continue;
        }
        let (radius_x, radius_y) = ripple_radius(view, area, cell, progress);
        let color = fade_color(marker.color, 1.0 - progress);
        for shift in [-360.0, 0.0, 360.0] {
            ripples.push((
                ripple_points(
                    marker.longitude + shift,
                    marker.latitude,
                    radius_x,
                    radius_y,
                ),
                color,
            ));
        }
    }
    ripples
}

fn ripple_radius(view: map::View, area: Rect, cell: (f64, f64), progress: f64) -> (f64, f64) {
    let columns = f64::from(area.width.max(1).saturating_sub(1).max(1));
    let rows = f64::from(area.height.max(1).saturating_sub(1).max(1));
    let screen_width = columns * cell.0;
    let screen_height = rows * cell.1;
    let max_pixels =
        (RIPPLE_MAX_ROWS * cell.1).min(screen_width.min(screen_height) * RIPPLE_MAX_AREA_FRACTION);
    let radius_pixels = max_pixels * progress;
    let (x_units_per_pixel, y_units_per_pixel) = screen_units_per_pixel(view, area, cell);
    (
        radius_pixels * x_units_per_pixel,
        radius_pixels * y_units_per_pixel,
    )
}

fn screen_units_per_pixel(view: map::View, area: Rect, cell: (f64, f64)) -> (f64, f64) {
    let columns = f64::from(area.width.max(1).saturating_sub(1).max(1));
    let rows = f64::from(area.height.max(1).saturating_sub(1).max(1));
    (
        (view.x[1] - view.x[0]) / (columns * cell.0),
        (view.y[1] - view.y[0]) / (rows * cell.1),
    )
}

fn ripple_points(longitude: f64, latitude: f64, radius_x: f64, radius_y: f64) -> Vec<(f64, f64)> {
    (0..RIPPLE_SAMPLE_COUNT)
        .map(|index| {
            let angle = index as f64 / RIPPLE_SAMPLE_COUNT as f64 * std::f64::consts::TAU;
            (
                longitude + radius_x * angle.cos(),
                latitude + radius_y * angle.sin(),
            )
        })
        .collect()
}

fn fade_color(color: Color, opacity: f64) -> Color {
    let opacity = opacity.clamp(0.0, 1.0);
    match color {
        Color::Rgb(red, green, blue) => Color::Rgb(
            (f64::from(red) * opacity).round() as u8,
            (f64::from(green) * opacity).round() as u8,
            (f64::from(blue) * opacity).round() as u8,
        ),
        color => color,
    }
}

pub(super) fn trace_route(state: &TraceState) -> Vec<(f64, f64)> {
    let mut route = Vec::new();
    for hop in &state.hops {
        let destination = hop.nodes.iter().find(|node| node.destination);
        let node = match destination {
            Some(node) => Some(node),
            None => hop
                .nodes
                .iter()
                .filter(|node| node.latitude.is_some() && node.longitude.is_some())
                .min_by(|a, b| a.rtt_ms.total_cmp(&b.rtt_ms)),
        };
        let Some(node) = node else {
            continue;
        };
        let (Some(longitude), Some(latitude)) = (node.longitude, node.latitude) else {
            if destination.is_some() {
                break;
            }
            continue;
        };
        route.push((longitude, latitude));
    }
    if let Some(endpoint) = state
        .endpoint
        .as_ref()
        .filter(|node| node.latitude.is_some() && node.longitude.is_some())
    {
        route.push((endpoint.longitude.unwrap(), endpoint.latitude.unwrap()));
    }
    route
}

pub(super) fn hit_test(state: &TraceState, area: Rect, column: u16, row: u16) -> Option<usize> {
    let layout = trace_layout(area);

    let hops = panel("Hops").inner(layout.hops);
    if column >= hops.x
        && column < hops.right()
        && row >= hops.y.saturating_add(1)
        && row < hops.bottom()
    {
        let visible_height = usize::from(hops.height.saturating_sub(1));
        if visible_height > 0 {
            let first_visible = state
                .selected
                .saturating_add(1)
                .saturating_sub(visible_height);
            let row = first_visible + usize::from(row.saturating_sub(hops.y.saturating_add(1)));
            if row < row_count(state) {
                return Some(row);
            }
        }
    }

    let map = panel("Map").inner(layout.map);
    if column < map.x || column >= map.right() || row < map.y || row >= map.bottom() {
        return None;
    }
    let locations: Vec<_> = state
        .hops
        .iter()
        .flat_map(|hop| hop.nodes.iter())
        .chain(state.endpoint.iter())
        .filter_map(|node| Some((node.longitude?, node.latitude?, node)))
        .collect();
    let cell = cell_dimensions();
    let view = cached_map_view(&locations, map, cell.0 / cell.1, &state.map_view_cache);
    let clicked = (column - map.x, row - map.y);
    let mut selected = 0;
    for hop in &state.hops {
        if hop.nodes.is_empty() {
            selected += 1;
            continue;
        }
        for node in &hop.nodes {
            if let (Some(longitude), Some(latitude)) = (node.longitude, node.latitude) {
                let longitude = view.longitude(longitude);
                if marker_cell(longitude, latitude, view, map) == clicked {
                    return Some(selected);
                }
            }
            selected += 1;
        }
    }
    if let Some(endpoint) = &state.endpoint
        && let (Some(longitude), Some(latitude)) = (endpoint.longitude, endpoint.latitude)
    {
        let longitude = view.longitude(longitude);
        if marker_cell(longitude, latitude, view, map) == clicked {
            return Some(selected);
        }
    }
    None
}

fn draw_hops(frame: &mut Frame, state: &TraceState, area: ratatui::layout::Rect) {
    let block = panel("Hops");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows: Vec<(String, String, String)> = state
        .hops
        .iter()
        .flat_map(|hop| {
            if hop.nodes.is_empty() {
                vec![(hop.ttl.to_string(), "*".into(), "*".into())]
            } else {
                hop.nodes
                    .iter()
                    .map(|node| {
                        (
                            hop.ttl.to_string(),
                            node.ip.clone(),
                            format!("{:.3} ms", node.rtt_ms),
                        )
                    })
                    .collect()
            }
        })
        .chain(state.endpoint.iter().map(|node| {
            (
                "?".into(),
                node.ip.clone(),
                format!("{:.3} ms", node.rtt_ms),
            )
        }))
        .collect();
    let hop_width = 3;
    let rtt_width = rows
        .iter()
        .map(|row| row.2.width() as u16)
        .max()
        .unwrap_or(3)
        .max(3);
    let ip_width = inner.width.saturating_sub(hop_width + rtt_width + 4);
    let items = rows.iter().map(|(hop, ip, rtt)| {
        Row::new([
            Cell::from(Line::from(hop.as_str()).alignment(Alignment::Right)),
            Cell::from(truncate(ip, ip_width)),
            Cell::from(Line::from(rtt.as_str()).alignment(Alignment::Right)),
        ])
    });
    let header = Row::new([
        Cell::from(Line::from("Hop").alignment(Alignment::Right)),
        Cell::from("IP"),
        Cell::from(Line::from("RTT").alignment(Alignment::Right)),
    ])
    .style(Style::default().fg(SECONDARY));
    let mut selection = TableState::default().with_selected(Some(state.selected));
    frame.render_stateful_widget(
        Table::new(
            items,
            [
                Constraint::Length(hop_width),
                Constraint::Min(0),
                Constraint::Length(rtt_width),
            ],
        )
        .column_spacing(2)
        .header(header)
        .row_highlight_style(
            Style::default()
                .add_modifier(Modifier::REVERSED)
                .add_modifier(Modifier::BOLD),
        ),
        inner,
        &mut selection,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    use ratatui::symbols::Marker;

    fn node(
        ip: &str,
        rtt: f64,
        lat: Option<f64>,
        lon: Option<f64>,
        destination: bool,
    ) -> TuiTraceNode {
        TuiTraceNode {
            ip: ip.into(),
            rtt_ms: rtt,
            latitude: lat,
            longitude: lon,
            country: None,
            destination,
        }
    }

    fn trace_areas(area: Rect) -> (Rect, Rect) {
        let layout = trace_layout(area);
        (layout.map, layout.hops)
    }
    #[test]
    fn route_skips_missing_hops_and_uses_fastest_node() {
        let state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("a", 3.0, Some(1.0), Some(2.0), false)],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![],
                },
                TuiTraceHop {
                    ttl: 3,
                    nodes: vec![
                        node("slow", 9.0, Some(3.0), Some(4.0), false),
                        node("fast", 2.0, Some(5.0), Some(6.0), false),
                    ],
                },
            ],
            ..Default::default()
        };
        assert_eq!(trace_route(&state), vec![(2.0, 1.0), (6.0, 5.0)]);
    }

    #[test]
    fn route_uses_target_ip_when_the_last_hop_has_multiple_nodes() {
        let state = TraceState {
            hops: vec![TuiTraceHop {
                ttl: 12,
                nodes: vec![
                    node("141.101.72.115", 1.0, Some(10.0), Some(20.0), false),
                    node("1.1.1.1", 9.0, Some(30.0), Some(40.0), true),
                ],
            }],
            ..Default::default()
        };
        assert_eq!(trace_route(&state), vec![(40.0, 30.0)]);
    }

    #[test]
    fn map_uses_distinct_route_and_node_colors() {
        let state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false)],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![node("2.2.2.2", 2.0, Some(40.0), Some(120.0), false)],
                },
                TuiTraceHop {
                    ttl: 3,
                    nodes: vec![node("3.3.3.3", 3.0, Some(50.0), Some(130.0), true)],
                },
            ],
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_map(frame, &state, frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == "●" && cell.fg == INTERMEDIATE)
        );
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.fg == ROUTE && !matches!(cell.symbol(), "●" | "▲"))
        );
        assert_ne!(ROUTE, BORDER);
    }
    #[test]
    fn table_has_no_bullets_or_gap_rows_and_right_aligns_rtt() {
        let state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("2001:db8::1", 2.7, None, None, false)],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![],
                },
            ],
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!text.contains("●"));
        assert!(!text.contains("TTL"));
        assert!(text.contains("2.700 ms"));
        assert!(text.contains("*"));
    }

    #[test]
    fn long_ipv6_and_unknown_endpoint_keep_rtt_right_aligned() {
        let state = TraceState {
            hops: vec![TuiTraceHop {
                ttl: 1,
                nodes: vec![
                    node(
                        "2001:db8:abcd:1234:5678:9abc:def0:1234",
                        2.7,
                        None,
                        None,
                        false,
                    ),
                    node("1.2.3.4", 152.8, None, None, false),
                ],
            }],
            endpoint: Some(node("203.0.113.10", 52.8, None, None, true)),
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();
        terminal
            .draw(|frame| draw_hops(frame, &state, frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let lines: Vec<String> = (0..10)
            .map(|y| (0..40).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        assert!(lines[2].contains("..."));
        assert!(lines[2].ends_with("2.700 ms │"));
        assert!(lines[3].ends_with("152.800 ms │"));
        assert!(lines[4].contains('?'));
        assert!(lines[4].ends_with("52.800 ms │"));
    }

    #[test]
    fn navigation_scrolls_all_nodes_and_direct_endpoint() {
        let mut state = TraceState::default();
        let nodes = (0..30)
            .map(|index| node(&format!("192.0.2.{index}"), 1.0, None, None, false))
            .collect();
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![TuiTraceHop { ttl: 1, nodes }],
                sent_hops: 1,
                endpoint: Some(node("203.0.113.99", 52.8, None, None, true)),
            },
        );
        for _ in 0..35 {
            update_trace(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 30);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("203.0.113.99"));
    }

    #[test]
    fn mouse_hops_and_map_hit_tests_select_rows() {
        let mut state = TraceState {
            hops: vec![TuiTraceHop {
                ttl: 1,
                nodes: vec![
                    node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false),
                    node("2.2.2.2", 2.0, Some(30.0), Some(110.0), false),
                ],
            }],
            ..Default::default()
        };
        let area = Rect::new(0, 0, 120, 30);
        let (map_area, hops_area) = trace_areas(area);
        let hops = panel("Hops").inner(hops_area);
        assert_eq!(hit_test(&state, area, hops.x, hops.y), None);
        assert_eq!(hit_test(&state, area, hops.x, hops.y + 1), Some(0));
        assert_eq!(hit_test(&state, area, hops.x, hops.y + 2), Some(1));

        let locations: Vec<_> = state
            .hops
            .iter()
            .flat_map(|hop| hop.nodes.iter())
            .filter_map(|node| Some((node.longitude?, node.latitude?, node)))
            .collect();
        let cell = cell_dimensions();
        let map = panel("Map").inner(map_area);
        let view = map::view(&locations, map, cell.0 / cell.1);
        let marker = marker_cell(view.longitude(110.0), 30.0, view, map);
        assert_eq!(
            hit_test(&state, area, map.x + marker.0, map.y + marker.1),
            Some(0)
        );
        update_trace(
            &mut state,
            TuiEvent::Mouse {
                column: map.x + marker.0,
                row: map.y + marker.1,
                width: area.width,
                height: area.height,
            },
        );
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn selected_hops_use_reverse_video() {
        let state = TraceState {
            hops: vec![TuiTraceHop {
                ttl: 1,
                nodes: vec![node("1.1.1.1", 1.0, None, None, false)],
            }],
            ..Default::default()
        };
        let area = Rect::new(0, 0, 100, 20);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| draw_hops(frame, &state, frame.area()))
            .unwrap();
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
    fn destination_marker_wins_over_start_at_same_location() {
        let mut state = TraceState {
            hops: vec![TuiTraceHop {
                ttl: 1,
                nodes: vec![
                    node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false),
                    node("2.2.2.2", 2.0, Some(30.0), Some(110.0), true),
                ],
            }],
            ..Default::default()
        };
        state.selected = 1;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_map(frame, &state, frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == "▲" && cell.fg == DESTINATION)
        );
        assert!(!buffer.content().iter().any(|cell| cell.symbol() == "●"));
    }

    #[test]
    fn map_view_is_cached_until_locations_or_size_change() {
        let first = node("192.0.2.1", 1.0, Some(30.0), Some(110.0), false);
        let second = node("192.0.2.2", 2.0, Some(40.0), Some(120.0), false);
        let locations = [(110.0, 30.0, &first), (120.0, 40.0, &second)];
        let cache = std::cell::RefCell::new(None);
        let area = Rect::new(0, 0, 100, 30);
        let first_view = cached_map_view(&locations, area, 0.5, &cache);
        assert_eq!(cached_map_view(&locations, area, 0.5, &cache), first_view);

        let sentinel = map::View {
            x: [-10.0, 10.0],
            y: [-5.0, 5.0],
        };
        cache.borrow_mut().as_mut().unwrap().view = sentinel;
        assert_eq!(cached_map_view(&locations, area, 0.5, &cache), sentinel);
        assert_ne!(
            cached_map_view(&locations, Rect::new(0, 0, 80, 20), 0.5, &cache),
            sentinel
        );
    }

    #[test]
    fn marker_labels_match_their_braille_cells() {
        let view = map::View {
            x: [-180.0, 180.0],
            y: [-90.0, 90.0],
        };
        let area = Rect::new(0, 0, 120, 30);
        for (longitude, latitude) in [
            (-170.0, -70.0),
            (-30.0, -20.0),
            (0.0, 0.0),
            (45.0, 35.0),
            (170.0, 70.0),
        ] {
            let cell = marker_cell(longitude, latitude, view, area);
            let mut context = ratatui::widgets::canvas::Context::new(
                area.width,
                area.height,
                view.x,
                view.y,
                Marker::Braille,
            );
            let painter = ratatui::widgets::canvas::Painter::from(&mut context);
            let (dot_x, dot_y) = painter.get_point(longitude, latitude).unwrap();
            assert_eq!(
                (dot_x / 2, dot_y / 4),
                (usize::from(cell.0), usize::from(cell.1))
            );
            let (label_longitude, label_latitude) =
                marker_label_position(cell.0, cell.1, view, area);
            let label_cell = (
                ((label_longitude - view.x[0]) / (view.x[1] - view.x[0])
                    * f64::from(area.width - 1))
                .floor() as u16,
                ((view.y[1] - label_latitude) / (view.y[1] - view.y[0])
                    * f64::from(area.height - 1))
                .floor() as u16,
            );
            assert_eq!(label_cell, cell);
        }
    }

    #[test]
    fn selected_map_marker_blinks_without_hiding_other_nodes() {
        let mut state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false)],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![node("2.2.2.2", 2.0, Some(40.0), Some(120.0), false)],
                },
            ],
            ..Default::default()
        };
        let symbols = |state: &TraceState| {
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
            terminal
                .draw(|frame| draw_map(frame, state, frame.area()))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .filter(|cell| cell.symbol() == "●")
                .map(|cell| cell.symbol().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(symbols(&state).len(), 2);
        update_trace(&mut state, TuiEvent::Tick);
        assert_eq!(symbols(&state).len(), 1);
        update_trace(&mut state, TuiEvent::Tick);
        assert_eq!(symbols(&state).len(), 2);
    }

    #[test]
    fn selected_map_marker_has_same_color_ripple() {
        let state = TraceState {
            hops: vec![TuiTraceHop {
                ttl: 1,
                nodes: vec![node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false)],
            }],
            pulse: true,
            ripple_started_at: Some(Instant::now() - Duration::from_millis(450)),
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_map(frame, &state, frame.area()))
            .unwrap();
        assert!(terminal.backend().buffer().content().iter().any(|cell| {
            let Color::Rgb(red, green, blue) = cell.fg else {
                return false;
            };
            let ratios = [
                f64::from(red) / 52.0,
                f64::from(green) / 211.0,
                f64::from(blue) / 153.0,
            ];
            let brightest = ratios.into_iter().fold(f64::MIN, f64::max);
            let darkest = ratios.into_iter().fold(f64::MAX, f64::min);
            brightest < 0.95
                && brightest - darkest < 0.03
                && cell
                    .symbol()
                    .chars()
                    .any(|character| ('\u{2800}'..='\u{28ff}').contains(&character))
        }));
    }

    #[test]
    fn ripple_rings_use_two_phases_and_screen_radius() {
        let marker = MapMarker {
            priority: 1,
            longitude: 110.0,
            latitude: 30.0,
            symbol: "●",
            color: START,
            selected: true,
        };
        let view = map::View {
            x: [-10.0, 10.0],
            y: [-10.0, 10.0],
        };
        let area = Rect::new(0, 0, 100, 30);
        let started_at = Instant::now();
        let rings = ripple_rings(
            marker,
            started_at,
            started_at + Duration::from_millis(900),
            view,
            area,
            (1.0, 2.0),
        );
        assert_eq!(rings.len(), 3);
        assert!(
            rings
                .iter()
                .all(|(_, color)| *color == fade_color(START, 0.5))
        );
        let (radius_x, radius_y) = ripple_radius(view, area, (1.0, 2.0), 0.5);
        assert!(radius_x > 0.0);
        assert!(radius_y > radius_x);
    }

    #[test]
    fn flow_dashes_move_along_the_route_from_start_to_destination() {
        let route = [(0.0, 0.0), (10.0, 0.0), (20.0, 10.0)];
        let view = map::View {
            x: [-1.0, 21.0],
            y: [-1.0, 11.0],
        };
        let area = Rect::new(0, 0, 100, 30);
        let started_at = Instant::now();
        let first = flow_dashes(&route, Some(started_at), started_at, view, area, (1.0, 2.0));
        assert_eq!(first.len(), 1);
        assert!(first[0].0 < 1.0 && first[0].2 < 1.0);
        let later = flow_dashes(
            &route,
            Some(started_at),
            started_at + Duration::from_millis(800),
            view,
            area,
            (1.0, 2.0),
        );
        assert_eq!(later.len(), 1);
        assert_ne!(first[0], later[0]);
        let one_second = flow_dashes(
            &route,
            Some(started_at),
            started_at + Duration::from_secs(1),
            view,
            area,
            (1.0, 2.0),
        );
        assert_eq!(one_second.len(), 2);
        assert!(one_second[1].0 < 1.0 && one_second[1].2 < 1.0);
        assert!(
            flow_dashes(
                &route[..1],
                Some(started_at),
                started_at,
                view,
                area,
                (1.0, 2.0)
            )
            .is_empty()
        );
        assert!(flow_dashes(&route, None, started_at, view, area, (1.0, 2.0)).is_empty());
    }

    #[test]
    fn flow_speed_is_independent_of_route_length() {
        assert!((flow_pixels_per_second((1.0, 2.0)) - 12.0).abs() < 1e-9);
        assert!((flow_pixels_per_second((1.0, 4.0)) - 24.0).abs() < 1e-9);
    }

    #[test]
    fn route_has_moving_dashes() {
        let state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false)],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![node("2.2.2.2", 2.0, Some(40.0), Some(120.0), false)],
                },
            ],
            flow_started_at: Some(Instant::now() - Duration::from_millis(800)),
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_map(frame, &state, frame.area()))
            .unwrap();
        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .any(|cell| cell.fg == FLOW)
        );
    }

    #[test]
    fn trace_updates_start_and_preserve_flow_for_appended_routes() {
        let mut state = TraceState::default();
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false)],
                }],
                sent_hops: 1,
                endpoint: None,
            },
        );
        assert!(state.flow_started_at.is_none());
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![
                    TuiTraceHop {
                        ttl: 1,
                        nodes: vec![node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false)],
                    },
                    TuiTraceHop {
                        ttl: 2,
                        nodes: vec![node("2.2.2.2", 2.0, Some(40.0), Some(120.0), false)],
                    },
                ],
                sent_hops: 2,
                endpoint: None,
            },
        );
        let started_at = state.flow_started_at.expect("two route points start flow");
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![
                    TuiTraceHop {
                        ttl: 1,
                        nodes: vec![node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false)],
                    },
                    TuiTraceHop {
                        ttl: 2,
                        nodes: vec![node("2.2.2.2", 2.0, Some(40.0), Some(120.0), false)],
                    },
                    TuiTraceHop {
                        ttl: 3,
                        nodes: vec![node("3.3.3.3", 3.0, Some(50.0), Some(130.0), true)],
                    },
                ],
                sent_hops: 3,
                endpoint: None,
            },
        );
        assert_eq!(state.flow_started_at, Some(started_at));
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![
                    TuiTraceHop {
                        ttl: 1,
                        nodes: vec![node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false)],
                    },
                    TuiTraceHop {
                        ttl: 2,
                        nodes: vec![node("9.9.9.9", 9.0, Some(45.0), Some(125.0), false)],
                    },
                ],
                sent_hops: 2,
                endpoint: None,
            },
        );
        assert!(
            state
                .flow_started_at
                .is_some_and(|started| started > started_at)
        );
    }

    #[test]
    fn trace_updates_keep_the_selected_node_when_earlier_hops_expand() {
        let mut state = TraceState::default();
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![
                    TuiTraceHop {
                        ttl: 1,
                        nodes: vec![node("192.0.2.1", 1.0, None, None, false)],
                    },
                    TuiTraceHop {
                        ttl: 2,
                        nodes: vec![node("192.0.2.3", 2.0, None, None, false)],
                    },
                ],
                sent_hops: 2,
                endpoint: None,
            },
        );
        update_trace(&mut state, TuiEvent::Navigate(1));
        let ripple_started_at = Instant::now() - Duration::from_secs(1);
        state.ripple_started_at = Some(ripple_started_at);

        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![
                    TuiTraceHop {
                        ttl: 1,
                        nodes: vec![
                            node("192.0.2.1", 1.0, None, None, false),
                            node("192.0.2.2", 2.0, None, None, false),
                        ],
                    },
                    TuiTraceHop {
                        ttl: 2,
                        nodes: vec![node("192.0.2.3", 2.0, None, None, false)],
                    },
                ],
                sent_hops: 2,
                endpoint: None,
            },
        );

        assert_eq!(state.selected, 2);
        assert_eq!(selected_node(&state).unwrap().ip, "192.0.2.3");
        assert_eq!(state.ripple_started_at, Some(ripple_started_at));
    }

    #[test]
    fn changing_selection_restarts_ripple() {
        let mut state = TraceState {
            hops: vec![TuiTraceHop {
                ttl: 1,
                nodes: vec![
                    node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false),
                    node("2.2.2.2", 2.0, Some(40.0), Some(120.0), false),
                ],
            }],
            ..Default::default()
        };
        let hops = state.hops.clone();
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops,
                sent_hops: 1,
                endpoint: None,
            },
        );
        let old_start = Instant::now() - Duration::from_secs(1);
        state.ripple_started_at = Some(old_start);
        update_trace(&mut state, TuiEvent::Navigate(1));
        assert!(
            state
                .ripple_started_at
                .is_some_and(|started_at| started_at > old_start)
        );
    }

    #[test]
    fn title_shows_domain_with_ip_without_repeating_an_ip_target() {
        assert_eq!(
            trace_target_label("google.com", "142.251.34.206"),
            "google.com (142.251.34.206)"
        );
        assert_eq!(trace_target_label("1.2.3.4", "1.2.3.4"), "1.2.3.4");
        let state = TraceState {
            target: "google.com".into(),
            target_ip: "142.251.34.206".into(),
            protocol: "ICMP".into(),
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        let header: String = (0..120)
            .map(|column| buffer[(column, 1)].symbol())
            .collect();
        assert!(!header.contains("PINGX"));
        assert!(header.contains("TRACEROUTE"));
        assert!(header.contains("google.com (142.251.34.206)"));
        assert!(buffer.content().iter().any(|cell| cell.symbol() == "T"
            && cell.fg == PRIMARY
            && cell.modifier.contains(Modifier::BOLD)));
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(!text.contains("Ctrl+C"));
    }
}
