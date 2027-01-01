use super::*;
use map_effect::{
    Marker as EffectMarker, marker_cell, marker_label_position, ripple_rings,
    selected_marker_visible,
};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Points};
use ratatui::widgets::{List, ListItem, ListState};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct MapMarker {
    longitude: f64,
    latitude: f64,
    symbol: &'static str,
    color: Color,
    selected: bool,
}

struct GeoIpLayout {
    portrait: bool,
    header: Rect,
    map: Rect,
    targets: Rect,
    footer: Rect,
}

fn geoip_shortcuts(state: &GeoIpState) -> Vec<(&'static str, &'static str)> {
    let mut shortcuts = vec![("↑/↓", "select target")];
    if state.targets.len() > 1 {
        shortcuts.push(("a", "toggle all"));
    }
    if !state.show_all && !state.targets.is_empty() {
        shortcuts.push(("r", "traceroute"));
    }
    shortcuts.push(("p", "ping"));
    shortcuts.push(("F2", "config"));
    shortcuts.push(("q", "quit"));
    shortcuts
}

fn geoip_layout(area: Rect, state: &GeoIpState) -> GeoIpLayout {
    let area = viewport(area);
    let shortcuts = geoip_shortcuts(state);
    let footer_height = footer_height(&shortcuts, area.width);
    let sections = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(footer_height),
    ])
    .split(area);
    let [horizontal_map, horizontal_targets] =
        Layout::horizontal([Constraint::Min(0), Constraint::Percentage(LIST_PANEL_WIDTH)])
            .areas(sections[1]);
    let portrait = horizontal_targets.width < MIN_LIST_PANEL_WIDTH || is_portrait(horizontal_map);
    let (map, targets) = if portrait {
        let [targets, map] = Layout::vertical([
            Constraint::Length(targets::height(state.targets.len())),
            Constraint::Min(0),
        ])
        .areas(sections[1]);
        (map, targets)
    } else {
        (horizontal_map, horizontal_targets)
    };
    GeoIpLayout {
        portrait,
        header: sections[0],
        map,
        targets,
        footer: sections[2],
    }
}

pub(super) fn draw_geoip(frame: &mut Frame, state: &GeoIpState) {
    if draw_minimum_size_notice(frame) {
        return;
    }
    let target_count = state.targets.len();
    let area = frame.area();
    let layout = geoip_layout(area, state);
    draw_header(
        frame,
        layout.header,
        "GEOIP",
        &[format!(
            "{target_count} {}",
            if target_count == 1 {
                "target"
            } else {
                "targets"
            }
        )],
        &state.status,
        None,
    );
    draw_map(frame, state, layout.map);
    draw_targets(frame, state, layout.targets, layout.portrait);
    let shortcuts = geoip_shortcuts(state);
    draw_footer(frame, layout.footer, &shortcuts);
    state.notifications.draw(frame);
}

fn draw_targets(frame: &mut Frame, state: &GeoIpState, area: Rect, grid: bool) {
    let selected = (!state.show_all).then_some(state.selected);
    let title = format!("Targets · {}", state.targets.len());
    if grid {
        let count = state.targets.len();
        let scroll = if state.show_all {
            targets::Scroll::default()
        } else {
            state.scroll
        };
        targets::Grid::new(
            area,
            targets::pane_rows(count),
            selected.and_then(|index| targets::locate(index, count)),
            &scroll,
        )
        .draw(frame, title, |pane, row, width| {
            let index = targets::global_index(pane, row, count)?;
            let target = state.targets.get(index)?;
            Some(Line::styled(
                truncate(&target.label, width),
                Style::default(),
            ))
        });
        return;
    }
    let items = state
        .targets
        .iter()
        .map(|target| ListItem::new(truncate(&target.label, area.width.saturating_sub(6))))
        .collect::<Vec<_>>();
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
        state.targets.len(),
        selection.offset(),
    );
}

fn draw_map(frame: &mut Frame, state: &GeoIpState, area: Rect) {
    let mode = if local_target(state).is_some() {
        "Local"
    } else {
        "All"
    };
    let block = panel(format!("Map · {mode}"));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let cell = cell_dimensions();
    let view = geoip_view(state, inner, cell.0 / cell.1);
    map::draw_base(frame, inner, view, &state.map_cache);

    let mut markers = BTreeMap::new();
    for (index, longitude, latitude) in marker_locations(state) {
        let longitude = view.longitude(longitude);
        let cell = marker_cell(longitude, latitude, view, inner);
        let selected = !state.show_all && index == state.selected;
        let (symbol, color) = if selected {
            ("▲", theme().destination)
        } else {
            ("●", theme().intermediate)
        };
        let marker = MapMarker {
            longitude,
            latitude,
            symbol,
            color,
            selected,
        };
        let entry = markers.entry(cell).or_insert(marker);
        if marker.selected && !entry.selected {
            *entry = marker;
        }
    }

    let ripple_marker = markers
        .values()
        .find(|marker| marker.selected)
        .copied()
        .zip(state.ripple_started_at);
    let ripples = ripple_marker
        .map(|(marker, started_at)| {
            ripple_rings(
                EffectMarker {
                    longitude: marker.longitude,
                    latitude: marker.latitude,
                    color: marker.color,
                },
                started_at,
                Instant::now(),
                view,
                inner,
                cell,
            )
        })
        .unwrap_or_default();
    frame.render_widget(
        Canvas::default()
            .background_color(theme().background.unwrap_or(ratatui::style::Color::Reset))
            .x_bounds(view.x)
            .y_bounds(view.y)
            .paint(|context| {
                for (points, color) in &ripples {
                    context.draw(&Points::new(points, *color));
                }
                for ((column, row), marker) in &markers {
                    if marker.selected && !selected_marker_visible(state.pulse) {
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

    if !state.show_all
        && let Some(target) = state.targets.get(state.selected)
    {
        location::draw(
            frame,
            target.location.as_deref().unwrap_or("unknown location"),
            area,
        );
    }
}

fn marker_locations(state: &GeoIpState) -> Vec<(usize, f64, f64)> {
    let selected = local_target(state);
    state
        .targets
        .iter()
        .enumerate()
        .filter(|(index, target)| {
            let Some(selected) = selected else {
                return true;
            };
            *index == state.selected
                || (selected.country_code.is_some() && target.country_code == selected.country_code)
        })
        .filter_map(|(index, target)| {
            let coordinates = target.coordinates.as_ref()?;
            Some((index, coordinates.longitude, coordinates.latitude))
        })
        .collect()
}

fn geoip_view(state: &GeoIpState, area: Rect, cell_ratio: f64) -> map::View {
    let locations = marker_locations(state)
        .into_iter()
        .map(|(index, longitude, latitude)| {
            let country = state.targets[index].country_code.as_deref();
            (longitude, latitude, country)
        })
        .collect::<Vec<_>>();
    let regional = if state.show_all {
        shared_country(&locations).is_some()
    } else {
        local_target(state).is_some()
    };
    let scoped = if regional { &locations[..] } else { &[] };
    map::cached_view(scoped, area, cell_ratio, &state.map_view_cache)
}

fn shared_country<'a>(locations: &[(f64, f64, Option<&'a str>)]) -> Option<&'a str> {
    let country = locations.first()?.2?;
    locations
        .iter()
        .all(|location| location.2 == Some(country))
        .then_some(country)
}

fn local_target(state: &GeoIpState) -> Option<&TuiGeoIpTarget> {
    if state.show_all {
        return None;
    }
    state
        .targets
        .get(state.selected)
        .filter(|target| target.coordinates.is_some())
}

pub(super) fn hit_test(state: &GeoIpState, area: Rect, column: u16, row: u16) -> Option<usize> {
    let layout = geoip_layout(area, state);
    let targets = panel("Targets").inner(layout.targets);
    if targets.contains((column, row).into()) {
        if layout.portrait {
            let selected = (!state.show_all).then_some(state.selected);
            let count = state.targets.len();
            let scroll = if state.show_all {
                targets::Scroll::default()
            } else {
                state.scroll
            };
            let (pane, row) = targets::Grid::new(
                layout.targets,
                targets::pane_rows(count),
                selected.and_then(|index| targets::locate(index, count)),
                &scroll,
            )
            .hit_test(column, row)?;
            let index = targets::global_index(pane, row, count)?;
            return (index < state.targets.len()).then_some(index);
        }
        let visible_height = usize::from(targets.height);
        if visible_height == 0 || state.targets.is_empty() {
            return None;
        }
        let first_visible = if state.show_all {
            0
        } else {
            state
                .selected
                .saturating_add(1)
                .saturating_sub(visible_height)
        };
        let index = first_visible + usize::from(row - targets.y);
        return (index < state.targets.len()).then_some(index);
    }

    let map = panel("Map").inner(layout.map);
    if column < map.x || column >= map.right() || row < map.y || row >= map.bottom() {
        return None;
    }
    let cell = cell_dimensions();
    let view = geoip_view(state, map, cell.0 / cell.1);
    let clicked = (column - map.x, row - map.y);
    marker_locations(state)
        .into_iter()
        .find_map(|(index, longitude, latitude)| {
            (marker_cell(view.longitude(longitude), latitude, view, map) == clicked)
                .then_some(index)
        })
}

pub(super) fn contains_targets(state: &GeoIpState, area: Rect, column: u16, row: u16) -> bool {
    let targets = geoip_layout(area, state).targets;
    targets.contains((column, row).into())
}

pub(super) fn sync_scroll(state: &mut GeoIpState) {
    if state.show_all {
        return;
    }
    if let Some((pane, row)) = targets::locate(state.selected, state.targets.len()) {
        state.scroll.select(pane, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIPPLE_MAX_COLUMNS: i32 = 6;
    const RIPPLE_MAX_ROWS: i32 = 3;

    fn target(
        label: &str,
        location: Option<&str>,
        country: Option<&str>,
        coordinates: Option<(f64, f64)>,
    ) -> TuiGeoIpTarget {
        let coordinates = coordinates.map(|(longitude, latitude)| TuiGeoCoordinates {
            longitude,
            latitude,
        });
        TuiGeoIpTarget {
            label: label.to_string(),
            target_ref: TuiTargetRef {
                target: label.to_string(),
                host: label.to_string(),
                address: String::new(),
            },
            location: location.map(str::to_string),
            country_code: country.map(str::to_string),
            coordinates,
        }
    }

    fn find_text(buffer: &ratatui::buffer::Buffer, text: &str) -> Option<(u16, u16)> {
        let width = text.chars().count();
        if width == 0 || width > usize::from(buffer.area.width) {
            return None;
        }
        (0..buffer.area.height).find_map(|row| {
            let row_text: Vec<_> = (0..buffer.area.width)
                .map(|column| buffer[(column, row)].symbol())
                .collect();
            row_text
                .windows(width)
                .position(|window| window.concat() == text)
                .map(|column| (column as u16, row))
        })
    }

    fn marker_position(state: &GeoIpState, index: usize) -> ((u16, u16), map::View, Rect) {
        let layout = geoip_layout(Rect::new(0, 0, 120, 30), state);
        let map = panel("Map").inner(layout.map);
        let cell = cell_dimensions();
        let view = geoip_view(state, map, cell.0 / cell.1);
        let target = &state.targets[index];
        let coordinates = target.coordinates.as_ref().unwrap();
        let position = marker_cell(
            view.longitude(coordinates.longitude),
            coordinates.latitude,
            view,
            map,
        );
        (position, view, map)
    }

    fn ripple_surrounds(
        terminal: &Terminal<ratatui::backend::TestBackend>,
        map: Rect,
        marker: (u16, u16),
    ) -> bool {
        let buffer = terminal.backend().buffer();
        (0..map.height).any(|row| {
            (0..map.width).any(|column| {
                let cell = &buffer[(map.x + column, map.y + row)];
                cell.symbol()
                    .chars()
                    .any(|character| ('\u{2800}'..='\u{28ff}').contains(&character))
                    && cell.fg != theme().secondary
                    && (column as i32 - i32::from(marker.0)).abs() <= RIPPLE_MAX_COLUMNS
                    && (row as i32 - i32::from(marker.1)).abs() <= RIPPLE_MAX_ROWS
            })
        })
    }

    #[test]
    fn multiple_targets_default_to_a_global_map_with_yellow_markers() {
        let state = geoip_state(vec![
            target(
                "1.1.1.1",
                Some("Sydney, New South Wales, Australia"),
                Some("AU"),
                Some((151.2, -33.9)),
            ),
            target(
                "8.8.8.8",
                Some("Mountain View, California, United States"),
                Some("US"),
                Some((-122.1, 37.4)),
            ),
        ]);
        assert!(state.show_all);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(
            buffer
                .content()
                .iter()
                .filter(|cell| cell.symbol() == "●" && cell.fg == theme().intermediate)
                .count(),
            2
        );
        assert!(!buffer.content().iter().any(|cell| cell.symbol() == "▲"));
        assert!(find_text(buffer, "Map · All").is_some());
        assert!(find_text(buffer, "toggle all").is_some());
        assert!(find_text(buffer, "Sydney, New South Wales, Australia").is_none());
        let layout = geoip_layout(Rect::new(0, 0, 120, 30), &state);
        let map = panel("Map").inner(layout.map);
        let cell = cell_dimensions();
        let view = geoip_view(&state, map, cell.0 / cell.1);
        assert!((view.x[1] - view.x[0] - 360.0).abs() < f64::EPSILON);
    }

    #[test]
    fn one_target_uses_the_local_map_and_a_red_triangle() {
        let state = geoip_state(vec![target(
            "1.1.1.1",
            Some("Guangzhou, Guangdong, China"),
            Some("CN"),
            Some((113.3, 23.1)),
        )]);
        assert!(!state.show_all);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == "▲" && cell.fg == theme().destination)
        );
        assert!(find_text(buffer, "Map · Local").is_some());
        assert!(find_text(buffer, "Guangzhou, Guangdong, China").is_some());
        assert!(find_text(buffer, "toggle all").is_none());
        let layout = geoip_layout(Rect::new(0, 0, 120, 30), &state);
        let map = panel("Map").inner(layout.map);
        let cell = cell_dimensions();
        let view = geoip_view(&state, map, cell.0 / cell.1);
        assert!(view.x[1] - view.x[0] > 30.0);
    }

    #[test]
    fn navigation_and_a_toggle_global_and_local_views() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", None, Some("AU"), Some((151.2, -33.9))),
            target("8.8.8.8", None, Some("US"), Some((-122.1, 37.4))),
        ]);
        update_geoip(&mut state, TuiEvent::Navigate(1));
        assert_eq!((state.selected, state.show_all), (0, false));
        update_geoip(&mut state, TuiEvent::ToggleAll);
        assert!(state.show_all);
        update_geoip(&mut state, TuiEvent::Navigate(-1));
        assert_eq!((state.selected, state.show_all), (1, false));

        let mut single = geoip_state(vec![target(
            "1.1.1.1",
            None,
            Some("AU"),
            Some((151.2, -33.9)),
        )]);
        update_geoip(&mut single, TuiEvent::ToggleAll);
        assert!(!single.show_all);
    }

    #[test]
    fn target_navigation_wraps_at_both_ends() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", None, Some("AU"), Some((151.2, -33.9))),
            target("8.8.8.8", None, Some("US"), Some((-122.1, 37.4))),
            target("203.0.113.1", None, None, None),
        ]);
        state.show_all = false;
        state.selected = 0;

        update_geoip(&mut state, TuiEvent::Navigate(-1));
        assert_eq!(state.selected, 2);
        update_geoip(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 0);
        update_geoip(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn wheel_navigates_only_while_over_the_targets_panel() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", None, Some("AU"), Some((151.2, -33.9))),
            target("8.8.8.8", None, Some("US"), Some((-122.1, 37.4))),
        ]);
        let area = Rect::new(0, 0, 120, 30);
        let targets = geoip_layout(area, &state).targets;
        update_geoip(
            &mut state,
            TuiEvent::Scroll {
                column: targets.x,
                row: targets.y + 1,
                width: area.width,
                height: area.height,
                delta: 1,
            },
        );
        assert_eq!((state.selected, state.show_all), (0, false));
        update_geoip(
            &mut state,
            TuiEvent::Scroll {
                column: targets.x,
                row: targets.y + 1,
                width: area.width,
                height: area.height,
                delta: 1,
            },
        );
        assert_eq!(state.selected, 1);
        update_geoip(
            &mut state,
            TuiEvent::Scroll {
                column: targets.x.saturating_sub(1),
                row: targets.y + 1,
                width: area.width,
                height: area.height,
                delta: -1,
            },
        );
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn list_and_map_clicks_select_targets_and_overlap_uses_the_first_row() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", None, None, Some((10.0, 20.0))),
            target("2.2.2.2", None, None, Some((10.0, 20.0))),
        ]);
        let area = Rect::new(0, 0, 120, 30);
        let layout = geoip_layout(area, &state);

        let targets = panel("Targets").inner(layout.targets);
        assert_eq!(hit_test(&state, area, targets.x, targets.y + 1), Some(1));
        update_geoip(
            &mut state,
            TuiEvent::Mouse {
                column: targets.x,
                row: targets.y + 1,
                width: area.width,
                height: area.height,
            },
        );
        assert_eq!((state.selected, state.show_all), (1, false));

        state.show_all = true;
        refresh_geoip_ripple(&mut state);
        let map = panel("Map").inner(layout.map);
        let cell = cell_dimensions();
        let locations = marker_locations(&state);
        let view = geoip_view(&state, map, cell.0 / cell.1);
        let marker = marker_cell(view.longitude(locations[0].1), locations[0].2, view, map);
        assert_eq!(
            hit_test(&state, area, map.x + marker.0, map.y + marker.1),
            Some(0)
        );
    }

    #[test]
    fn vertical_layout_uses_the_horizontal_map_aspect() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", None, Some("AU"), Some((151.2, -33.9))),
            target("8.8.8.8", None, Some("US"), Some((-122.1, 37.4))),
        ]);
        state.show_all = false;
        let horizontal = geoip_layout(Rect::new(0, 0, 80, 36), &state);
        assert!(!horizontal.portrait);
        assert_eq!(horizontal.map.height * 2, horizontal.map.width);
        assert_eq!(horizontal.map.right(), horizontal.targets.x);

        let vertical = geoip_layout(Rect::new(0, 0, 80, 37), &state);
        assert!(vertical.portrait);
        assert_eq!(vertical.targets.y, vertical.header.bottom());
        assert_eq!(vertical.targets.bottom(), vertical.map.y);
    }

    #[test]
    fn portrait_targets_draw_above_the_map_and_use_the_same_cells_for_clicks() {
        let mut state = geoip_state(vec![
            target("first", None, None, Some((151.2, -33.9))),
            target("second", None, None, Some((-122.1, 37.4))),
            target("third", None, None, None),
        ]);
        let area = Rect::new(0, 0, 80, 68);
        let layout = geoip_layout(area, &state);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        let first = find_text(buffer, "first").unwrap();
        let second = find_text(buffer, "second").unwrap();
        let third = find_text(buffer, "third").unwrap();
        assert_eq!(first, (2, layout.targets.y + 1));
        assert_eq!(second, (2, layout.targets.y + 2));
        assert_eq!(third, (42, layout.targets.y + 1));
        assert_eq!(layout.targets.y, layout.header.bottom());
        assert_eq!(layout.targets.bottom(), layout.map.y);
        assert_eq!(layout.map.width, area.width);
        assert_eq!(layout.map.bottom(), layout.footer.y);
        assert_eq!(hit_test(&state, area, first.0, first.1), Some(0));
        assert_eq!(hit_test(&state, area, second.0, second.1), Some(1));
        assert_eq!(hit_test(&state, area, third.0, third.1), Some(2));

        let map = panel("Map").inner(layout.map);
        let cell = cell_dimensions();
        let view = geoip_view(&state, map, cell.0 / cell.1);
        let (x, y) = marker_cell(view.longitude(151.2), -33.9, view, map);
        let (x, y) = (map.x + x, map.y + y);
        assert_eq!(buffer[(x, y)].symbol(), "●");
        assert_eq!(hit_test(&state, area, x, y), Some(0));

        update_geoip(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 0);
        update_geoip(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 1);
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        let (x, y) = find_text(buffer, "second").unwrap();
        assert!(buffer[(x, y)].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn portrait_geoip_target_panes_scroll_independently() {
        let targets = (0..14)
            .map(|index| target(&format!("host-{index}"), None, None, None))
            .collect();
        let mut state = geoip_state(targets);
        state.show_all = false;
        let area = Rect::new(0, 0, 76, 59);
        let layout = geoip_layout(area, &state);
        let target_area = panel("Targets").inner(layout.targets);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        let row_text = |terminal: &Terminal<ratatui::backend::TestBackend>, row: u16| {
            (target_area.x..target_area.right())
                .map(|column| terminal.backend().buffer()[(column, row)].symbol())
                .collect::<String>()
        };

        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let first_row = row_text(&terminal, target_area.y);
        assert!(first_row.contains("host-0"));
        assert!(first_row.contains("host-7"));

        for _ in 0..6 {
            update_geoip(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 6);
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let first_row = row_text(&terminal, target_area.y);
        assert!(first_row.contains("host-1"));
        assert!(first_row.contains("host-7"));

        update_geoip(&mut state, TuiEvent::Navigate(1));
        assert_eq!(state.selected, 7);
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let first_row = row_text(&terminal, target_area.y);
        assert!(first_row.contains("host-1"));
        assert!(first_row.contains("host-7"));

        for _ in 0..6 {
            update_geoip(&mut state, TuiEvent::Navigate(1));
        }
        assert_eq!(state.selected, 13);
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let first_row = row_text(&terminal, target_area.y);
        assert!(first_row.contains("host-1"));
        assert!(first_row.contains("host-8"));
    }

    #[test]
    fn missing_coordinates_stay_in_the_list_and_use_the_global_map() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", None, Some("AU"), Some((151.2, -33.9))),
            target("203.0.113.1", Some("unknown location"), None, None),
        ]);
        state.selected = 1;
        state.show_all = false;
        refresh_geoip_ripple(&mut state);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        assert!(find_text(buffer, "203.0.113.1").is_some());
        assert!(find_text(buffer, "unknown location").is_some());
        assert!(find_text(buffer, "Map · All").is_some());
        assert!(!buffer.content().iter().any(|cell| cell.symbol() == "▲"));
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == "●" && cell.fg == theme().intermediate)
        );
        assert_eq!(state.ripple_started_at, None);
    }

    #[test]
    fn selected_marker_blinks_and_keeps_the_shared_ripple() {
        let mut state = geoip_state(vec![target(
            "1.1.1.1",
            Some("Guangzhou, Guangdong, China"),
            Some("CN"),
            Some((113.3, 23.1)),
        )]);
        state.ripple_started_at = Some(Instant::now() - Duration::from_millis(450));
        let symbol_count = |state: &GeoIpState| {
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
            terminal.draw(|frame| draw_geoip(frame, state)).unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .filter(|cell| cell.symbol() == "▲")
                .count()
        };
        assert_eq!(symbol_count(&state), 1);
        update_geoip(&mut state, TuiEvent::Tick);
        assert_eq!(symbol_count(&state), 0);
        update_geoip(&mut state, TuiEvent::Tick);
        assert_eq!(symbol_count(&state), 1);

        update_geoip(&mut state, TuiEvent::Tick);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let (position, _, map) = marker_position(&state, 0);
        assert!(ripple_surrounds(&terminal, map, position));
    }

    #[test]
    fn markers_are_drawn_at_their_longitude_and_latitude() {
        let state = geoip_state(vec![
            target("1.1.1.1", None, None, Some((151.2, -33.9))),
            target("8.8.8.8", None, None, Some((-122.1, 37.4))),
        ]);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        for index in 0..state.targets.len() {
            let (position, _, map) = marker_position(&state, index);
            assert_eq!(
                buffer[(map.x + position.0, map.y + position.1)].symbol(),
                "●"
            );
        }
    }

    #[test]
    fn all_view_uses_the_country_when_every_target_shares_one() {
        let state = geoip_state(vec![
            target("1.1.1.1", None, Some("CN"), Some((113.3, 23.1))),
            target("2.2.2.2", None, Some("CN"), Some((116.4, 39.9))),
        ]);
        assert!(state.show_all);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(
            buffer
                .content()
                .iter()
                .filter(|cell| cell.symbol() == "●" && cell.fg == theme().intermediate)
                .count(),
            2
        );
        let (_, view, _) = marker_position(&state, 0);
        assert!(view.x[1] - view.x[0] < 360.0);
        assert!(view.x[0] < 113.3 && view.x[1] > 116.4);
        assert!(view.y[0] < 23.1 && view.y[1] > 39.9);
    }

    #[test]
    fn selected_view_also_marks_targets_in_the_same_country() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", None, Some("CN"), Some((113.3, 23.1))),
            target("2.2.2.2", None, Some("CN"), Some((116.4, 39.9))),
            target("8.8.8.8", None, Some("US"), Some((-122.1, 37.4))),
        ]);
        update_geoip(&mut state, TuiEvent::Navigate(1));
        assert_eq!((state.selected, state.show_all), (0, false));

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == "▲" && cell.fg == theme().destination)
        );
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == "●" && cell.fg == theme().intermediate)
        );
        let (selected, _, map) = marker_position(&state, 0);
        let (same_country, _, _) = marker_position(&state, 1);
        assert_eq!(
            buffer[(map.x + selected.0, map.y + selected.1)].symbol(),
            "▲"
        );
        assert_eq!(
            buffer[(map.x + same_country.0, map.y + same_country.1)].symbol(),
            "●"
        );
        assert_eq!(marker_locations(&state).len(), 2);
    }

    #[test]
    fn footer_offers_ping_switch() {
        let state = geoip_state(vec![target("1.1.1.1", None, None, None)]);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("ping"), "{text}");
    }

    #[test]
    fn footer_only_offers_traceroute_for_a_selected_target() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", Some("AU"), None, None),
            target("8.8.8.8", Some("US"), None, None),
        ]);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        assert!(
            !buffer_text(terminal.backend().buffer()).contains("traceroute"),
            "all view should not offer traceroute"
        );

        state.show_all = false;
        state.selected = 1;
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        assert!(
            buffer_text(terminal.backend().buffer()).contains("traceroute"),
            "selected view should offer traceroute"
        );
    }

    #[test]
    fn footer_wraps_and_remains_visible_when_narrow() {
        let mut state = geoip_state(vec![
            target("1.1.1.1", None, Some("AU"), Some((151.2, -33.9))),
            target("8.8.8.8", None, Some("US"), Some((-122.1, 37.4))),
        ]);
        state.show_all = false;
        let area = Rect::new(0, 0, 76, 24);
        let layout = geoip_layout(area, &state);
        assert!(layout.footer.height > 3);
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw_geoip(frame, &state)).unwrap();
        let buffer = terminal.backend().buffer();
        let footer: String = (layout.footer.y..layout.footer.bottom())
            .flat_map(|row| {
                (layout.footer.x..layout.footer.right())
                    .map(move |column| buffer[(column, row)].symbol())
            })
            .collect();
        for action in [
            "select target",
            "toggle all",
            "traceroute",
            "ping",
            "config",
            "quit",
        ] {
            assert!(footer.contains(action), "{action} missing: {footer}");
        }
    }

    fn buffer_text(buffer: &ratatui::buffer::Buffer) -> String {
        buffer.content().iter().map(|cell| cell.symbol()).collect()
    }
}
