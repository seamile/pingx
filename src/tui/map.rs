use super::*;
use ratatui::buffer::Buffer;
use ratatui::widgets::Widget;
use ratatui::widgets::canvas::{Canvas, Line};
use std::sync::OnceLock;

type Country = (String, Vec<Vec<[i32; 2]>>);

fn countries() -> &'static [Country] {
    static COUNTRIES: OnceLock<Vec<Country>> = OnceLock::new();
    COUNTRIES.get_or_init(|| {
        serde_json::from_str(include_str!("assets/countries-50m.json"))
            .expect("validated embedded Natural Earth map")
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    pub x: [f64; 2],
    pub y: [f64; 2],
}

impl View {
    pub fn longitude(self, longitude: f64) -> f64 {
        let center = (self.x[0] + self.x[1]) / 2.0;
        center + (longitude - center + 180.0).rem_euclid(360.0) - 180.0
    }
}

pub(super) fn unwrap_route(route: &mut [(f64, f64)]) {
    for index in 1..route.len() {
        let previous = route[index - 1].0;
        let longitude = &mut route[index].0;
        *longitude -= ((*longitude - previous + 180.0) / 360.0).floor() * 360.0;
    }
}

pub(super) struct MapCache {
    view: View,
    theme: theme::Theme,
    buffer: Buffer,
}

pub(super) struct ViewCache {
    locations: Vec<(f64, f64, Option<String>)>,
    pub(super) route: Vec<(f64, f64)>,
    size: Rect,
    cell_ratio_bits: u64,
    pub(super) view: View,
}

pub(super) fn cached_view(
    locations: &[(f64, f64, Option<&str>)],
    size: Rect,
    cell_ratio: f64,
    cache: &std::cell::RefCell<Option<ViewCache>>,
) -> View {
    cached_view_with_route(locations, &[], size, cell_ratio, cache)
}

pub(super) fn cached_route_view(
    route: &[(f64, f64)],
    locations: &[(f64, f64, Option<&str>)],
    size: Rect,
    cell_ratio: f64,
    cache: &std::cell::RefCell<Option<ViewCache>>,
) -> View {
    cached_view_with_route(locations, route, size, cell_ratio, cache)
}

fn cached_view_with_route(
    locations: &[(f64, f64, Option<&str>)],
    route: &[(f64, f64)],
    size: Rect,
    cell_ratio: f64,
    cache: &std::cell::RefCell<Option<ViewCache>>,
) -> View {
    let keys = locations
        .iter()
        .map(|(longitude, latitude, country)| (*longitude, *latitude, country.map(str::to_string)))
        .collect::<Vec<_>>();
    let mut cache = cache.borrow_mut();
    if let Some(cached) = cache.as_ref()
        && cached.locations == keys
        && cached.route == route
        && cached.size == size
        && cached.cell_ratio_bits == cell_ratio.to_bits()
    {
        return cached.view;
    }
    let view = if let Some(cached) = cache.as_ref()
        && cached.size == size
        && cached.cell_ratio_bits == cell_ratio.to_bits()
        && !cached.route.is_empty()
        && route.starts_with(&cached.route)
        && shared_country(locations) == shared_country(&cached.locations)
        && let Some(adjusted) = adjust_view(cached.view, route, locations)
    {
        adjusted
    } else if route.is_empty() {
        view(locations, size, cell_ratio)
    } else {
        route_view(route, locations, size, cell_ratio)
    };
    *cache = Some(ViewCache {
        locations: keys,
        route: route.to_vec(),
        size,
        cell_ratio_bits: cell_ratio.to_bits(),
        view,
    });
    view
}

fn shared_country<Code: AsRef<str>>(locations: &[(f64, f64, Option<Code>)]) -> Option<&str> {
    let country = locations.first()?.2.as_ref()?.as_ref();
    locations
        .iter()
        .all(|point| point.2.as_ref().map(AsRef::as_ref) == Some(country))
        .then_some(country)
}

fn adjust_view(
    current: View,
    route: &[(f64, f64)],
    locations: &[(f64, f64, Option<&str>)],
) -> Option<View> {
    let bounds = route_bounds(route, locations);
    let shift = |axis: [f64; 2], needed: [f64; 2]| {
        let left = needed[1] - axis[1];
        let right = needed[0] - axis[0];
        if left > right {
            return None;
        }
        let offset = 0.0_f64.clamp(left, right);
        Some([axis[0] + offset, axis[1] + offset])
    };
    Some(View {
        x: shift(current.x, bounds.x)?,
        y: shift(current.y, bounds.y)?,
    })
}

pub(super) fn view(locations: &[(f64, f64, Option<&str>)], size: Rect, cell_ratio: f64) -> View {
    if locations.is_empty() {
        return fit(
            View {
                x: [-180.0, 180.0],
                y: [-90.0, 90.0],
            },
            size,
            cell_ratio,
        );
    }
    let country = shared_country(locations);
    let points: Vec<(f64, f64)> = country
        .and_then(|code| countries().iter().find(|country| country.0 == code))
        .map(|country| {
            country
                .1
                .iter()
                .flatten()
                .map(|point| (f64::from(point[0]) / 100.0, f64::from(point[1]) / 100.0))
                .collect()
        })
        .unwrap_or_else(|| locations.iter().map(|point| (point.0, point.1)).collect());
    let mut longitudes: Vec<_> = points
        .iter()
        .map(|point| point.0.rem_euclid(360.0))
        .collect();
    longitudes.sort_by(f64::total_cmp);
    let mut largest_gap = -1.0;
    let mut first = longitudes[0];
    for index in 0..longitudes.len() {
        let next = longitudes[(index + 1) % longitudes.len()]
            + if index + 1 == longitudes.len() {
                360.0
            } else {
                0.0
            };
        let gap = next - longitudes[index];
        if gap > largest_gap {
            largest_gap = gap;
            first = next.rem_euclid(360.0);
        }
    }
    if first > 180.0 {
        first -= 360.0;
    }
    let span = (360.0 - largest_gap).max(2.0);
    let min_lat = points.iter().map(|point| point.1).fold(90.0, f64::min);
    let max_lat = points.iter().map(|point| point.1).fold(-90.0, f64::max);
    let lat_span = (max_lat - min_lat).max(2.0);
    fit(
        View {
            x: [first - span * 0.1, first + span * 1.1],
            y: [min_lat - lat_span * 0.1, max_lat + lat_span * 0.1],
        },
        size,
        cell_ratio,
    )
}

fn route_view(
    route: &[(f64, f64)],
    locations: &[(f64, f64, Option<&str>)],
    size: Rect,
    cell_ratio: f64,
) -> View {
    let mut bounds = route_bounds(route, locations);
    if shared_country(locations).is_some() {
        let country = view(locations, size, cell_ratio);
        let center = (country.x[0] + country.x[1]) / 2.0;
        let offset = bounds.longitude(center) - center;
        bounds.x[0] = bounds.x[0].min(country.x[0] + offset);
        bounds.x[1] = bounds.x[1].max(country.x[1] + offset);
        bounds.y[0] = bounds.y[0].min(country.y[0]);
        bounds.y[1] = bounds.y[1].max(country.y[1]);
    }
    fit(bounds, size, cell_ratio)
}

fn route_bounds(route: &[(f64, f64)], locations: &[(f64, f64, Option<&str>)]) -> View {
    let mut bounds = View {
        x: [f64::INFINITY, f64::NEG_INFINITY],
        y: [90.0, -90.0],
    };
    let include = |bounds: &mut View, longitude: f64, latitude: f64| {
        bounds.x[0] = bounds.x[0].min(longitude);
        bounds.x[1] = bounds.x[1].max(longitude);
        bounds.y[0] = bounds.y[0].min(latitude);
        bounds.y[1] = bounds.y[1].max(latitude);
    };
    for &(longitude, latitude) in route {
        include(&mut bounds, longitude, latitude);
    }
    let main = bounds;
    for &(longitude, latitude, _) in locations {
        include(&mut bounds, main.longitude(longitude), latitude);
    }
    for axis in [&mut bounds.x, &mut bounds.y] {
        let center = (axis[0] + axis[1]) / 2.0;
        let half = (axis[1] - axis[0]).max(2.0) * 0.6;
        *axis = [center - half, center + half];
    }
    bounds
}

fn fit(mut view: View, size: Rect, cell_ratio: f64) -> View {
    let ratio = f64::from(size.width.max(1)) / f64::from(size.height.max(1)) * cell_ratio;
    let center_x = (view.x[0] + view.x[1]) / 2.0;
    let center_y = (view.y[0] + view.y[1]) / 2.0;
    let mut width = view.x[1] - view.x[0];
    let mut height = view.y[1] - view.y[0];
    if width / height < ratio {
        width = height * ratio;
    } else {
        height = width / ratio;
    }
    let center_y = if height <= 180.0 {
        center_y.clamp(-90.0 + height / 2.0, 90.0 - height / 2.0)
    } else {
        0.0
    };
    view.x = [center_x - width / 2.0, center_x + width / 2.0];
    view.y = [center_y - height / 2.0, center_y + height / 2.0];
    view
}

pub(super) fn draw_base(
    frame: &mut Frame,
    area: Rect,
    view: View,
    cache: &std::cell::RefCell<Option<MapCache>>,
) {
    let mut cache = cache.borrow_mut();
    if cache.as_ref().is_none_or(|cached| {
        cached.view != view || cached.buffer.area != area || cached.theme != theme()
    }) {
        let mut buffer = Buffer::empty(area);
        Canvas::default()
            .background_color(theme().background.unwrap_or(ratatui::style::Color::Reset))
            .x_bounds(view.x)
            .y_bounds(view.y)
            .paint(|context| {
                for (_, rings) in countries() {
                    for ring in rings {
                        for pair in ring.windows(2) {
                            let x1 = view.longitude(f64::from(pair[0][0]) / 100.0);
                            let longitude = f64::from(pair[1][0]) / 100.0;
                            let x2 = x1 + (longitude - x1 + 180.0).rem_euclid(360.0) - 180.0;
                            let y1 = f64::from(pair[0][1]) / 100.0;
                            let y2 = f64::from(pair[1][1]) / 100.0;
                            if y1.max(y2) < view.y[0] || y1.min(y2) > view.y[1] {
                                continue;
                            }
                            let first_shift = ((view.x[0] - x1.max(x2)) / 360.0).ceil() as i32;
                            let last_shift = ((view.x[1] - x1.min(x2)) / 360.0).floor() as i32;
                            for copy in first_shift..=last_shift {
                                let shift = f64::from(copy) * 360.0;
                                context.draw(&Line {
                                    x1: x1 + shift,
                                    y1,
                                    x2: x2 + shift,
                                    y2,
                                    color: theme().secondary,
                                });
                            }
                        }
                    }
                }
            })
            .render(area, &mut buffer);
        *cache = Some(MapCache {
            view,
            theme: theme(),
            buffer,
        });
    }
    let cached = &cache.as_ref().unwrap().buffer;
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            frame.buffer_mut()[(x, y)] = cached[(x, y)].clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(country: Option<&str>) -> TuiTraceNode {
        TuiTraceNode {
            ip: "1.1.1.1".into(),
            rtt_ms: 1.0,
            location: None,
            latitude: Some(0.0),
            longitude: Some(0.0),
            country: country.map(str::to_string),
            destination: false,
        }
    }
    #[test]
    fn map_data_and_whole_country_view() {
        assert!(countries().len() > 230);
        assert!(
            countries()
                .iter()
                .flat_map(|country| &country.1)
                .map(Vec::len)
                .sum::<usize>()
                > 90000
        );
        let cn = node(Some("CN"));
        let view = view(
            &[
                (116.4, 39.9, cn.country.as_deref()),
                (113.3, 23.1, cn.country.as_deref()),
            ],
            Rect::new(0, 0, 100, 30),
            0.5,
        );
        assert!(view.x[0] < 75.0 && view.x[1] > 134.0);
        assert!(view.y[0] < 20.0 && view.y[1] > 53.0);
    }
    #[test]
    fn international_missing_country_and_dateline() {
        let unknown = node(None);
        let view = view(
            &[
                (179.0, 30.0, unknown.country.as_deref()),
                (-179.0, 32.0, unknown.country.as_deref()),
            ],
            Rect::new(0, 0, 100, 30),
            0.5,
        );
        assert!(view.x[1] - view.x[0] < 10.0);
        assert!((view.longitude(-179.0) - view.longitude(179.0)).abs() < 3.0);
        let world = super::view(&[], Rect::new(0, 0, 120, 30), 0.5);
        assert_eq!(world.x[1] - world.x[0], 360.0);
        assert_eq!(world.y, [-90.0, 90.0]);
    }

    #[test]
    fn very_wide_map_preserves_projection_ratio_and_route_coverage() {
        let locations = [(110.0, 20.0, None), (125.0, 42.0, None)];
        let route = [(108.0, 18.0), (127.0, 44.0)];
        let area = Rect::new(0, 0, 1000, 12);
        let view = route_view(&route, &locations, area, 0.5);
        let geographic_ratio = (view.x[1] - view.x[0]) / (view.y[1] - view.y[0]);
        let cell_ratio = f64::from(area.width) / f64::from(area.height) * 0.5;
        assert!((geographic_ratio - cell_ratio).abs() < 0.01);
        assert!(route.iter().all(|(longitude, latitude)| {
            *longitude >= view.x[0]
                && *longitude <= view.x[1]
                && *latitude >= view.y[0]
                && *latitude <= view.y[1]
        }));
    }

    #[test]
    fn route_view_unwraps_longitudes_in_connection_order() {
        let locations = [
            (115.0, 35.0, Some("CN")),
            (10.0, 50.0, Some("DE")),
            (-120.0, 40.0, Some("US")),
        ];
        let route = [(115.0, 35.0), (10.0, 50.0), (-120.0, 40.0)];
        let view = route_view(&route, &locations, Rect::new(0, 0, 120, 30), 0.5);
        let projected = route.map(|(longitude, latitude)| (view.longitude(longitude), latitude));
        assert!(
            projected
                .iter()
                .all(|(longitude, _)| { *longitude >= view.x[0] && *longitude <= view.x[1] })
        );
        assert!((projected[1].0 - projected[0].0).abs() < 180.0);
        assert!((projected[2].0 - projected[1].0).abs() < 180.0);
        assert!(view.x[1] - view.x[0] < 360.0);
    }

    #[test]
    fn pacific_route_centers_on_its_unwrapped_path() {
        let locations = [
            (115.0, 35.0, Some("CN")),
            (140.0, 35.0, Some("JP")),
            (-120.0, 40.0, Some("US")),
        ];
        let mut route = [(115.0, 35.0), (140.0, 35.0), (-120.0, 40.0)];
        unwrap_route(&mut route);
        let view = route_view(&route, &locations, Rect::new(0, 0, 120, 30), 0.5);
        assert!(((view.x[0] + view.x[1]) / 2.0 - 177.5).abs() < 12.0);
        assert!((view.longitude(-120.0) - view.longitude(140.0)).abs() < 120.0);
    }

    #[test]
    fn route_across_the_date_line_stays_contiguous() {
        let locations = [(-179.0, 30.0, None), (179.0, 32.0, None)];
        let mut route = [(-179.0, 30.0), (179.0, 32.0)];
        unwrap_route(&mut route);
        let view = route_view(&route, &locations, Rect::new(0, 0, 100, 30), 0.5);
        assert!(((view.x[0] + view.x[1]) / 2.0 + 180.0).abs() < 3.0);
        assert!((view.longitude(-179.0) - view.longitude(179.0)).abs() < 3.0);
    }

    #[test]
    fn multi_wrap_route_is_projected_sequentially() {
        let locations = [
            (0.0, 0.0, None),
            (170.0, 10.0, None),
            (-20.0, 20.0, None),
            (150.0, 30.0, None),
            (-40.0, 40.0, None),
        ];
        let mut projected = [
            (0.0, 0.0),
            (170.0, 10.0),
            (-20.0, 20.0),
            (150.0, 30.0),
            (-40.0, 40.0),
        ];
        unwrap_route(&mut projected);
        let view = route_view(&projected, &locations, Rect::new(0, 0, 120, 30), 0.5);
        assert!(projected.windows(2).all(|pair| pair[1].0 - pair[0].0 > 0.0));
        assert!(projected.last().unwrap().0 - projected[0].0 > 360.0);
        assert!(
            projected
                .iter()
                .all(|(longitude, _)| *longitude >= view.x[0] && *longitude <= view.x[1])
        );
    }
    #[test]
    fn cached_map_is_reused_and_invalidated_on_resize() {
        let cache = std::cell::RefCell::new(None);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        let view = View {
            x: [-180.0, 180.0],
            y: [-90.0, 90.0],
        };
        terminal
            .draw(|frame| draw_base(frame, frame.area(), view, &cache))
            .unwrap();
        let first = cache.borrow().as_ref().unwrap().buffer.content().as_ptr();
        terminal
            .draw(|frame| draw_base(frame, frame.area(), view, &cache))
            .unwrap();
        assert_eq!(
            first,
            cache.borrow().as_ref().unwrap().buffer.content().as_ptr()
        );
        terminal.backend_mut().resize(80, 25);
        terminal
            .draw(|frame| draw_base(frame, frame.area(), view, &cache))
            .unwrap();
        assert_eq!(cache.borrow().as_ref().unwrap().buffer.area.width, 80);
    }
}
