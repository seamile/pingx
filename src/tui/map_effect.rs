use super::*;

pub(super) const FRAME_INTERVAL: Duration = Duration::from_millis(33);
pub(super) const BLINK_INTERVAL: Duration = Duration::from_millis(250);

const RIPPLE_PERIOD_SECS: f64 = 1.8;
const RIPPLE_SAMPLE_COUNT: usize = 96;
const RIPPLE_MAX_ROWS: f64 = 3.0;
const RIPPLE_MAX_AREA_FRACTION: f64 = 0.2;
const RIPPLE_MIN_PROGRESS: f64 = 0.02;
const RIPPLE_MAX_PROGRESS: f64 = 0.98;

#[derive(Clone, Copy)]
pub(super) struct Marker {
    pub longitude: f64,
    pub latitude: f64,
    pub color: Color,
}

pub(super) fn selected_marker_visible(pulse: bool) -> bool {
    !pulse
}

pub(super) fn marker_cell(
    longitude: f64,
    latitude: f64,
    view: map::View,
    area: Rect,
) -> (u16, u16) {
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

pub(super) fn marker_label_position(
    column: u16,
    row: u16,
    view: map::View,
    area: Rect,
) -> (f64, f64) {
    let columns = f64::from(area.width.max(1).saturating_sub(1).max(1));
    let rows = f64::from(area.height.max(1).saturating_sub(1).max(1));
    let x = ((f64::from(column) + 0.5) / columns).clamp(0.0, 1.0);
    let y = ((f64::from(row) + 0.5) / rows).clamp(0.0, 1.0);
    (
        view.x[0] + x * (view.x[1] - view.x[0]),
        view.y[1] - y * (view.y[1] - view.y[0]),
    )
}

// Canvas labels use character cells, while shapes use a 2×4 Braille grid.
// Invert the Braille projection at the center of the label's cell.
pub(super) fn marker_display_position(
    longitude: f64,
    latitude: f64,
    view: map::View,
    area: Rect,
) -> (f64, f64) {
    let (column, row) = marker_cell(longitude, latitude, view, area);
    let x = (f64::from(column) * 2.0 + 0.5) / (f64::from(area.width.max(1)) * 2.0 - 1.0);
    let y = (f64::from(row) * 4.0 + 1.5) / (f64::from(area.height.max(1)) * 4.0 - 1.0);
    (
        view.x[0] + x * (view.x[1] - view.x[0]),
        view.y[1] - y * (view.y[1] - view.y[0]),
    )
}

pub(super) fn screen_units_per_pixel(view: map::View, area: Rect, cell: (f64, f64)) -> (f64, f64) {
    let columns = f64::from(area.width.max(1).saturating_sub(1).max(1));
    let rows = f64::from(area.height.max(1).saturating_sub(1).max(1));
    (
        (view.x[1] - view.x[0]) / (columns * cell.0),
        (view.y[1] - view.y[0]) / (rows * cell.1),
    )
}

pub(super) fn ripple_rings(
    marker: Marker,
    started_at: Instant,
    now: Instant,
    view: map::View,
    area: Rect,
    cell: (f64, f64),
) -> Vec<(Vec<(f64, f64)>, Color)> {
    let (longitude, latitude) =
        marker_display_position(marker.longitude, marker.latitude, view, area);
    let elapsed = now.saturating_duration_since(started_at).as_secs_f64();
    let mut ripples = Vec::new();
    for phase in [0.0, 0.5] {
        let progress = (elapsed / RIPPLE_PERIOD_SECS + phase).rem_euclid(1.0);
        if !(RIPPLE_MIN_PROGRESS..=RIPPLE_MAX_PROGRESS).contains(&progress) {
            continue;
        }
        let (radius_x, radius_y) = ripple_radius(view, area, cell, progress);
        let color = fade_color(marker.color, 1.0 - progress);
        ripples.push((
            ripple_points(longitude, latitude, radius_x, radius_y),
            color,
        ));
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
        Color::Rgb(red, green, blue) => {
            let theme = super::theme();
            if !theme.background_enabled {
                return color;
            }
            let background = match theme.background.unwrap_or(Color::Rgb(0, 0, 0)) {
                Color::Rgb(red, green, blue) => [red, green, blue],
                _ => [0, 0, 0],
            };
            let foreground = [red, green, blue];
            Color::Rgb(
                (f64::from(background[0])
                    + (f64::from(foreground[0]) - f64::from(background[0])) * opacity)
                    .round() as u8,
                (f64::from(background[1])
                    + (f64::from(foreground[1]) - f64::from(background[1])) * opacity)
                    .round() as u8,
                (f64::from(background[2])
                    + (f64::from(foreground[2]) - f64::from(background[2])) * opacity)
                    .round() as u8,
            )
        }
        color => color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ripple_fade_uses_the_theme_background_and_keeps_official_endpoints() {
        let source = Color::Rgb(200, 100, 50);
        super::super::theme::set_active(crate::cli::ThemeName::SolarizedLight, true);
        assert_eq!(fade_color(source, 0.0), Color::Rgb(253, 246, 227));
        assert_eq!(fade_color(source, 1.0), source);
        assert_eq!(fade_color(source, 0.5), Color::Rgb(227, 173, 139));

        super::super::theme::set_active(crate::cli::ThemeName::Default, true);
        assert_eq!(fade_color(source, 0.0), Color::Rgb(17, 17, 17));
        assert_eq!(fade_color(source, 1.0), source);
    }

    #[test]
    fn ripple_fade_keeps_its_color_when_background_is_disabled() {
        let source = Color::Rgb(200, 100, 50);
        super::super::theme::set_active(crate::cli::ThemeName::SolarizedLight, false);
        assert_eq!(fade_color(source, 0.0), source);
        assert_eq!(fade_color(source, 1.0), source);
        super::super::theme::set_active(crate::cli::ThemeName::Default, true);
    }

    #[test]
    fn selected_marker_blinks_twice_per_second() {
        assert_eq!(BLINK_INTERVAL, Duration::from_millis(250));
        let mut pulse = false;
        let mut visible = Vec::new();
        for _ in 0..4 {
            visible.push(selected_marker_visible(pulse));
            pulse = !pulse;
        }
        assert_eq!(visible, [true, false, true, false]);
    }

    #[test]
    fn display_position_centers_ripples_in_the_marker_cell() {
        let view = map::View {
            x: [-180.0, 180.0],
            y: [-90.0, 90.0],
        };
        for (width, height) in [(120, 30), (41, 17), (1, 1)] {
            let area = Rect::new(0, 0, width, height);
            for (longitude, latitude) in [(121.468948, 31.224333), (-180.0, 90.0), (180.0, -90.0)] {
                let (column, row) = marker_cell(longitude, latitude, view, area);
                let (x, y) = marker_display_position(longitude, latitude, view, area);
                let dot_x =
                    (x - view.x[0]) / (view.x[1] - view.x[0]) * (f64::from(width) * 2.0 - 1.0);
                let dot_y =
                    (view.y[1] - y) / (view.y[1] - view.y[0]) * (f64::from(height) * 4.0 - 1.0);
                assert!((dot_x - (f64::from(column) * 2.0 + 0.5)).abs() < 1e-10);
                assert!((dot_y - (f64::from(row) * 4.0 + 1.5)).abs() < 1e-10);
                let start = Instant::now();
                let rings = ripple_rings(
                    Marker {
                        longitude,
                        latitude,
                        color: theme().start,
                    },
                    start,
                    start + Duration::from_millis(450),
                    view,
                    area,
                    (1.0, 2.0),
                );
                let points = &rings[0].0;
                let center_x =
                    points.iter().map(|point| point.0).sum::<f64>() / points.len() as f64;
                let center_y =
                    points.iter().map(|point| point.1).sum::<f64>() / points.len() as f64;
                assert!((center_x - x).abs() < 1e-10);
                assert!((center_y - y).abs() < 1e-10);
            }
        }
    }

    #[test]
    fn ripple_rings_use_two_phases_and_screen_radius() {
        let marker = Marker {
            longitude: 110.0,
            latitude: 30.0,
            color: theme().start,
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
        assert_eq!(rings.len(), 1);
        assert!(
            rings
                .iter()
                .all(|(_, color)| *color == fade_color(theme().start, 0.5))
        );
        let (radius_x, radius_y) = ripple_radius(view, area, (1.0, 2.0), 0.5);
        assert!(radius_x > 0.0);
        assert!(radius_y > radius_x);
    }
}
