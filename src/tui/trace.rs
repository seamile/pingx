use super::*;
use map_effect::{
    Marker as EffectMarker, marker_cell, marker_display_position, marker_label_position,
    ripple_rings, screen_units_per_pixel, selected_marker_visible,
};
use ratatui::layout::{Alignment, Constraint, Layout};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine, Points};
use ratatui::widgets::{Cell, Row, Table, TableState};

const FLOW_ROWS_PER_SEC: f64 = 6.0;
const FLOW_SPAWN_INTERVAL_SECS: f64 = 1.0;
const DRAW_MIN_SECS: f64 = 0.5;
const DRAW_MAX_SECS: f64 = 1.0;
const DRAW_DISTANCE_CAP_KM: f64 = 18_000.0;
const EARTH_RADIUS_KM: f64 = 6_371.008_8;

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

fn selected_location(state: &TraceState) -> Option<&str> {
    if row_count(state) == 0 {
        return None;
    }
    Some(match selected_node(state) {
        Some(node) => {
            if node
                .ip
                .parse()
                .ok()
                .is_some_and(crate::geoip::is_internal_ip)
            {
                "internal node"
            } else {
                node.location.as_deref().unwrap_or("unknown location")
            }
        }
        None => "timeout",
    })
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
        &[
            ("↑/↓", "select hop"),
            ("p", "ping"),
            ("g", "geoip"),
            ("q/esc", "quit"),
        ],
    );
    state.notifications.draw(frame);
}

fn draw_map(frame: &mut Frame, state: &TraceState, area: ratatui::layout::Rect) {
    draw_map_at(frame, state, area, Instant::now());
}

fn draw_map_at(frame: &mut Frame, state: &TraceState, area: Rect, now: Instant) {
    let block = panel("Map");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let cell = cell_dimensions();
    let projection = project_nodes(state, inner, cell.0 / cell.1);
    let view = projection.view;
    let route = projection.route;
    let animated_len = projection.animated_len;
    map::draw_base(frame, inner, view, &state.map_cache);
    let pulse = state.pulse;
    let ripple_started_at = state.ripple_started_at;
    let mut markers = BTreeMap::new();
    for (index, node, longitude, latitude) in projection.nodes {
        let (column, row) = marker_cell(longitude, latitude, view, inner);
        let is_start = route.first() == Some(&(longitude, latitude));
        let is_selected = state.selected == index;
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
            latitude,
            symbol,
            color,
            selected: false,
        });
        if priority > marker.priority {
            marker.priority = priority;
            marker.longitude = longitude;
            marker.latitude = latitude;
            marker.symbol = symbol;
            marker.color = color;
        }
        marker.selected |= is_selected;
    }
    let ripple_marker = markers.values().find(|marker| marker.selected).copied();
    let ripples = ripple_marker
        .zip(ripple_started_at)
        .map(|(marker, started_at)| {
            ripple_rings(
                EffectMarker {
                    longitude: marker.longitude,
                    latitude: marker.latitude,
                    color: marker.color,
                },
                started_at,
                now,
                view,
                inner,
                cell,
            )
        })
        .unwrap_or_default();
    let projected_route: Vec<_> = route[..animated_len]
        .iter()
        .map(|&(longitude, latitude)| marker_display_position(longitude, latitude, view, inner))
        .collect();
    let (displayed_route, flow_started_at) = match state.flow_phase {
        TraceFlowPhase::Probing => (Vec::new(), None),
        TraceFlowPhase::Drawing {
            from,
            to,
            started_at,
            duration,
        } => {
            let elapsed = now.saturating_duration_since(started_at);
            let progress = eased_drawing_progress(elapsed.as_secs_f64() / duration.as_secs_f64());
            let mut shown = projected_route[..from].to_vec();
            shown.extend(drawn_route(
                &projected_route[from..=to],
                progress,
                view,
                inner,
                cell,
            ));
            (shown, None)
        }
        TraceFlowPhase::Waiting => (projected_route.clone(), None),
        TraceFlowPhase::Flowing { started_at } => (projected_route.clone(), Some(started_at)),
    };
    let moving_dashes = flow_dashes(&projected_route, flow_started_at, now, view, inner, cell);
    frame.render_widget(
        Canvas::default()
            .x_bounds(view.x)
            .y_bounds(view.y)
            .paint(move |context| {
                for pair in displayed_route.windows(2) {
                    context.draw(&CanvasLine {
                        x1: pair[0].0,
                        y1: pair[0].1,
                        x2: pair[1].0,
                        y2: pair[1].1,
                        color: ROUTE,
                    });
                }
                for (x1, y1, x2, y2) in &moving_dashes {
                    context.draw(&CanvasLine {
                        x1: *x1,
                        y1: *y1,
                        x2: *x2,
                        y2: *y2,
                        color: FLOW,
                    });
                }
                for (points, color) in &ripples {
                    context.draw(&Points::new(points, *color));
                }
                for ((column, row), marker) in &markers {
                    if marker.selected && !selected_marker_visible(pulse) {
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
    if let Some(location) = selected_location(state) {
        location::draw(frame, location, area);
    }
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
        let x1 = pair[0].0;
        let x2 = pair[1].0;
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

pub(super) fn drawing_duration(route: &[(f64, f64)]) -> Duration {
    let distance = route
        .windows(2)
        .map(|pair| great_circle_distance_km(pair[0], pair[1]))
        .sum::<f64>();
    let scaled = (distance / DRAW_DISTANCE_CAP_KM).clamp(0.0, 1.0).sqrt();
    Duration::from_secs_f64(DRAW_MIN_SECS + (DRAW_MAX_SECS - DRAW_MIN_SECS) * scaled)
}

fn great_circle_distance_km(from: (f64, f64), to: (f64, f64)) -> f64 {
    let from_latitude = from.1.to_radians();
    let to_latitude = to.1.to_radians();
    let latitude_delta = to_latitude - from_latitude;
    let longitude_delta = (to.0 - from.0).to_radians();
    let haversine = (latitude_delta / 2.0).sin().powi(2)
        + from_latitude.cos() * to_latitude.cos() * (longitude_delta / 2.0).sin().powi(2);
    2.0 * haversine.clamp(0.0, 1.0).sqrt().asin() * EARTH_RADIUS_KM
}

fn eased_drawing_progress(progress: f64) -> f64 {
    let progress = progress.clamp(0.0, 1.0);
    if progress <= 0.1 {
        5.0 * progress * progress / 0.9
    } else if progress >= 0.9 {
        1.0 - 5.0 * (1.0 - progress).powi(2) / 0.9
    } else {
        (progress - 0.05) / 0.9
    }
}

pub(super) fn drawn_route(
    route: &[(f64, f64)],
    progress: f64,
    view: map::View,
    area: Rect,
    cell: (f64, f64),
) -> Vec<(f64, f64)> {
    if route.len() < 2 || progress <= 0.0 {
        return route.first().copied().into_iter().collect();
    }
    if progress >= 1.0 {
        return route.to_vec();
    }

    let (x_units_per_pixel, y_units_per_pixel) = screen_units_per_pixel(view, area, cell);
    let lengths = route
        .windows(2)
        .map(|pair| {
            ((pair[1].0 - pair[0].0) / x_units_per_pixel)
                .hypot((pair[1].1 - pair[0].1) / y_units_per_pixel)
        })
        .collect::<Vec<_>>();
    let total_length = lengths.iter().sum::<f64>();
    if total_length <= 0.0 {
        return route.first().copied().into_iter().collect();
    }

    let target = progress.clamp(0.0, 1.0) * total_length;
    let mut travelled = 0.0;
    let mut drawn = vec![route[0]];
    for (pair, &length) in route.windows(2).zip(&lengths) {
        if length <= 0.0 {
            continue;
        }
        if travelled + length <= target {
            drawn.push(pair[1]);
            travelled += length;
            continue;
        }
        let fraction = ((target - travelled) / length).clamp(0.0, 1.0);
        drawn.push((
            pair[0].0 + (pair[1].0 - pair[0].0) * fraction,
            pair[0].1 + (pair[1].1 - pair[0].1) * fraction,
        ));
        break;
    }
    drawn
}

fn flow_pixels_per_second(cell: (f64, f64)) -> f64 {
    FLOW_ROWS_PER_SEC * cell.1
}

#[cfg(test)]
fn trace_route(state: &TraceState) -> Vec<(f64, f64)> {
    route_positions(&trace_route_nodes(state))
}

fn route_positions(nodes: &[(u16, &TuiTraceNode)]) -> Vec<(f64, f64)> {
    let mut route: Vec<_> = nodes
        .iter()
        .filter_map(|(_, node)| Some((node.longitude?, node.latitude?)))
        .collect();
    map::unwrap_route(&mut route);
    route
}

pub(super) fn animated_route(state: &TraceState) -> Vec<(f64, f64)> {
    let nodes = trace_route_nodes(state);
    route_positions(&nodes[..animated_len(state, &nodes)])
}

fn animated_len(state: &TraceState, nodes: &[(u16, &TuiTraceNode)]) -> usize {
    if state.probe_finished {
        return nodes.len();
    }
    state.settled_hops.map_or(0, |ttl| {
        nodes.partition_point(|(step, _)| *step <= u16::from(ttl))
    })
}

fn trace_route_nodes(state: &TraceState) -> Vec<(u16, &TuiTraceNode)> {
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
        let (Some(_), Some(_)) = (node.longitude, node.latitude) else {
            if destination.is_some() {
                break;
            }
            continue;
        };
        route.push((u16::from(hop.ttl), node));
    }
    if let Some(endpoint) = state
        .endpoint
        .as_ref()
        .filter(|node| node.latitude.is_some() && node.longitude.is_some())
    {
        route.push((256, endpoint));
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
    let cell = cell_dimensions();
    let projection = project_nodes(state, map, cell.0 / cell.1);
    let clicked = (column - map.x, row - map.y);
    projection
        .nodes
        .into_iter()
        .find_map(|(index, _, longitude, latitude)| {
            (marker_cell(longitude, latitude, projection.view, map) == clicked).then_some(index)
        })
}

struct Projection<'a> {
    view: map::View,
    route: Vec<(f64, f64)>,
    animated_len: usize,
    nodes: Vec<(usize, &'a TuiTraceNode, f64, f64)>,
}

fn project_nodes(state: &TraceState, area: Rect, ratio: f64) -> Projection<'_> {
    let main = trace_route_nodes(state);
    let route = route_positions(&main);
    let mut nodes = Vec::new();
    let mut row = 0;
    for hop in &state.hops {
        for (offset, node) in hop.nodes.iter().enumerate() {
            if let (Some(longitude), Some(latitude)) = (node.longitude, node.latitude) {
                nodes.push((row + offset, node, longitude, latitude));
            }
        }
        row += hop.nodes.len().max(1);
    }
    if let Some(node) = &state.endpoint
        && let (Some(longitude), Some(latitude)) = (node.longitude, node.latitude)
    {
        nodes.push((row, node, longitude, latitude));
    }
    let locations: Vec<_> = nodes
        .iter()
        .map(|&(_, node, longitude, latitude)| (longitude, latitude, node.country.as_deref()))
        .collect();
    let view = map::cached_route_view(&route, &locations, area, ratio, &state.map_view_cache);
    let mut next = 0;
    for (_, node, longitude, _) in &mut nodes {
        if main
            .get(next)
            .is_some_and(|(_, primary)| std::ptr::eq(*primary, *node))
        {
            *longitude = route[next].0;
            next += 1;
        } else {
            *longitude = view.longitude(*longitude);
        }
    }
    Projection {
        view,
        route,
        animated_len: animated_len(state, &main),
        nodes,
    }
}

pub(super) fn contains_hops(area: Rect, column: u16, row: u16) -> bool {
    let hops = trace_layout(area).hops;
    hops.contains((column, row).into())
}

fn draw_hops(frame: &mut Frame, state: &TraceState, area: ratatui::layout::Rect) {
    let block = panel(format!("Hops ({} / {})", state.sent_hops, state.max_hops));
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
            location: None,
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
    fn trace_updates_sort_hops_by_ttl_before_drawing_route() {
        let mut state = TraceState::default();
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: vec![
                    TuiTraceHop {
                        ttl: 30,
                        nodes: vec![node("165.154.243.34", 1.0, Some(25.03), Some(121.56), true)],
                    },
                    TuiTraceHop {
                        ttl: 18,
                        nodes: vec![node("101.237.245.5", 2.0, Some(31.23), Some(121.47), false)],
                    },
                ],
                sent_hops: 30,
                settled_hops: Some(30),
                endpoint: None,
            },
        );

        assert_eq!(
            state.hops.iter().map(|hop| hop.ttl).collect::<Vec<_>>(),
            [18, 30]
        );
        assert_eq!(trace_route(&state), vec![(121.47, 31.23), (121.56, 25.03)]);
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
            flow_phase: TraceFlowPhase::Flowing {
                started_at: Instant::now(),
            },
            probe_finished: true,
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
                settled_hops: Some(1),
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
        let map_locations = locations
            .iter()
            .map(|(longitude, latitude, node)| (*longitude, *latitude, node.country.as_deref()))
            .collect::<Vec<_>>();
        let cell = cell_dimensions();
        let map = panel("Map").inner(map_area);
        let route = trace_route(&state);
        let view = map::cached_route_view(
            &route,
            &map_locations,
            map,
            cell.0 / cell.1,
            &state.map_view_cache,
        );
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
    fn wheel_navigates_only_while_over_the_hops_panel() {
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
        let area = Rect::new(0, 0, 120, 30);
        let hops = trace_layout(area).hops;
        update_trace(
            &mut state,
            TuiEvent::Scroll {
                column: hops.x,
                row: hops.y + 1,
                width: area.width,
                height: area.height,
                delta: 1,
            },
        );
        assert_eq!(state.selected, 1);
        update_trace(
            &mut state,
            TuiEvent::Scroll {
                column: hops.x,
                row: hops.y + 1,
                width: area.width,
                height: area.height,
                delta: 1,
            },
        );
        assert_eq!(state.selected, 1);
        update_trace(
            &mut state,
            TuiEvent::Scroll {
                column: hops.x.saturating_sub(1),
                row: hops.y + 1,
                width: area.width,
                height: area.height,
                delta: -1,
            },
        );
        assert_eq!(state.selected, 1);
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
        let locations = [
            (110.0, 30.0, first.country.as_deref()),
            (120.0, 40.0, second.country.as_deref()),
        ];
        let cache = std::cell::RefCell::new(None);
        let area = Rect::new(0, 0, 100, 30);
        let route = [(110.0, 30.0), (120.0, 40.0)];
        let first_view = map::cached_route_view(&route, &locations, area, 0.5, &cache);
        assert_eq!(
            map::cached_route_view(&route, &locations, area, 0.5, &cache),
            first_view
        );

        let sentinel = map::View {
            x: [-10.0, 10.0],
            y: [-5.0, 5.0],
        };
        cache.borrow_mut().as_mut().unwrap().view = sentinel;
        assert_eq!(
            map::cached_route_view(&route, &locations, area, 0.5, &cache),
            sentinel
        );
        assert_ne!(
            map::cached_route_view(&route, &locations, Rect::new(0, 0, 80, 20), 0.5, &cache),
            sentinel
        );
        let reversed_route = [(120.0, 40.0), (110.0, 30.0)];
        map::cached_route_view(&reversed_route, &locations, area, 0.5, &cache);
        assert_eq!(cache.borrow().as_ref().unwrap().route, reversed_route);
    }

    #[test]
    fn map_view_stays_stable_while_appended_nodes_fit() {
        let locations = [(110.0, 30.0, None), (120.0, 40.0, None)];
        let route = [(110.0, 30.0), (120.0, 40.0)];
        let cache = std::cell::RefCell::new(None);
        let area = Rect::new(0, 0, 100, 30);
        let first = map::cached_route_view(&route, &locations, area, 0.5, &cache);

        let appended_locations = [
            (110.0, 30.0, None),
            (120.0, 40.0, None),
            (115.0, 35.0, None),
        ];
        let appended_route = [(110.0, 30.0), (120.0, 40.0), (115.0, 35.0)];
        assert_eq!(
            map::cached_route_view(&appended_route, &appended_locations, area, 0.5, &cache),
            first
        );
        assert_eq!(cache.borrow().as_ref().unwrap().route, appended_route);

        let outside_locations = [
            (110.0, 30.0, None),
            (120.0, 40.0, None),
            (160.0, 70.0, None),
        ];
        let outside_route = [(110.0, 30.0), (120.0, 40.0), (160.0, 70.0)];
        assert_ne!(
            map::cached_route_view(&outside_route, &outside_locations, area, 0.5, &cache),
            first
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
    fn drawing_duration_is_bounded_and_grows_with_route_length() {
        let stopped = [(0.0, 0.0), (0.0, 0.0)];
        let nearby = [(0.0, 0.0), (1.0, 0.0)];
        let long = [(0.0, 0.0), (0.0, 90.0), (0.0, 0.0), (0.0, 90.0)];
        let stopped_duration = drawing_duration(&stopped);
        let nearby_duration = drawing_duration(&nearby);
        let long_duration = drawing_duration(&long);
        assert_eq!(stopped_duration, Duration::from_millis(500));
        assert!(nearby_duration > stopped_duration);
        assert!(nearby_duration < long_duration);
        assert_eq!(long_duration, Duration::from_secs(2));
    }

    #[test]
    fn drawing_progress_eases_and_follows_screen_length() {
        assert_eq!(eased_drawing_progress(0.0), 0.0);
        assert!((eased_drawing_progress(0.1) - 0.05 / 0.9).abs() < 1e-9);
        assert_eq!(eased_drawing_progress(0.5), 0.5);
        assert!((eased_drawing_progress(0.9) - 0.85 / 0.9).abs() < 1e-9);
        assert_eq!(eased_drawing_progress(1.0), 1.0);

        let route = [(0.0, 0.0), (10.0, 0.0), (20.0, 10.0)];
        let view = map::View {
            x: [-1.0, 21.0],
            y: [-1.0, 11.0],
        };
        let area = Rect::new(0, 0, 100, 30);
        assert_eq!(drawn_route(&route, 0.0, view, area, (1.0, 2.0)), [route[0]]);
        let quarter = drawn_route(&route, 0.25, view, area, (1.0, 2.0));
        assert_eq!(quarter.len(), 2);
        assert!(quarter[1].0 > 0.0 && quarter[1].0 < 10.0);
        assert_eq!(drawn_route(&route, 1.0, view, area, (1.0, 2.0)), route);
    }

    #[test]
    fn probing_hides_the_route_until_drawing_completes() {
        let route = [
            node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false),
            node("2.2.2.2", 2.0, Some(40.0), Some(120.0), true),
        ];
        let hops = vec![
            TuiTraceHop {
                ttl: 1,
                nodes: vec![route[0].clone()],
            },
            TuiTraceHop {
                ttl: 2,
                nodes: vec![route[1].clone()],
            },
        ];
        let route_colors = |state: &TraceState| {
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
            terminal
                .draw(|frame| draw_map(frame, state, frame.area()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            (
                buffer.content().iter().any(|cell| cell.fg == ROUTE),
                buffer.content().iter().any(|cell| cell.fg == FLOW),
            )
        };

        let probing = TraceState {
            hops: hops.clone(),
            ..Default::default()
        };
        assert_eq!(route_colors(&probing), (false, false));

        let drawing = TraceState {
            hops: hops.clone(),
            settled_hops: Some(2),
            flow_phase: TraceFlowPhase::Drawing {
                from: 0,
                to: 1,
                started_at: Instant::now() - Duration::from_millis(500),
                duration: Duration::from_secs(1),
            },
            ..Default::default()
        };
        assert_eq!(route_colors(&drawing), (true, false));

        let flowing = TraceState {
            hops,
            probe_finished: true,
            flow_phase: TraceFlowPhase::Flowing {
                started_at: Instant::now() - Duration::from_millis(800),
            },
            ..Default::default()
        };
        assert_eq!(route_colors(&flowing), (true, true));
    }

    #[test]
    fn route_has_moving_dashes() {
        let state = TraceState {
            probe_finished: true,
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
            flow_phase: TraceFlowPhase::Flowing {
                started_at: Instant::now() - Duration::from_millis(800),
            },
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
    fn southeast_asia_stays_regional_and_markers_match_clicks() {
        let mut state = TraceState::default();
        let mut hops = Vec::new();
        for (ttl, country, longitude, latitude) in [
            (1, "CN", 116.4074, 39.9042),
            (2, "CN", 113.2644, 23.1291),
            (3, "SG", 103.8198, 1.3521),
            (4, "MY", 101.6869, 3.1390),
        ] {
            let mut primary = node("hop", 1.0, Some(latitude), Some(longitude), ttl == 4);
            primary.country = Some(country.into());
            let mut nodes = vec![primary];
            if ttl == 2 {
                let mut extra = nodes[0].clone();
                extra.rtt_ms = 5.0;
                extra.longitude = Some(116.408);
                nodes.push(extra);
            }
            hops.push(TuiTraceHop { ttl, nodes });
            update_trace(
                &mut state,
                TuiEvent::TraceUpdate {
                    hops: hops.clone(),
                    sent_hops: ttl,
                    settled_hops: Some(ttl),
                    endpoint: None,
                },
            );
            let view = project_nodes(&state, Rect::new(0, 0, 100, 32), 0.5).view;
            assert!(view.x[1] - view.x[0] < 120.0, "{view:?}");
        }
        update_trace(&mut state, TuiEvent::Finished(None));
        let wide = project_nodes(&state, Rect::new(0, 0, 180, 10), 0.5).view;
        assert!(wide.x[1] - wide.x[0] <= 360.0);
        state.flow_phase = TraceFlowPhase::Flowing {
            started_at: Instant::now() - Duration::from_millis(650),
        };
        for (width, height) in [(120, 40), (160, 50)] {
            let mut terminal =
                Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
            let area = Rect::new(0, 0, width, height);
            let inner = panel("Map").inner(trace_layout(area).map);
            let buffer = terminal.backend().buffer();
            let mut destinations = Vec::new();
            for row in inner.y..inner.bottom() {
                for column in inner.x..inner.right() {
                    let cell = &buffer[(column, row)];
                    if cell.symbol() == "▲" {
                        destinations.push((column, row));
                    }
                    if column == inner.x || column == inner.right() - 1 {
                        assert!(!matches!(cell.fg, ROUTE | FLOW));
                    }
                }
            }
            assert_eq!(destinations.len(), 1);
            let (column, row) = destinations[0];
            assert_eq!(hit_test(&state, area, column, row), Some(4));
            let view = state.map_view_cache.borrow().as_ref().unwrap().view;
            assert!(view.x[0] > 60.0 && view.x[1] < 160.0, "{view:?}");
        }
    }

    #[test]
    fn unsettled_hops_block_the_route_until_they_are_resolved() {
        let update = |shanghai, taiwan, settled_hops| TuiEvent::TraceUpdate {
            hops: vec![
                TuiTraceHop {
                    ttl: 17,
                    nodes: vec![node("start", 1.0, Some(31.23), Some(101.0), false)],
                },
                TuiTraceHop {
                    ttl: 18,
                    nodes: shanghai,
                },
                TuiTraceHop {
                    ttl: 30,
                    nodes: taiwan,
                },
            ],
            sent_hops: 30,
            settled_hops,
            endpoint: None,
        };
        let shanghai = vec![node("shanghai", 2.0, Some(31.23), Some(121.47), false)];
        let taiwan = vec![node("taiwan", 1.0, Some(25.03), Some(121.56), true)];
        for shanghai_first in [true, false] {
            let mut state = TraceState::default();
            let first = if shanghai_first {
                update(shanghai.clone(), vec![], Some(17))
            } else {
                update(vec![], taiwan.clone(), Some(17))
            };
            update_trace(&mut state, first);
            update_trace(
                &mut state,
                update(shanghai.clone(), taiwan.clone(), Some(17)),
            );
            assert_eq!(state.flow_phase, TraceFlowPhase::Probing);

            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
            terminal
                .draw(|frame| draw_map(frame, &state, frame.area()))
                .unwrap();
            let cells = terminal.backend().buffer().content();
            assert!(cells.iter().any(|cell| cell.symbol() == "▲"));
            assert!(!cells.iter().any(|cell| cell.fg == ROUTE));

            update_trace(
                &mut state,
                update(shanghai.clone(), taiwan.clone(), Some(18)),
            );
            let TraceFlowPhase::Drawing {
                from: 0,
                to: 1,
                started_at,
                duration,
            } = state.flow_phase
            else {
                panic!("expected the line to draw to Shanghai first");
            };
            let ends_at = started_at + duration;
            update_trace(
                &mut state,
                update(shanghai.clone(), taiwan.clone(), Some(30)),
            );
            terminal
                .draw(|frame| draw_map_at(frame, &state, frame.area(), ends_at))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let (_, destination_row) = (0..40)
                .flat_map(|row| (0..120).map(move |column| (column, row)))
                .find(|&position| buffer[position].symbol() == "▲")
                .expect("destination remains visible");
            assert!(buffer.content().iter().any(|cell| cell.fg == ROUTE));
            assert!((0..120).all(|column| buffer[(column, destination_row - 1)].fg != ROUTE));
            advance_trace_animation(&mut state, ends_at);
            assert!(matches!(
                state.flow_phase,
                TraceFlowPhase::Drawing { from: 1, to: 2, .. }
            ));
            assert_eq!(
                trace::animated_route(&state),
                [(101.0, 31.23), (121.47, 31.23), (121.56, 25.03)]
            );
        }

        let mut legacy = TraceState::default();
        update_trace(&mut legacy, update(shanghai, taiwan, None));
        assert_eq!(legacy.flow_phase, TraceFlowPhase::Probing);
        update_trace(&mut legacy, TuiEvent::Finished(None));
        assert!(matches!(
            legacy.flow_phase,
            TraceFlowPhase::Drawing { from: 0, to: 2, .. }
        ));
    }

    #[test]
    fn trace_draws_as_nodes_arrive_and_keeps_the_prefix() {
        let mut state = TraceState::default();
        let update = |longitudes: &[f64]| TuiEvent::TraceUpdate {
            hops: longitudes
                .iter()
                .enumerate()
                .map(|(index, &longitude)| TuiTraceHop {
                    ttl: index as u8 + 1,
                    nodes: vec![node("hop", 1.0, Some(20.0), Some(longitude), false)],
                })
                .collect(),
            sent_hops: longitudes.len() as u8,
            settled_hops: Some(longitudes.len() as u8),
            endpoint: None,
        };
        update_trace(&mut state, update(&[116.4]));
        assert_eq!(state.flow_phase, TraceFlowPhase::Probing);
        update_trace(&mut state, update(&[116.4, 113.3]));
        let first = state.flow_phase;
        let TraceFlowPhase::Drawing {
            started_at,
            duration,
            ..
        } = first
        else {
            panic!()
        };
        update_trace(&mut state, update(&[116.4, 113.3, 103.82]));
        assert_eq!(state.flow_phase, first);
        advance_trace_animation(&mut state, started_at + duration);
        assert!(matches!(
            state.flow_phase,
            TraceFlowPhase::Drawing { from: 1, to: 2, .. }
        ));
        advance_trace_animation(&mut state, started_at + Duration::from_secs(6));
        assert_eq!(state.flow_phase, TraceFlowPhase::Waiting);
        update_trace(&mut state, update(&[116.4, 113.3, 103.82, 101.69]));
        let last = state.flow_phase;
        assert!(matches!(
            last,
            TraceFlowPhase::Drawing { from: 2, to: 3, .. }
        ));
        update_trace(&mut state, TuiEvent::Finished(None));
        assert_eq!(state.flow_phase, last);
        advance_trace_animation(&mut state, Instant::now() + Duration::from_secs(4));
        assert!(matches!(state.flow_phase, TraceFlowPhase::Flowing { .. }));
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
                settled_hops: Some(2),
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
                settled_hops: Some(2),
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
                settled_hops: Some(1),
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

    #[test]
    fn map_title_is_plain_and_hops_title_carries_the_hop_count() {
        let state = TraceState {
            protocol: "ICMP".into(),
            sent_hops: 16,
            max_hops: 32,
            hops: vec![TuiTraceHop {
                ttl: 1,
                nodes: vec![node("1.1.1.1", 1.0, None, None, false)],
            }],
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Hops (16 / 32)"));
        assert!(!text.contains("16/32 hops"));
    }

    #[test]
    fn map_shows_the_selected_node_location_and_timeout_for_missing_hops() {
        let mut located = node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false);
        located.location = Some("Guangzhou, Guangdong, China".into());
        let mut state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![located],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![],
                },
            ],
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Guangzhou, Guangdong, China"));

        state.selected = 1;
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("timeout"));
        assert!(!text.contains("unknown location"));
    }

    #[test]
    fn map_hides_the_location_when_there_are_no_rows() {
        let state = TraceState::default();
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!text.contains("timeout"));
        assert!(!text.contains("unknown location"));
    }
}
