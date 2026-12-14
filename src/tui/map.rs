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

pub(super) struct MapCache {
    view: View,
    buffer: Buffer,
}

pub(super) struct ViewCache {
    locations: Vec<(f64, f64, Option<String>)>,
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
    let keys = locations
        .iter()
        .map(|(longitude, latitude, country)| (*longitude, *latitude, country.map(str::to_string)))
        .collect::<Vec<_>>();
    let mut cache = cache.borrow_mut();
    if let Some(cached) = cache.as_ref()
        && cached.locations == keys
        && cached.size == size
        && cached.cell_ratio_bits == cell_ratio.to_bits()
    {
        return cached.view;
    }
    let view = view(locations, size, cell_ratio);
    *cache = Some(ViewCache {
        locations: keys,
        size,
        cell_ratio_bits: cell_ratio.to_bits(),
        view,
    });
    view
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
    let country = locations[0].2.filter(|country| {
        locations
            .iter()
            .all(|location| location.2 == Some(*country))
    });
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
    if cache
        .as_ref()
        .is_none_or(|cached| cached.view != view || cached.buffer.area != area)
    {
        let mut buffer = Buffer::empty(area);
        Canvas::default()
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
                            for shift in [-360.0, 0.0, 360.0] {
                                if (x1 + shift).max(x2 + shift) < view.x[0]
                                    || (x1 + shift).min(x2 + shift) > view.x[1]
                                    || y1.max(y2) < view.y[0]
                                    || y1.min(y2) > view.y[1]
                                {
                                    continue;
                                }
                                context.draw(&Line {
                                    x1: x1 + shift,
                                    y1,
                                    x2: x2 + shift,
                                    y2,
                                    color: BORDER,
                                });
                            }
                        }
                    }
                }
            })
            .render(area, &mut buffer);
        *cache = Some(MapCache { view, buffer });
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
