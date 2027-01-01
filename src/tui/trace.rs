use super::*;
use map_effect::{
    Marker as EffectMarker, marker_cell, marker_display_position, marker_label_position,
    ripple_rings, screen_units_per_pixel, selected_marker_visible,
};
use ratatui::layout::{Alignment, Constraint, Layout};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine, Painter, Points, Shape};
use ratatui::widgets::{Cell, Row, Table, TableState};

const FLOW_ROWS_PER_SEC: f64 = 21.0;
const FLOW_SPAWN_INTERVAL_SECS: f64 = 0.6;
const FLOW_LENGTH_MULTIPLIER: f64 = 4.0;
const DRAW_MIN_SECS: f64 = 0.1;
const DRAW_MAX_SECS: f64 = 0.3;
const DRAW_DISTANCE_CAP_KM: f64 = 18_000.0;
const EARTH_RADIUS_KM: f64 = 6_371.008_8;
const TRACE_SHORTCUTS: &[(&str, &str)] = &[
    ("↑/↓", "select hop"),
    ("p", "ping"),
    ("g", "geoip"),
    ("F2", "config"),
    ("q", "quit"),
];

#[derive(Clone, Copy)]
struct MapMarker {
    priority: u8,
    longitude: f64,
    latitude: f64,
    symbol: &'static str,
    color: Color,
    selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FlowSegment {
    from: (f64, f64),
    to: (f64, f64),
    length: f64,
}

#[derive(Debug, PartialEq)]
struct FlowDash {
    segment: FlowSegment,
    start: f64,
    end: f64,
}

struct TraceLayout {
    portrait: bool,
    header: Rect,
    map: Rect,
    hops: Rect,
    statistics: Option<Rect>,
    footer: Rect,
}

type HopRow = (Option<String>, String, String);

struct TracePanes {
    rows: [Vec<HopRow>; 2],
}

impl TracePanes {
    fn new(state: &TraceState) -> Self {
        let groups = hop_groups(state);
        let split = groups.len().div_ceil(2);
        let mut rows: [Vec<HopRow>; 2] = [Vec::new(), Vec::new()];
        for (index, group) in groups.into_iter().enumerate() {
            rows[usize::from(index >= split)].extend(group);
        }
        Self { rows }
    }

    fn row_counts(&self) -> [usize; 2] {
        [self.rows[0].len(), self.rows[1].len()]
    }

    fn locate(&self, global: usize) -> Option<(usize, usize)> {
        let left = self.rows[0].len();
        if global < left {
            Some((0, global))
        } else if global < left + self.rows[1].len() {
            Some((1, global - left))
        } else {
            None
        }
    }

    fn global_index(&self, pane: usize, row: usize) -> Option<usize> {
        if pane >= self.rows.len() {
            return None;
        }
        (row < self.rows[pane].len()).then_some(if pane == 0 {
            row
        } else {
            self.rows[0].len() + row
        })
    }
}

fn trace_layout(area: Rect, live: bool, pane_rows: [usize; 2]) -> TraceLayout {
    let area = viewport(area);
    let footer_height = footer_height(TRACE_SHORTCUTS, area.width);
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(footer_height),
    ])
    .areas(area);
    let [content, horizontal_hops] =
        Layout::horizontal([Constraint::Min(0), Constraint::Percentage(LIST_PANEL_WIDTH)])
            .areas(body);
    let horizontal_stats_height = if live {
        ping::STAT_PANEL_HEIGHT * ping::statistics_rows(content.width, false)
    } else {
        0
    };
    let [horizontal_map, horizontal_statistics] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(horizontal_stats_height),
    ])
    .areas(content);
    let portrait = horizontal_hops.width < MIN_LIST_PANEL_WIDTH || is_portrait(horizontal_map);
    let (map, hops, statistics) = if portrait {
        let stats_height = if live { 2 * ping::STAT_PANEL_HEIGHT } else { 0 };
        let max_rows = pane_rows.into_iter().max().unwrap_or(0);
        let hops_height =
            targets::height_for_rows(max_rows).min(body.height.saturating_sub(stats_height + 4));
        let [hops, map, statistics] = Layout::vertical([
            Constraint::Length(hops_height),
            Constraint::Min(0),
            Constraint::Length(stats_height),
        ])
        .areas(body);
        (map, hops, statistics)
    } else {
        (horizontal_map, horizontal_hops, horizontal_statistics)
    };
    TraceLayout {
        portrait,
        header,
        map,
        hops,
        statistics: live.then_some(statistics),
        footer,
    }
}

fn trace_layout_for(state: &TraceState, area: Rect) -> TraceLayout {
    trace_layout(area, state.live, TracePanes::new(state).row_counts())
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

pub(super) fn selected_row_ttl(state: &TraceState) -> Option<u8> {
    let mut row = 0;
    for hop in &state.hops {
        let next_row = row + hop.nodes.len().max(1);
        if (row..next_row).contains(&state.selected) {
            return Some(hop.ttl);
        }
        row = next_row;
    }
    None
}

pub(super) fn row_for_ttl(state: &TraceState, ttl: u8) -> Option<usize> {
    let mut row = 0;
    for hop in &state.hops {
        if hop.ttl == ttl {
            return Some(row);
        }
        row += hop.nodes.len().max(1);
    }
    None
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
    let panes = TracePanes::new(state);
    let layout = trace_layout(frame.area(), state.live, panes.row_counts());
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
    if let Some(area) = layout.statistics {
        let (stats, settled) = selected_row_ttl(state)
            .and_then(|ttl| {
                state
                    .live_hops
                    .get(&ttl)
                    .map(|hop| (hop.stats, hop.settled))
            })
            .or_else(|| {
                (state.endpoint.is_some() && state.selected == row_count(state).saturating_sub(1))
                    .then_some(state.endpoint_stats)
                    .flatten()
            })
            .unwrap_or_default();
        ping::draw_statistics(frame, stats, settled, area, false);
    }
    if layout.portrait {
        draw_hops_grid(frame, state, layout.hops, &panes);
    } else {
        draw_hops(frame, state, layout.hops);
    }
    draw_footer(frame, layout.footer, TRACE_SHORTCUTS);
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
            (2, "▲", theme().destination)
        } else if is_start {
            (1, "●", theme().start)
        } else {
            (0, "●", theme().intermediate)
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
    let live_segments: Vec<_> = if state.live {
        animated_edges(state)
            .into_iter()
            .zip(projected_route.windows(2))
            .filter_map(|(edge, points)| {
                let animation = state.edge_animations.get(&edge.key)?;
                let elapsed = now.saturating_duration_since(animation.started_at);
                let progress = eased_drawing_progress(
                    elapsed.as_secs_f64() / animation.duration.as_secs_f64(),
                );
                let points = drawn_route(&points[..2], progress, view, inner, cell);
                points.first().copied().zip(points.get(1).copied())
            })
            .collect()
    } else {
        Vec::new()
    };
    let (displayed_route, flow_started_at) = match state.flow_phase {
        TraceFlowPhase::Probing => (Vec::new(), None),
        TraceFlowPhase::LiveDrawing => (Vec::new(), None),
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
        TraceFlowPhase::Waiting => (
            if state.live {
                Vec::new()
            } else {
                projected_route.clone()
            },
            None,
        ),
        TraceFlowPhase::Flowing { started_at } => (
            if state.live {
                Vec::new()
            } else {
                projected_route.clone()
            },
            Some(started_at),
        ),
    };
    let moving_dashes = flow_dashes(&projected_route, flow_started_at, now, view, inner, cell);
    frame.render_widget(
        Canvas::default()
            .background_color(theme().background.unwrap_or(ratatui::style::Color::Reset))
            .x_bounds(view.x)
            .y_bounds(view.y)
            .paint(move |context| {
                for (from, to) in &live_segments {
                    context.draw(&CanvasLine {
                        x1: from.0,
                        y1: from.1,
                        x2: to.0,
                        y2: to.1,
                        color: theme().route,
                    });
                }
                for pair in displayed_route.windows(2) {
                    context.draw(&CanvasLine {
                        x1: pair[0].0,
                        y1: pair[0].1,
                        x2: pair[1].0,
                        y2: pair[1].1,
                        color: theme().route,
                    });
                }
                for dash in &moving_dashes {
                    context.draw(dash);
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
) -> Vec<FlowDash> {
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
        let (from, to) = (pair[0], pair[1]);
        let length =
            ((to.0 - from.0) / x_units_per_pixel).hypot((to.1 - from.1) / y_units_per_pixel);
        if length.is_finite() && length > 0.0 {
            segments.push(FlowSegment { from, to, length });
            total_length += length;
        }
    }
    if total_length <= 0.0 {
        return Vec::new();
    }
    let dash_pixels = flow_dash_length(cell, total_length);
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
                dashes.push(FlowDash {
                    segment: *segment,
                    start: (remaining - dash_pixels / 2.0).max(0.0) / segment.length,
                    end: (remaining + dash_pixels / 2.0).min(segment.length) / segment.length,
                });
                break;
            }
            remaining -= segment.length;
        }
    }
    dashes
}

fn flow_dash_length(cell: (f64, f64), total_length: f64) -> f64 {
    (cell.1 * 0.35).clamp(2.0, 6.0).min(total_length / 12.0) * FLOW_LENGTH_MULTIPLIER
}

impl Shape for FlowDash {
    fn draw(&self, painter: &mut Painter) {
        let FlowSegment { from, to, .. } = self.segment;
        let (x_bounds, y_bounds) = painter.bounds();
        let (Some((x1, y1)), Some((x2, y2)), Some((max_x, max_y))) = (
            painter.get_point(from.0, from.1),
            painter.get_point(to.0, to.1),
            painter.get_point(x_bounds[1], y_bounds[0]),
        ) else {
            return;
        };

        // Follow the full CanvasLine's Bresenham grid so a moving dash never
        // rounds its own endpoints onto a different row or column.
        let horizontal = x1.abs_diff(x2) > y1.abs_diff(y2);
        let (mut origin, mut target, limit) = if horizontal {
            ((x1, y1), (x2, y2), max_y)
        } else {
            ((y1, x1), (y2, x2), max_x)
        };
        let steps = origin.0.abs_diff(target.0);
        if steps == 0 {
            return;
        }
        let mut first = (self.start * steps as f64).round() as usize;
        let mut last = (self.end * steps as f64).round() as usize;
        if origin.0 > target.0 {
            std::mem::swap(&mut origin, &mut target);
            (first, last) = (steps - last, steps - first);
        }
        let rise = origin.1.abs_diff(target.1) as u64;
        let color = theme().flow;
        for step in first..=last {
            // CanvasLine breaks half-dot ties toward the first point.
            let offset = ((step as u64 * rise + (steps as u64 - 1) / 2) / steps as u64) as usize;
            let center = if origin.1 <= target.1 {
                origin.1 + offset
            } else {
                origin.1 - offset
            };
            for across in center..=(center + 1).min(limit) {
                if horizontal {
                    painter.paint(origin.0 + step, across, color);
                } else {
                    painter.paint(across, origin.0 + step, color);
                }
            }
        }
    }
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
    if state.probe_finished
        || (state.live
            && state.endpoint.is_some()
            && state.settled_hops.is_some_and(|ttl| ttl >= state.sent_hops))
    {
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
        let node = if state.live {
            state
                .route_nodes
                .get(&hop.ttl)
                .and_then(|selected| hop.nodes.iter().find(|node| node.ip == selected.ip))
                .or_else(|| {
                    hop.nodes
                        .iter()
                        .find(|node| node.latitude.is_some() && node.longitude.is_some())
                })
        } else {
            destination.or_else(|| {
                hop.nodes
                    .iter()
                    .filter(|node| node.latitude.is_some() && node.longitude.is_some())
                    .min_by(|a, b| a.rtt_ms.total_cmp(&b.rtt_ms))
            })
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
    let panes = TracePanes::new(state);
    let layout = trace_layout(area, state.live, panes.row_counts());

    if layout.portrait
        && let Some((pane, row)) = targets::Grid::new(
            layout.hops,
            panes.row_counts(),
            panes.locate(state.selected),
            &state.scroll,
        )
        .hit_test(column, row)
    {
        return panes.global_index(pane, row);
    }

    if !layout.portrait {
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

pub(super) fn animated_edges(state: &TraceState) -> Vec<TraceRouteEdge> {
    let nodes = trace_route_nodes(state);
    let nodes = &nodes[..animated_len(state, &nodes)];
    let positions = route_positions(nodes);
    nodes
        .windows(2)
        .zip(positions.windows(2))
        .map(|(nodes, points)| TraceRouteEdge {
            key: TraceEdgeKey {
                from_step: nodes[0].0,
                from_ip: nodes[0].1.ip.clone(),
                to_step: nodes[1].0,
                to_ip: nodes[1].1.ip.clone(),
            },
            from: points[0],
            to: points[1],
        })
        .collect()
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

pub(super) fn contains_hops(state: &TraceState, area: Rect, column: u16, row: u16) -> bool {
    let hops = trace_layout_for(state, area).hops;
    hops.contains((column, row).into())
}

pub(super) fn sync_scroll(state: &mut TraceState) {
    let panes = TracePanes::new(state);
    if let Some((pane, row)) = panes.locate(state.selected) {
        state.scroll.select(pane, row);
    }
}

fn hop_groups(state: &TraceState) -> Vec<Vec<HopRow>> {
    let mut groups: Vec<Vec<HopRow>> = state
        .hops
        .iter()
        .map(|hop| {
            if hop.nodes.is_empty() {
                vec![(Some(hop.ttl.to_string()), "*".into(), "*".into())]
            } else {
                hop.nodes
                    .iter()
                    .enumerate()
                    .map(|(index, node)| {
                        (
                            (index == 0).then(|| hop.ttl.to_string()),
                            node.ip.clone(),
                            format!("{:.3} ms", node.rtt_ms),
                        )
                    })
                    .collect()
            }
        })
        .collect();
    if let Some(node) = &state.endpoint {
        let row = (
            Some("?".into()),
            node.ip.clone(),
            format!("{:.3} ms", node.rtt_ms),
        );
        if let Some(last) = groups.last_mut() {
            last.push(row);
        } else {
            groups.push(vec![row]);
        }
    }
    groups
}

fn hop_rows(state: &TraceState) -> Vec<HopRow> {
    hop_groups(state).into_iter().flatten().collect()
}

fn draw_hops_grid(
    frame: &mut Frame,
    state: &TraceState,
    area: ratatui::layout::Rect,
    panes: &TracePanes,
) {
    let title = format!("Hops ({} / {})", state.sent_hops, state.max_hops);
    let rtt_width = if state.live {
        0
    } else {
        panes
            .rows
            .iter()
            .flatten()
            .map(|row| row.2.width() as u16)
            .max()
            .unwrap_or(3)
            .max(3)
    };
    let hop_width = 3;
    targets::Grid::new(
        area,
        panes.row_counts(),
        panes.locate(state.selected),
        &state.scroll,
    )
    .draw(frame, title, |pane, row, width| {
        let (hop, ip, rtt) = panes.rows[pane].get(row)?;
        let mut spans = vec![
            Span::raw(format!("{:>3}", hop.as_deref().unwrap_or_default())),
            Span::raw("  "),
        ];
        let ip_width = if state.live {
            width.saturating_sub(hop_width + 2)
        } else {
            width.saturating_sub(hop_width + 2 + 2 + rtt_width)
        };
        spans.push(Span::raw(truncate(ip, ip_width)));
        if !state.live {
            spans.push(Span::raw("  "));
            spans.push(Span::raw(format!(
                "{rtt:>width$}",
                width = usize::from(rtt_width)
            )));
        }
        Some(Line::from(spans).style(Style::default().fg(theme().text)))
    });
}

fn draw_hops(frame: &mut Frame, state: &TraceState, area: ratatui::layout::Rect) {
    let rows = hop_rows(state);
    let block = panel(format!("Hops ({} / {})", state.sent_hops, state.max_hops));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let hop_width = 3;
    let rtt_width = if state.live {
        0
    } else {
        rows.iter()
            .map(|row| row.2.width() as u16)
            .max()
            .unwrap_or(3)
            .max(3)
    };
    let ip_width = inner
        .width
        .saturating_sub(hop_width + rtt_width + if state.live { 2 } else { 4 });
    let items = rows.iter().map(|(hop, ip, rtt)| {
        let mut cells = vec![
            Cell::from(Line::from(hop.as_deref().unwrap_or_default()).alignment(Alignment::Right)),
            Cell::from(Line::from(truncate(ip, ip_width)).alignment(Alignment::Left)),
        ];
        if !state.live {
            cells.push(Cell::from(
                Line::from(rtt.as_str()).alignment(Alignment::Right),
            ));
        }
        Row::new(cells)
    });
    let mut header = vec![
        Cell::from(Line::from("Hop").alignment(Alignment::Right)),
        Cell::from(Line::from("IP").alignment(Alignment::Left)),
    ];
    let mut widths = vec![Constraint::Length(hop_width), Constraint::Min(0)];
    if !state.live {
        header.push(Cell::from(Line::from("RTT").alignment(Alignment::Right)));
        widths.push(Constraint::Length(rtt_width));
    }
    let header = Row::new(header).style(Style::default().fg(theme().secondary));
    let mut selection = TableState::default().with_selected(Some(state.selected));
    frame.render_stateful_widget(
        Table::new(items, widths)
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
    targets::draw_scrollbar(
        frame,
        Rect::new(
            area.right().saturating_sub(2),
            inner.y.saturating_add(1),
            1,
            inner.height.saturating_sub(1),
        ),
        rows.len(),
        selection.offset(),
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

    fn live_hop(hop: TuiTraceHop, sent: u64, recency: &[&str]) -> TuiTraceLiveHop {
        TuiTraceLiveHop {
            hop,
            stats: TuiPingStats {
                sent,
                received: sent.saturating_sub(1),
                ..Default::default()
            },
            settled: sent,
            node_recency: recency.iter().map(|ip| (*ip).to_owned()).collect(),
        }
    }

    #[test]
    fn live_route_keeps_the_first_geolocated_node_when_recency_or_destination_changes() {
        let hop = TuiTraceHop {
            ttl: 1,
            nodes: vec![
                node("fast", 1.0, Some(1.0), Some(2.0), false),
                node("recent", 8.0, Some(3.0), Some(4.0), false),
                node("unknown", 0.0, None, None, false),
            ],
        };
        let mut state = TraceState {
            live: true,
            hops: vec![hop.clone()],
            live_hops: [(1, live_hop(hop, 1, &["unknown", "recent", "fast"]))]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        assert_eq!(trace_route(&state), vec![(2.0, 1.0)]);
        state.hops[0].nodes[0].destination = true;
        assert_eq!(trace_route(&state), vec![(2.0, 1.0)]);
        state.hops[0].nodes[0].latitude = None;
        assert_eq!(trace_route(&state), vec![(4.0, 3.0)]);
    }

    #[test]
    fn live_additional_nodes_do_not_change_the_route_or_restart_edges() {
        let mut state = TraceState::default();
        let update = |hops| TuiEvent::TraceLiveUpdate {
            hops,
            sent_hops: 3,
            settled_hops: 3,
            terminal_hop: Some(3),
            endpoint: None,
            status: "Reached".into(),
        };
        let first = node("first", 1.0, Some(20.0), Some(100.0), false);
        let later = node("later", 2.0, Some(30.0), Some(110.0), false);
        let destination = node("target", 3.0, Some(40.0), Some(120.0), true);
        update_trace(
            &mut state,
            update(vec![
                live_hop(
                    TuiTraceHop {
                        ttl: 1,
                        nodes: vec![first.clone()],
                    },
                    1,
                    &["first"],
                ),
                live_hop(
                    TuiTraceHop {
                        ttl: 3,
                        nodes: vec![destination],
                    },
                    1,
                    &["target"],
                ),
            ]),
        );
        let original_route = trace_route(&state);
        let original_edges = state.edge_animations.clone();
        for nodes in [vec![later.clone(), first], vec![later]] {
            update_trace(
                &mut state,
                update(vec![live_hop(TuiTraceHop { ttl: 1, nodes }, 2, &["later"])]),
            );
            assert_eq!(trace_route(&state), original_route);
            assert_eq!(state.edge_animations.len(), original_edges.len());
            for (key, animation) in &original_edges {
                assert_eq!(state.edge_animations[key].started_at, animation.started_at);
                assert_eq!(state.edge_animations[key].duration, animation.duration);
            }
            assert!(state.hops[0].nodes.iter().any(|node| node.ip == "later"));
        }
        update_trace(
            &mut state,
            update(vec![live_hop(
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![node("backfill", 2.0, Some(25.0), Some(105.0), false)],
                },
                2,
                &["backfill"],
            )]),
        );
        assert_eq!(
            trace_route(&state),
            vec![(100.0, 20.0), (105.0, 25.0), (120.0, 40.0)]
        );
        assert_eq!(state.edge_animations.len(), 2);
        assert!(
            original_edges
                .keys()
                .all(|key| !state.edge_animations.contains_key(key))
        );
    }

    #[test]
    fn live_update_backfills_selected_hop_and_changes_map_origin() {
        let mut state = TraceState {
            live: true,
            ..Default::default()
        };
        let update = |hops| TuiEvent::TraceLiveUpdate {
            hops,
            sent_hops: 9,
            settled_hops: 9,
            terminal_hop: None,
            endpoint: None,
            status: "Probing".into(),
        };
        let later = "129.250.66.137";
        let beijing = "219.158.7.134";
        update_trace(
            &mut state,
            update(vec![
                live_hop(
                    TuiTraceHop {
                        ttl: 7,
                        nodes: vec![],
                    },
                    1,
                    &[],
                ),
                live_hop(
                    TuiTraceHop {
                        ttl: 9,
                        nodes: vec![node(later, 121.0, Some(37.77), Some(-122.42), false)],
                    },
                    1,
                    &[later],
                ),
            ]),
        );
        assert_eq!(selected_row_ttl(&state), Some(7));
        assert_eq!(trace_route_nodes(&state)[0].1.ip, later);
        update_trace(
            &mut state,
            update(vec![live_hop(
                TuiTraceHop {
                    ttl: 7,
                    nodes: vec![node(beijing, 24.0, Some(39.90), Some(116.41), false)],
                },
                2,
                &[beijing],
            )]),
        );
        assert_eq!(selected_identity(&state), Some((Some(7), beijing)));
        assert_eq!(trace_route_nodes(&state)[0].1.ip, beijing);
        assert_eq!(trace_route_nodes(&state)[1].1.ip, later);
        assert_eq!(state.flow_phase, TraceFlowPhase::LiveDrawing);
    }

    #[test]
    fn live_map_renders_edges_at_zero_progress_and_with_coincident_nodes() {
        for (latitude, longitude) in [(40.71, -74.01), (39.90, 116.41), (39.90001, 116.41001)] {
            let hops = vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("a", 1.0, Some(39.90), Some(116.41), false)],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![node("b", 2.0, Some(latitude), Some(longitude), true)],
                },
            ];
            let mut state = TraceState {
                live: true,
                sent_hops: 2,
                settled_hops: Some(2),
                live_hops: hops
                    .iter()
                    .cloned()
                    .map(|hop| {
                        let ip = hop.nodes[0].ip.clone();
                        (hop.ttl, live_hop(hop, 1, &[&ip]))
                    })
                    .collect(),
                hops,
                ..Default::default()
            };
            let started_at = Instant::now();
            sync_live_edge_animations(&mut state, started_at);
            assert_eq!(state.edge_animations.len(), 1);
            let duration = state.edge_animations.values().next().unwrap().duration;
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
            for elapsed in [Duration::ZERO, duration / 2, duration] {
                terminal
                    .draw(|frame| {
                        draw_map_at(frame, &state, frame.area(), started_at + elapsed);
                    })
                    .unwrap();
                let cells = terminal.backend().buffer().content();
                assert!(cells.iter().any(|cell| cell.symbol() == "▲"));
                if elapsed.is_zero() {
                    assert!(!cells.iter().any(|cell| cell.fg == theme().route));
                } else if elapsed == duration && longitude < 0.0 {
                    assert!(cells.iter().any(|cell| cell.fg == theme().route));
                }
            }
        }
    }

    #[test]
    fn live_first_route_draws_in_order_and_waits_for_the_end_of_discovery() {
        let hops = vec![
            TuiTraceHop {
                ttl: 1,
                nodes: vec![node("a", 1.0, Some(10.0), Some(100.0), false)],
            },
            TuiTraceHop {
                ttl: 2,
                nodes: vec![node("b", 1.0, Some(10.0), Some(110.0), false)],
            },
            TuiTraceHop {
                ttl: 3,
                nodes: vec![node("c", 1.0, Some(30.0), Some(110.0), false)],
            },
        ];
        let mut state = TraceState {
            live: true,
            max_hops: 4,
            sent_hops: 3,
            settled_hops: Some(3),
            live_hops: hops
                .iter()
                .cloned()
                .map(|hop| {
                    let ip = hop.nodes[0].ip.clone();
                    (hop.ttl, live_hop(hop, 1, &[&ip]))
                })
                .collect(),
            hops,
            ..Default::default()
        };
        let started_at = Instant::now();
        sync_live_edge_animations(&mut state, started_at);
        let initial_edges = animated_edges(&state);
        let first = state.edge_animations[&initial_edges[0].key].clone();
        let second = state.edge_animations[&initial_edges[1].key].clone();
        assert_eq!(first.started_at, started_at);
        assert_eq!(second.started_at, first.started_at + first.duration);

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        let area = terminal.get_frame().area();
        let inner = panel("Map").inner(area);
        let cell = cell_dimensions();
        let projection = project_nodes(&state, inner, cell.0 / cell.1);
        let (_, b_row) = marker_cell(110.0, 10.0, projection.view, inner);
        let (_, c_row) = marker_cell(110.0, 30.0, projection.view, inner);
        let second_leg_rows = inner.y + b_row.min(c_row) + 1..inner.y + b_row.max(c_row);
        assert!(!second_leg_rows.is_empty());
        for (now, second_leg_visible) in [
            (started_at + first.duration / 2, false),
            (second.started_at + second.duration / 2, true),
        ] {
            terminal
                .draw(|frame| draw_map_at(frame, &state, area, now))
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert!(buffer.content().iter().any(|cell| cell.fg == theme().route));
            assert_eq!(
                second_leg_rows.clone().any(|row| (inner.x..inner.right())
                    .any(|column| buffer[(column, row)].fg == theme().route)),
                second_leg_visible,
            );
        }

        let prefix_end = second.started_at + second.duration;
        advance_trace_animation(&mut state, prefix_end);
        assert_eq!(state.flow_phase, TraceFlowPhase::LiveDrawing);
        sync_live_edge_animations(&mut state, prefix_end);
        assert_eq!(
            state.edge_animations[&initial_edges[0].key].started_at,
            first.started_at
        );
        assert_eq!(
            state.edge_animations[&initial_edges[1].key].started_at,
            second.started_at
        );

        update_trace(
            &mut state,
            TuiEvent::TraceLiveUpdate {
                hops: vec![live_hop(
                    TuiTraceHop {
                        ttl: 4,
                        nodes: vec![node("d", 1.0, Some(30.0), Some(120.0), true)],
                    },
                    1,
                    &["d"],
                )],
                sent_hops: 4,
                settled_hops: 3,
                terminal_hop: Some(4),
                endpoint: None,
                status: "Reached".into(),
            },
        );
        advance_trace_animation(&mut state, prefix_end);
        assert_eq!(state.flow_phase, TraceFlowPhase::LiveDrawing);
        state.settled_hops = Some(4);
        sync_live_edge_animations(&mut state, prefix_end);
        let edges = animated_edges(&state);
        let last = &state.edge_animations[&edges[2].key];
        assert!(last.started_at >= prefix_end);
        let ends_at = last.started_at + last.duration;
        advance_trace_animation(&mut state, ends_at - Duration::from_millis(1));
        assert_eq!(state.flow_phase, TraceFlowPhase::LiveDrawing);
        advance_trace_animation(&mut state, ends_at);
        assert_eq!(
            state.flow_phase,
            TraceFlowPhase::Flowing {
                started_at: ends_at
            }
        );
    }

    #[test]
    fn live_backfill_during_first_drawing_preserves_completed_active_and_queued_edges() {
        let mut state = TraceState {
            live: true,
            sent_hops: 6,
            settled_hops: Some(6),
            ..Default::default()
        };
        for ttl in [1, 3, 4, 5, 6] {
            let ip = ttl.to_string();
            let hop = TuiTraceHop {
                ttl,
                nodes: vec![node(
                    &ip,
                    1.0,
                    Some(20.0),
                    Some(100.0 + f64::from(ttl)),
                    false,
                )],
            };
            state
                .live_hops
                .insert(ttl, live_hop(hop.clone(), 1, &[&ip]));
            state.hops.push(hop);
        }
        let started_at = Instant::now();
        sync_live_edge_animations(&mut state, started_at);
        let edges = animated_edges(&state);
        let before = state.edge_animations.clone();
        let active = &before[&edges[2].key];
        let now = active.started_at + active.duration / 2;
        let hop = TuiTraceHop {
            ttl: 2,
            nodes: vec![node("2", 1.0, Some(21.0), Some(102.0), false)],
        };
        state.live_hops.insert(2, live_hop(hop.clone(), 1, &["2"]));
        state.hops.insert(1, hop);
        sync_live_edge_animations(&mut state, now);
        assert!(!state.edge_animations.contains_key(&edges[0].key));
        for edge in &edges[1..] {
            let previous = &before[&edge.key];
            let current = &state.edge_animations[&edge.key];
            assert_eq!(current.started_at, previous.started_at);
            assert_eq!(current.duration, previous.duration);
        }
        for edge in animated_edges(&state).iter().take(2) {
            assert_eq!(state.edge_animations[&edge.key].started_at, now);
        }
        assert_eq!(state.flow_phase, TraceFlowPhase::LiveDrawing);
        sync_live_edge_animations(&mut state, now + Duration::from_millis(20));
        for edge in &edges[1..] {
            assert_eq!(
                state.edge_animations[&edge.key].started_at,
                before[&edge.key].started_at
            );
        }
    }

    #[test]
    fn live_backfill_restarts_only_the_edges_touching_the_new_hop() {
        let mut state = TraceState {
            live: true,
            sent_hops: 4,
            settled_hops: Some(4),
            ..Default::default()
        };
        let a = node("a", 1.0, Some(20.0), Some(100.0), false);
        let b = node("b", 1.0, Some(30.0), Some(110.0), false);
        let c = node("c", 1.0, Some(40.0), Some(120.0), false);
        let d = node("d", 1.0, Some(50.0), Some(130.0), false);
        let update = |hops| TuiEvent::TraceLiveUpdate {
            hops,
            sent_hops: 4,
            settled_hops: 4,
            terminal_hop: None,
            endpoint: None,
            status: "Probing".into(),
        };
        update_trace(
            &mut state,
            update(vec![
                live_hop(
                    TuiTraceHop {
                        ttl: 1,
                        nodes: vec![a.clone()],
                    },
                    1,
                    &["a"],
                ),
                live_hop(
                    TuiTraceHop {
                        ttl: 3,
                        nodes: vec![c.clone()],
                    },
                    1,
                    &["c"],
                ),
                live_hop(
                    TuiTraceHop {
                        ttl: 4,
                        nodes: vec![d.clone()],
                    },
                    1,
                    &["d"],
                ),
            ]),
        );
        assert_eq!(state.edge_animations.len(), 2);
        let ac = TraceEdgeKey {
            from_step: 1,
            from_ip: "a".into(),
            to_step: 3,
            to_ip: "c".into(),
        };
        let bc = TraceEdgeKey {
            from_step: 2,
            from_ip: "b".into(),
            to_step: 3,
            to_ip: "c".into(),
        };
        let ab = TraceEdgeKey {
            from_step: 1,
            from_ip: "a".into(),
            to_step: 2,
            to_ip: "b".into(),
        };
        let cd = TraceEdgeKey {
            from_step: 3,
            from_ip: "c".into(),
            to_step: 4,
            to_ip: "d".into(),
        };
        let preserved = state.edge_animations[&cd].clone();
        let first_route_end = state
            .edge_animations
            .values()
            .map(|animation| animation.started_at + animation.duration)
            .max()
            .unwrap();
        advance_trace_animation(&mut state, first_route_end);
        assert_eq!(
            state.flow_phase,
            TraceFlowPhase::Flowing {
                started_at: first_route_end
            }
        );

        update_trace(
            &mut state,
            update(vec![live_hop(
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![b],
                },
                2,
                &["b"],
            )]),
        );

        assert!(!state.edge_animations.contains_key(&ac));
        assert!(state.edge_animations.contains_key(&ab));
        assert!(state.edge_animations.contains_key(&bc));
        assert_eq!(
            state.edge_animations[&ab].started_at,
            state.edge_animations[&bc].started_at
        );
        let after = &state.edge_animations[&cd];
        assert_eq!(after.started_at, preserved.started_at);
        assert_eq!(after.duration, preserved.duration);
        assert!(same_point(after.from, preserved.from));
        assert!(same_point(after.to, preserved.to));
        assert_eq!(
            state.flow_phase,
            TraceFlowPhase::Flowing {
                started_at: first_route_end
            }
        );

        let ab_started = state.edge_animations[&ab].started_at;
        let bc_started = state.edge_animations[&bc].started_at;
        state.hops[1].nodes[0].longitude = Some(111.0);
        sync_live_edge_animations(&mut state, Instant::now());
        assert!(state.edge_animations[&ab].started_at > ab_started);
        assert!(state.edge_animations[&bc].started_at > bc_started);
        assert_eq!(state.edge_animations[&cd].started_at, preserved.started_at);
    }

    #[test]
    fn live_endpoint_animation_waits_for_all_visible_hops_to_settle() {
        let hop = TuiTraceHop {
            ttl: 2,
            nodes: vec![node("hop", 1.0, Some(1.0), Some(2.0), false)],
        };
        let mut state = TraceState {
            live: true,
            sent_hops: 2,
            settled_hops: Some(1),
            hops: vec![hop.clone()],
            live_hops: [(2, live_hop(hop, 1, &["hop"]))].into_iter().collect(),
            endpoint: Some(node("target", 2.0, Some(3.0), Some(4.0), true)),
            ..Default::default()
        };
        assert!(animated_route(&state).is_empty());
        state.settled_hops = Some(2);
        assert_eq!(animated_route(&state), vec![(2.0, 1.0), (4.0, 3.0)]);
    }

    #[test]
    fn ttl_selection_covers_empty_hops_multiple_nodes_and_endpoint() {
        let mut state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![],
                },
                TuiTraceHop {
                    ttl: 4,
                    nodes: vec![
                        node("a", 1.0, None, None, false),
                        node("b", 1.0, None, None, false),
                    ],
                },
            ],
            endpoint: Some(node("target", 1.0, None, None, true)),
            ..Default::default()
        };
        for (selected, ttl) in [(0, Some(2)), (1, Some(4)), (2, Some(4)), (3, None)] {
            state.selected = selected;
            assert_eq!(selected_row_ttl(&state), ttl);
        }
        assert_eq!(row_for_ttl(&state, 2), Some(0));
        assert_eq!(row_for_ttl(&state, 4), Some(1));
        assert_eq!(row_for_ttl(&state, 3), None);
    }

    #[test]
    fn live_layout_draws_selected_statistics_and_hides_list_rtt() {
        let hop = TuiTraceHop {
            ttl: 1,
            nodes: vec![node("192.0.2.1", 123.456, None, None, false)],
        };
        let mut state = TraceState {
            live: true,
            hops: vec![hop.clone()],
            live_hops: [(1, live_hop(hop, 37, &["192.0.2.1"]))]
                .into_iter()
                .collect(),
            endpoint: Some(node("198.51.100.1", 654.321, None, None, true)),
            endpoint_stats: Some((
                TuiPingStats {
                    sent: 93,
                    ..Default::default()
                },
                93,
            )),
            ..Default::default()
        };
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        for (selected, expected) in [(0, "37"), (1, "93")] {
            state.selected = selected;
            terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
            let buffer = terminal.backend().buffer();
            let layout = trace_layout_for(&state, buffer.area);
            let statistics = layout.statistics.unwrap();
            assert_eq!(layout.map.bottom(), statistics.y);
            let stats_text: String = (statistics.y..statistics.bottom())
                .flat_map(|y| (statistics.x..statistics.right()).map(move |x| (x, y)))
                .map(|position| buffer[position].symbol())
                .collect();
            assert!(stats_text.contains("Packets"));
            assert!(stats_text.contains(expected));
            let hops_text: String = (layout.hops.y..layout.hops.bottom())
                .flat_map(|y| (layout.hops.x..layout.hops.right()).map(move |x| (x, y)))
                .map(|position| buffer[position].symbol())
                .collect();
            assert!(!hops_text.contains("RTT"));
            assert!(!hops_text.contains("123.456"));
        }
        let layout = trace_layout_for(&state, Rect::new(0, 0, 76, 24));
        assert_eq!(
            layout.statistics.unwrap().height,
            2 * ping::STAT_PANEL_HEIGHT
        );
        assert!(layout.map.height > 0);
    }

    #[test]
    fn vertical_layout_uses_the_horizontal_map_aspect() {
        let horizontal = trace_layout(Rect::new(0, 0, 80, 43), true, [1, 1]);
        assert!(!horizontal.portrait);
        assert_eq!(horizontal.map.height * 2, horizontal.map.width);
        assert_eq!(horizontal.map.right(), horizontal.hops.x);

        let vertical = trace_layout(Rect::new(0, 0, 80, 44), true, [1, 1]);
        assert!(vertical.portrait);
        assert_eq!(vertical.hops.y, vertical.header.bottom());
        assert_eq!(vertical.hops.bottom(), vertical.map.y);
    }

    #[test]
    fn portrait_hops_scroll_and_select_above_the_map() {
        let area = Rect::new(0, 0, 76, 59);
        let mut state = TraceState {
            live: true,
            hops: (1..=16)
                .map(|ttl| TuiTraceHop {
                    ttl,
                    nodes: vec![node(&format!("192.0.2.{ttl}"), 1.0, None, None, false)],
                })
                .collect(),
            ..Default::default()
        };
        let layout = trace_layout_for(&state, area);
        let stats = layout.statistics.unwrap();
        let columns: [Rect; 2] =
            Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                .areas(layout.hops);
        assert_eq!(layout.hops.height, 8);
        assert_eq!(layout.hops.width, area.width);
        assert_eq!(layout.hops.y, layout.header.bottom());
        assert_eq!(layout.hops.bottom(), layout.map.y);
        assert_eq!(layout.map.bottom(), stats.y);
        assert_eq!(stats.bottom(), layout.footer.y);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let hops = panel("Hops").inner(layout.hops);
        assert_eq!(hops.height, 6);
        let row_text = |terminal: &Terminal<ratatui::backend::TestBackend>, row: u16| {
            (hops.x..hops.right())
                .map(|column| terminal.backend().buffer()[(column, row)].symbol())
                .collect::<String>()
        };
        let first_row = row_text(&terminal, hops.y);
        let last_row = row_text(&terminal, hops.y + hops.height - 1);
        assert!(first_row.contains("192.0.2.1"));
        assert!(first_row.contains("192.0.2.9"));
        assert!(last_row.contains("192.0.2.6"));
        assert!(last_row.contains("192.0.2.14"));
        assert_eq!(hit_test(&state, area, columns[0].x + 2, hops.y), Some(0));
        assert_eq!(hit_test(&state, area, columns[1].x + 2, hops.y), Some(8));

        for _ in 0..7 {
            update_trace(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 7);
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let first_row = row_text(&terminal, hops.y);
        let last_row = row_text(&terminal, hops.y + hops.height - 1);
        assert!(first_row.contains("192.0.2.3"));
        assert!(first_row.contains("192.0.2.9"));
        assert!(last_row.contains("192.0.2.8"));
        assert!(last_row.contains("192.0.2.14"));

        update_trace(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 8);
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let first_row = row_text(&terminal, hops.y);
        let last_row = row_text(&terminal, hops.y + hops.height - 1);
        assert!(first_row.contains("192.0.2.3"));
        assert!(first_row.contains("192.0.2.9"));
        assert!(last_row.contains("192.0.2.8"));
        assert!(last_row.contains("192.0.2.14"));

        for _ in 0..7 {
            update_trace(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 15);
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let first_row = row_text(&terminal, hops.y);
        let last_row = row_text(&terminal, hops.y + hops.height - 1);
        assert!(first_row.contains("192.0.2.3"));
        assert!(first_row.contains("192.0.2.11"));
        assert!(last_row.contains("192.0.2.8"));
        assert!(last_row.contains("192.0.2.16"));
        assert_eq!(hit_test(&state, area, columns[0].x + 2, hops.y), Some(2));
        assert_eq!(hit_test(&state, area, columns[1].x + 2, hops.y), Some(10));
    }

    #[test]
    fn portrait_hops_split_by_hop_and_keep_nodes_together() {
        let mut hops = (1..=16)
            .map(|ttl| TuiTraceHop {
                ttl,
                nodes: vec![node(&format!("192.0.2.{ttl}"), 1.0, None, None, false)],
            })
            .collect::<Vec<_>>();
        hops[0]
            .nodes
            .push(node("192.0.2.101", 2.0, None, None, false));
        let state = TraceState {
            live: true,
            hops,
            ..Default::default()
        };
        let area = Rect::new(0, 0, 76, 59);
        let layout = trace_layout_for(&state, area);
        assert_eq!(layout.hops.height, 8);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let hops = panel("Hops").inner(layout.hops);
        let row_text = |row: u16| {
            (hops.x..hops.right())
                .map(|column| terminal.backend().buffer()[(column, row)].symbol())
                .collect::<String>()
        };
        let first_row = row_text(hops.y);
        let second_row = row_text(hops.y + 1);
        assert!(first_row.contains("192.0.2.1"));
        assert!(first_row.contains("192.0.2.9"));
        assert!(second_row.contains("192.0.2.101"));
        assert!(second_row.contains("192.0.2.10"));
    }

    #[test]
    fn portrait_hops_new_node_does_not_scroll_the_other_list() {
        let hops = (1..=16)
            .map(|ttl| TuiTraceHop {
                ttl,
                nodes: vec![node(&format!("192.0.2.{ttl}"), 1.0, None, None, false)],
            })
            .collect();
        let mut state = TraceState {
            live: true,
            hops,
            ..Default::default()
        };
        for _ in 0..8 {
            update_trace(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 8);
        let area = Rect::new(0, 0, 76, 59);
        let layout = trace_layout_for(&state, area);
        let columns: [Rect; 2] =
            Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                .areas(layout.hops);
        let inner = panel("Hops").inner(layout.hops);
        let right_text = |terminal: &Terminal<ratatui::backend::TestBackend>| {
            (0..inner.height)
                .map(|visible_row| {
                    let row = inner.y + visible_row;
                    (columns[1].x + 2..columns[1].x + 2 + columns[1].width - 4)
                        .map(|column| terminal.backend().buffer()[(column, row)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let right_before = right_text(&terminal);

        let mut updated = state.hops.clone();
        updated[0]
            .nodes
            .push(node("192.0.2.101", 2.0, None, None, false));
        update_trace(
            &mut state,
            TuiEvent::TraceUpdate {
                hops: updated,
                sent_hops: 16,
                settled_hops: Some(16),
                endpoint: None,
            },
        );
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        assert_eq!(right_text(&terminal), right_before);
        let first_row: String = (inner.x..inner.right())
            .map(|column| terminal.backend().buffer()[(column, inner.y)].symbol())
            .collect();
        assert!(first_row.contains("192.0.2.2"));
        assert!(first_row.contains("192.0.2.9"));
    }

    #[test]
    fn portrait_hops_grid_keeps_rtt_columns_in_both_cells() {
        let state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 1,
                    nodes: vec![node("192.0.2.1", 12.345, None, None, false)],
                },
                TuiTraceHop {
                    ttl: 2,
                    nodes: vec![node("192.0.2.2", 23.456, None, None, false)],
                },
            ],
            ..Default::default()
        };
        let area = Rect::new(0, 0, 76, 59);
        let layout = trace_layout_for(&state, area);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
        let hops = panel("Hops").inner(layout.hops);
        let row: String = (hops.x..hops.right())
            .map(|column| terminal.backend().buffer()[(column, hops.y)].symbol())
            .collect();
        assert!(row.contains("12.345 ms"));
        assert!(row.contains("23.456 ms"));
    }

    #[test]
    fn live_map_hit_test_uses_the_map_above_statistics() {
        let hop = TuiTraceHop {
            ttl: 1,
            nodes: vec![node("192.0.2.1", 1.0, Some(30.0), Some(110.0), false)],
        };
        let state = TraceState {
            live: true,
            hops: vec![hop.clone()],
            live_hops: [(1, live_hop(hop, 1, &["192.0.2.1"]))]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        for area in [Rect::new(0, 0, 120, 30), Rect::new(0, 0, 76, 59)] {
            let layout = trace_layout_for(&state, area);
            let map = panel("Map").inner(layout.map);
            let cell = cell_dimensions();
            let projection = project_nodes(&state, map, cell.0 / cell.1);
            let (_, _, longitude, latitude) = projection.nodes[0];
            let marker = marker_cell(longitude, latitude, projection.view, map);
            assert_eq!(
                hit_test(&state, area, map.x + marker.0, map.y + marker.1),
                Some(0)
            );
            let stats = layout.statistics.unwrap();
            assert_eq!(hit_test(&state, area, stats.x + 1, stats.y + 1), None);
        }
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
                .any(|cell| cell.symbol() == "●" && cell.fg == theme().intermediate)
        );
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.fg == theme().route && !matches!(cell.symbol(), "●" | "▲"))
        );
        assert_ne!(theme().route, theme().border);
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
    fn multiple_nodes_show_hop_once_and_keep_ips_left_aligned() {
        let state = TraceState {
            hops: vec![
                TuiTraceHop {
                    ttl: 12,
                    nodes: vec![
                        node("1.1.1.1", 1.0, None, None, false),
                        node("2.2.2.2", 2.0, None, None, false),
                    ],
                },
                TuiTraceHop {
                    ttl: 13,
                    nodes: vec![
                        node("2001:db8::1", 3.0, None, None, false),
                        node("3.3.3.3", 4.0, None, None, false),
                    ],
                },
            ],
            ..Default::default()
        };
        let area = Rect::new(0, 0, 60, 12);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| draw_hops(frame, &state, frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let inner = panel("").inner(area);
        let line = |offset: u16| -> String {
            (inner.x..inner.right())
                .map(|x| buffer[(x, inner.y + offset)].symbol())
                .collect()
        };

        assert!(line(0).starts_with("Hop  IP"));
        let rows = [line(1), line(2), line(3), line(4)];
        assert!(rows[0].starts_with(" 12  1.1.1.1"));
        assert!(rows[1].starts_with("     2.2.2.2"));
        assert!(rows[2].starts_with(" 13  2001:db8::1"));
        assert!(rows[3].starts_with("     3.3.3.3"));
        assert_eq!(rows[0].find("1.1.1.1"), Some(5));
        assert_eq!(rows[1].find("2.2.2.2"), Some(5));
        assert_eq!(rows[2].find("2001:db8::1"), Some(5));
        assert_eq!(rows[3].find("3.3.3.3"), Some(5));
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
        for _ in 0..30 {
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
        let layout = trace_layout_for(&state, area);
        let hops = panel("Hops").inner(layout.hops);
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
        let map = panel("Map").inner(layout.map);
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
        let hops = trace_layout_for(&state, area).hops;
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
                .any(|cell| cell.symbol() == "▲" && cell.fg == theme().destination)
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
                (f64::from(red) - 17.0) / (52.0 - 17.0),
                (f64::from(green) - 17.0) / (211.0 - 17.0),
                (f64::from(blue) - 17.0) / (153.0 - 17.0),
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
        assert_eq!(first[0].segment.from, route[0]);
        assert_eq!(first[0].start, 0.0);
        assert!(first[0].end > 0.0 && first[0].end < 0.1);
        let before_next_spawn = Duration::from_secs_f64(FLOW_SPAWN_INTERVAL_SECS / 2.0);
        let later = flow_dashes(
            &route,
            Some(started_at),
            started_at + before_next_spawn,
            view,
            area,
            (1.0, 2.0),
        );
        assert_eq!(later.len(), 1);
        assert_ne!(first[0], later[0]);
        let at_next_spawn = Duration::from_secs_f64(FLOW_SPAWN_INTERVAL_SECS);
        let next_spawn = flow_dashes(
            &route,
            Some(started_at),
            started_at + at_next_spawn,
            view,
            area,
            (1.0, 2.0),
        );
        assert_eq!(next_spawn.len(), 2);
        assert_eq!(next_spawn[1], first[0]);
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
        assert_eq!(flow_pixels_per_second((1.0, 2.0)), FLOW_ROWS_PER_SEC * 2.0);
        assert_eq!(flow_pixels_per_second((1.0, 4.0)), FLOW_ROWS_PER_SEC * 4.0);
    }

    #[test]
    fn flow_dash_length_is_four_times_the_original_length() {
        assert_eq!(flow_dash_length((1.0, 2.0), 100.0), 8.0);
        assert_eq!(flow_dash_length((1.0, 40.0), 100.0), 24.0);
        assert_eq!(flow_dash_length((1.0, 2.0), 24.0), 8.0);
        assert_eq!(flow_dash_length((1.0, 2.0), 12.0), 4.0);
    }

    #[test]
    fn flow_dash_is_two_braille_dots_wide_on_the_route() {
        use std::collections::BTreeSet;

        fn dots(shape: &impl Shape) -> BTreeSet<(usize, usize)> {
            let area = Rect::new(0, 0, 20, 10);
            let mut buffer = ratatui::buffer::Buffer::empty(area);
            let canvas = Canvas::default()
                .x_bounds([0.0, 39.0])
                .y_bounds([0.0, 39.0])
                .paint(|context| context.draw(shape));
            ratatui::widgets::Widget::render(&canvas, area, &mut buffer);
            let mut dots = BTreeSet::new();
            for (index, cell) in buffer.content().iter().enumerate() {
                let symbol = cell.symbol().chars().next().unwrap();
                let Some(bits) = ratatui::symbols::braille::BRAILLE
                    .iter()
                    .position(|&c| c == symbol)
                else {
                    continue;
                };
                let x = index % usize::from(area.width) * 2;
                let y = index / usize::from(area.width) * 4;
                for bit in 0..8 {
                    if bits & (1 << bit) != 0 {
                        dots.insert((x + bit % 2, y + bit / 2));
                    }
                }
            }
            dots
        }

        // Moving from 1/12 to 3/4 of a 36-step line covers steps 3..=27.
        for (from, to, horizontal) in [
            ((0.0, 20.0), (36.0, 20.0), true),
            ((20.0, 36.0), (20.0, 0.0), false),
            ((36.5, 8.5), (0.5, 17.5), true),
            ((4.5, 0.5), (29.5, 36.5), false),
            ((0.0, 39.0), (36.0, 39.0), true),
            ((39.0, 0.0), (39.0, 36.0), false),
        ] {
            let route = CanvasLine::new(from.0, from.1, to.0, to.1, theme().route);
            let mut line: Vec<_> = dots(&route).into_iter().collect();
            line.sort_by_key(|&(x, y)| if horizontal { x } else { y });
            if (horizontal && from.0 > to.0) || (!horizontal && from.1 < to.1) {
                line.reverse();
            }
            assert_eq!(line.len(), 37);
            let mut expected: BTreeSet<_> = line[3..=27].iter().copied().collect();
            for &(x, y) in &line[3..=27] {
                let adjacent = if horizontal { (x, y + 1) } else { (x + 1, y) };
                if adjacent.0 < 40 && adjacent.1 < 40 {
                    expected.insert(adjacent);
                }
            }
            let dash = FlowDash {
                segment: FlowSegment {
                    from,
                    to,
                    length: 36.0,
                },
                start: 1.0 / 12.0,
                end: 3.0 / 4.0,
            };
            assert_eq!(dots(&dash), expected, "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn drawing_duration_is_bounded_and_grows_with_route_length() {
        let stopped = [(0.0, 0.0), (0.0, 0.0)];
        let nearby = [(0.0, 0.0), (1.0, 0.0)];
        let long = [(0.0, 0.0), (0.0, 90.0), (0.0, 0.0), (0.0, 90.0)];
        let stopped_duration = drawing_duration(&stopped);
        let nearby_duration = drawing_duration(&nearby);
        let long_duration = drawing_duration(&long);
        assert_eq!(stopped_duration, Duration::from_secs_f64(DRAW_MIN_SECS));
        assert!(nearby_duration > stopped_duration);
        assert!(nearby_duration < long_duration);
        assert_eq!(long_duration, Duration::from_secs_f64(DRAW_MAX_SECS));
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
                buffer.content().iter().any(|cell| cell.fg == theme().route),
                buffer.content().iter().any(|cell| cell.fg == theme().flow),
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
                .any(|cell| cell.fg == theme().flow)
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
        let wide_area = Rect::new(0, 0, 180, 10);
        let projection = project_nodes(&state, wide_area, 0.5);
        let geographic_ratio = (projection.view.x[1] - projection.view.x[0])
            / (projection.view.y[1] - projection.view.y[0]);
        assert!((geographic_ratio - 9.0).abs() < 0.01);
        assert!(projection.nodes.iter().all(|(_, _, longitude, latitude)| {
            *longitude >= projection.view.x[0]
                && *longitude <= projection.view.x[1]
                && *latitude >= projection.view.y[0]
                && *latitude <= projection.view.y[1]
        }));
        state.flow_phase = TraceFlowPhase::Flowing {
            started_at: Instant::now() - Duration::from_millis(650),
        };
        for (width, height) in [(120, 40), (160, 50)] {
            let mut terminal =
                Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw_trace(frame, &state)).unwrap();
            let area = Rect::new(0, 0, width, height);
            let inner = panel("Map").inner(trace_layout_for(&state, area).map);
            let buffer = terminal.backend().buffer();
            let mut destinations = Vec::new();
            for row in inner.y..inner.bottom() {
                for column in inner.x..inner.right() {
                    let cell = &buffer[(column, row)];
                    if cell.symbol() == "▲" {
                        destinations.push((column, row));
                    }
                    if column == inner.x || column == inner.right() - 1 {
                        assert_ne!(cell.fg, theme().route);
                        assert_ne!(cell.fg, theme().flow);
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
            assert!(!cells.iter().any(|cell| cell.fg == theme().route));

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
            assert!(buffer.content().iter().any(|cell| cell.fg == theme().route));
            assert!(
                (0..120).all(|column| buffer[(column, destination_row - 1)].fg != theme().route)
            );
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
    fn hop_navigation_wraps_at_both_ends() {
        let mut state = TraceState {
            hops: (1..=3)
                .map(|ttl| TuiTraceHop {
                    ttl,
                    nodes: vec![node(&format!("192.0.2.{ttl}"), 1.0, None, None, false)],
                })
                .collect(),
            ..Default::default()
        };
        state.selected = 0;

        update_trace(&mut state, TuiEvent::Navigate(-1));
        assert_eq!(state.selected, 2);
        update_trace(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 0);
        update_trace(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 1);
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
            && cell.fg == theme().primary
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
