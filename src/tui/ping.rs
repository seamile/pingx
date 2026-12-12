use super::*;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Modifier;
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine, Points};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};

const COLORS: [Color; 8] = [
    PRIMARY,
    SUCCESS,
    WARNING,
    Color::Rgb(173, 151, 196),
    Color::Rgb(106, 183, 190),
    Color::Rgb(199, 151, 157),
    Color::Rgb(157, 175, 124),
    Color::Rgb(185, 166, 140),
];

type Segment = Vec<(f64, f64)>;
type Series = Vec<(usize, Vec<Segment>)>;

fn color(index: usize) -> Color {
    if let Some(color) = COLORS.get(index) {
        return *color;
    }
    let hue = (index as f64 * 0.618_033_988_75).fract() * 6.0;
    let chroma = 0.28;
    let secondary = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let (red, green, blue) = match hue as u8 {
        0 => (chroma, secondary, 0.0),
        1 => (secondary, chroma, 0.0),
        2 => (0.0, chroma, secondary),
        3 => (0.0, secondary, chroma),
        4 => (secondary, 0.0, chroma),
        _ => (chroma, 0.0, secondary),
    };
    Color::Rgb(
        ((red + 0.5) * 255.0) as u8,
        ((green + 0.5) * 255.0) as u8,
        ((blue + 0.5) * 255.0) as u8,
    )
}

pub(super) fn draw_ping(frame: &mut Frame, state: &PingState) {
    let area = viewport(frame.area());
    let sections = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(3),
    ])
    .split(area);
    frame.render_widget(
        Paragraph::new(format!(
            "PINGX  PING  {}  {}  {}",
            state.target, state.protocol, state.status
        ))
        .block(panel("")),
        sections[0],
    );
    let body =
        Layout::horizontal([Constraint::Min(0), Constraint::Percentage(27)]).split(sections[1]);
    let mut items = vec![ListItem::new("all").style(Style::default().fg(TEXT))];
    items.extend(state.addresses.iter().enumerate().map(|(index, address)| {
        ListItem::new(truncate(address, body[1].width.saturating_sub(2)))
            .style(Style::default().fg(color(index)))
    }));
    let mut selection = ListState::default().with_selected(Some(state.selected));
    frame.render_stateful_widget(
        List::new(items).block(panel("Targets")).highlight_style(
            Style::default()
                .bg(Color::Rgb(35, 48, 64))
                .add_modifier(Modifier::BOLD),
        ),
        body[1],
        &mut selection,
    );
    let selected = state.selected.checked_sub(1);
    let large = large_statistics(body[0]);
    let stats_height = if selected.is_none() {
        0
    } else if large {
        11
    } else {
        5
    };
    let content =
        Layout::vertical([Constraint::Min(0), Constraint::Length(stats_height)]).split(body[0]);
    draw_chart(frame, state, content[0]);
    if let Some(stats) = selected.and_then(|index| state.stats.get(index)) {
        draw_statistics(frame, *stats, content[1], large);
    }
    frame.render_widget(
        Paragraph::new(format!(
            "↑/↓ select target   q quit   Ctrl+C stop   -i {:.2}s",
            state.interval_secs
        ))
        .block(panel("")),
        sections[2],
    );
}

fn window(state: &PingState) -> (u64, u64) {
    let latest = if state.selected == 0 {
        state.latest.iter().copied().max().unwrap_or(0)
    } else {
        state.latest.get(state.selected - 1).copied().unwrap_or(0)
    };
    let first = latest.saturating_sub(29).max(1);
    (first, first.saturating_add(29))
}

fn visible_series(state: &PingState) -> Series {
    let (first, last) = window(state);
    state
        .samples
        .iter()
        .enumerate()
        .filter(|(index, _)| state.selected == 0 || *index + 1 == state.selected)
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
        (min / 10.0).floor() * 10.0,
        (max / 10.0).ceil() * 10.0 + 10.0,
    ]
}

fn x_ticks(first: u64) -> impl Iterator<Item = u64> {
    (0..6).map(move |index| first + index * 5)
}

fn draw_chart(frame: &mut Frame, state: &PingState, area: Rect) {
    let block = panel("Latency · ms · last 30 packets");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let series = visible_series(state);
    let bounds = y_bounds(&series);
    let label_width = (format!("{:.0}", bounds[1]).len() as u16 + 1).max(4);
    if inner.width < label_width + 5 || inner.height < 4 {
        return;
    }
    let plot = Rect::new(
        inner.x + label_width,
        inner.y,
        inner.width - label_width - 1,
        inner.height - 2,
    );
    let (first, last) = window(state);
    frame.render_widget(
        Canvas::default()
            .marker(Marker::Braille)
            .x_bounds([first as f64, last as f64])
            .y_bounds(bounds)
            .paint(|context| {
                for (index, segments) in &series {
                    for segment in segments {
                        let points = pchip(segment, (usize::from(plot.width) * 2 / 29).max(3));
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
    let buffer = frame.buffer_mut();
    let axis_style = Style::default().fg(BORDER);
    for row in plot.y..plot.bottom() {
        buffer.set_string(plot.x - 1, row, "│", axis_style);
    }
    for column in plot.x..plot.right() {
        buffer.set_string(column, plot.bottom(), "─", axis_style);
    }
    buffer.set_string(plot.x - 1, plot.bottom(), "└", axis_style);
    let steps = ((bounds[1] - bounds[0]) / 10.0).round() as u64;
    let stride = steps.div_ceil(u64::from((plot.height / 2).max(1))).max(1);
    for step in (0..=steps).step_by(stride as usize) {
        let value = bounds[0] + step as f64 * 10.0;
        let row = plot.bottom()
            - 1
            - ((value - bounds[0]) / (bounds[1] - bounds[0]) * f64::from(plot.height - 1)).round()
                as u16;
        let label = format!("{value:>width$.0}", width = usize::from(label_width - 1));
        buffer.set_string(inner.x, row, label, Style::default().fg(SECONDARY));
    }
    let mut occupied_until = plot.x;
    for sequence in x_ticks(first) {
        let column =
            plot.x + ((sequence - first) as f64 / 29.0 * f64::from(plot.width - 1)).round() as u16;
        let label = sequence.to_string();
        if column >= occupied_until && column + label.len() as u16 <= inner.right() {
            buffer.set_string(
                column,
                plot.bottom() + 1,
                &label,
                Style::default().fg(SECONDARY),
            );
            occupied_until = column + label.len() as u16 + 1;
        }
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

fn large_statistics(area: Rect) -> bool {
    area.width >= 68 && area.height >= 20
}

fn draw_statistics(frame: &mut Frame, stats: TuiPingStats, area: Rect, large: bool) {
    let block = panel("Statistics");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let loss = if stats.sent == 0 {
        0.0
    } else {
        stats.sent.saturating_sub(stats.received) as f64 * 100.0 / stats.sent as f64
    };
    if !large {
        let columns = Layout::horizontal([
            Constraint::Percentage(30),
            Constraint::Percentage(35),
            Constraint::Percentage(35),
        ])
        .split(inner);
        let lines = [
            format!(
                "send {}\nrecv {}\nloss {loss:.1} %",
                stats.sent, stats.received
            ),
            format!(
                "min {}\nmax {}\navg {}",
                metric(stats.min_ms),
                metric(stats.max_ms),
                metric(stats.avg_ms)
            ),
            format!(
                "time {:.0} ms\njitter {}\nmdev {}",
                stats.time_ms,
                metric(stats.jitter_ms),
                metric(stats.mdev_ms)
            ),
        ];
        for (column, text) in columns.iter().zip(lines) {
            frame.render_widget(Paragraph::new(text), *column);
        }
        return;
    }
    let cards = Layout::horizontal([Constraint::Fill(1); 4])
        .spacing(1)
        .split(Rect { height: 4, ..inner });
    for (area, (label, value, color)) in cards.iter().zip([
        ("send", stats.sent.to_string(), TEXT),
        ("recv", stats.received.to_string(), SUCCESS),
        ("loss", format!("{loss:.1} %"), WARNING),
        ("avg", metric(stats.avg_ms), PRIMARY),
    ]) {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(label),
                Line::from(Span::styled(
                    value,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                )),
            ])
            .block(panel("")),
            *area,
        );
    }
    let metrics = [
        format!("min {}", metric(stats.min_ms)),
        format!("avg {}", metric(stats.avg_ms)),
        format!("max {}", metric(stats.max_ms)),
        format!("last {}", metric(stats.last_ms)),
        format!("jitter {}", metric(stats.jitter_ms)),
        format!("mdev {}", metric(stats.mdev_ms)),
        format!("time {:.0} ms", stats.time_ms),
    ];
    let mut lines = Vec::new();
    let mut line = String::new();
    for metric in metrics {
        if !line.is_empty() && line.len() + 4 + metric.len() > usize::from(inner.width) {
            lines.push(Line::from(std::mem::take(&mut line)));
        }
        if !line.is_empty() {
            line.push_str("    ");
        }
        line.push_str(&metric);
    }
    lines.push(Line::from(line));
    lines.push(Line::styled(
        "Late replies outside the chart window are included in statistics.",
        Style::default().fg(SECONDARY),
    ));
    frame.render_widget(
        Paragraph::new(lines),
        Rect {
            y: inner.y + 4,
            height: inner.height.saturating_sub(4),
            ..inner
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(state.samples[0].len(), 30);
        assert_eq!(window(&state), (12, 41));
        assert_eq!(
            x_ticks(12).collect::<Vec<_>>(),
            vec![12, 17, 22, 27, 32, 37]
        );
        assert_eq!(y_bounds(&visible_series(&state)), [10.0, 60.0]);
        state.selected = 2;
        assert_eq!(window(&state), (1, 30));
        assert_eq!(y_bounds(&visible_series(&state)), [10.0, 30.0]);
    }

    #[test]
    fn missing_and_timeout_sequences_break_curves() {
        let mut state = state();
        for (sequence, rtt) in [(1, Some(1.0)), (2, None), (3, Some(3.0)), (5, Some(5.0))] {
            record_sample(&mut state, 0, sequence, rtt);
        }
        let series = visible_series(&state);
        assert_eq!(series[0].1.len(), 3);
        assert!(series[0].1.iter().all(|segment| segment.len() == 1));
        assert_eq!(
            y_bounds(&visible_series(&PingState::default())),
            [0.0, 10.0]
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
        record_sample(&mut state, 0, 100, Some(50.0));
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
    fn rounded_english_panels_and_both_statistics_layouts() {
        let mut state = state();
        let mut all_terminal = Terminal::new(ratatui::backend::TestBackend::new(160, 50)).unwrap();
        all_terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
        let all_text: String = all_terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!all_text.contains("Statistics"));

        state.selected = 1;
        for (width, height, large) in [(160, 50, true), (90, 28, false)] {
            let mut terminal =
                Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw_ping(frame, &state)).unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
            assert!(text.contains("Statistics"));
            assert!(text.contains("send"));
            assert!(text.contains("jitter"));
            assert!(text.contains('╭'));
            assert_eq!(text.contains("Late replies outside"), large);
            assert!(!text.contains("探测"));
            let label = buffer
                .content()
                .iter()
                .find(|cell| cell.symbol() == "e" && cell.fg == color(0));
            assert!(label.is_some());
        }
    }

    #[test]
    fn address_colors_remain_distinct_beyond_the_base_palette() {
        let colors: std::collections::HashSet<_> = (0..64).map(color).collect();
        assert_eq!(colors.len(), 64);
        assert_eq!(color(0), PRIMARY);
    }
}
