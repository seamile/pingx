use super::*;
use ratatui::layout::{Alignment, Constraint, Layout};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState};

pub(super) fn row_count(state: &TraceState) -> usize {
    state
        .hops
        .iter()
        .map(|hop| hop.nodes.len().max(1))
        .sum::<usize>()
        + usize::from(state.endpoint.is_some())
}

pub(super) fn draw_trace(frame: &mut Frame, state: &TraceState) {
    let area = viewport(frame.area());
    let sections = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(3),
    ])
    .split(area);
    frame.render_widget(
        Paragraph::new(format!(
            "PINGX  TRACEROUTE  {}  {}  {}",
            state.target, state.target_ip, state.status
        ))
        .block(panel("")),
        sections[0],
    );
    let body =
        Layout::horizontal([Constraint::Min(0), Constraint::Percentage(30)]).split(sections[1]);
    draw_map(frame, state, body[0]);
    draw_hops(frame, state, body[1]);
    frame.render_widget(
        Paragraph::new("↑/↓ select hop   q quit   Ctrl+C stop").block(panel("")),
        sections[2],
    );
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
    let view = map::view(&locations, inner, cell.0 / cell.1);
    let route = trace_route(state);
    map::draw_base(frame, inner, view, &state.map_cache);
    let mut markers = BTreeMap::new();
    for (longitude, latitude, node) in &locations {
        let longitude = view.longitude(*longitude);
        let column = ((longitude - view.x[0]) / (view.x[1] - view.x[0])
            * f64::from(inner.width.saturating_sub(1)))
        .floor() as u16;
        let row = ((view.y[1] - latitude) / (view.y[1] - view.y[0])
            * f64::from(inner.height.saturating_sub(1)))
        .floor() as u16;
        let is_start = route.first() == Some(&(node.longitude.unwrap(), *latitude));
        let (priority, symbol, color) = if node.destination {
            (2, "▲", ERROR)
        } else if is_start {
            (1, "●", SUCCESS)
        } else {
            (0, "○", PRIMARY)
        };
        let marker = markers
            .entry((column, row))
            .or_insert((priority, longitude, *latitude, symbol, color));
        if priority > marker.0 {
            *marker = (priority, longitude, *latitude, symbol, color);
        }
    }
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
                            color: PRIMARY,
                        });
                    }
                }
                for (_, longitude, latitude, symbol, color) in markers.values() {
                    context.print(
                        *longitude,
                        *latitude,
                        Line::from(Span::styled(*symbol, Style::default().fg(*color))),
                    );
                }
            }),
        inner,
    );
}

fn trace_route(state: &TraceState) -> Vec<(f64, f64)> {
    let mut route = state
        .hops
        .iter()
        .filter_map(|hop| {
            hop.nodes
                .iter()
                .filter(|node| node.latitude.is_some() && node.longitude.is_some())
                .min_by(|a, b| a.rtt_ms.total_cmp(&b.rtt_ms))
                .map(|node| (node.longitude.unwrap(), node.latitude.unwrap()))
        })
        .collect::<Vec<_>>();
    if let Some(endpoint) = state
        .endpoint
        .as_ref()
        .filter(|node| node.latitude.is_some() && node.longitude.is_some())
    {
        route.push((endpoint.longitude.unwrap(), endpoint.latitude.unwrap()));
    }
    route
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
                .fg(PRIMARY)
                .bg(Color::Rgb(35, 48, 64))
                .add_modifier(Modifier::BOLD),
        ),
        inner,
        &mut selection,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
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
        assert!(lines[2].ends_with("2.700 ms│"));
        assert!(lines[3].ends_with("152.800 ms│"));
        assert!(lines[4].contains('?'));
        assert!(lines[4].ends_with("52.800 ms│"));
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
    fn destination_marker_wins_over_start_at_same_location() {
        let state = TraceState {
            hops: vec![TuiTraceHop {
                ttl: 1,
                nodes: vec![
                    node("1.1.1.1", 1.0, Some(30.0), Some(110.0), false),
                    node("2.2.2.2", 2.0, Some(30.0), Some(110.0), true),
                ],
            }],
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
                .any(|cell| cell.symbol() == "▲" && cell.fg == ERROR)
        );
        assert!(!buffer.content().iter().any(|cell| cell.symbol() == "●"));
    }
}
