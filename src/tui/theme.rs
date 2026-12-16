//! Official palette sources:
//! - Catppuccin: https://catppuccin.com/palette/
//! - Gruvbox: https://github.com/morhetz/gruvbox
//! - Nord: https://www.nordtheme.com/docs/colors-and-palettes
//! - Solarized: https://ethanschoonover.com/solarized/
//! - Tango: https://sobac.com/sobac/tangocolors.htm

use crate::cli::ThemeName;
use ratatui::style::Color;
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Theme {
    pub background: Option<Color>,
    pub primary: Color,
    pub panel_title: Color,
    pub border: Color,
    pub text: Color,
    pub secondary: Color,
    pub success: Color,
    pub warning: Color,
    pub wave: Color,
    pub start: Color,
    pub destination: Color,
    pub intermediate: Color,
    pub route: Color,
    pub flow: Color,
    pub error_background: Color,
    pub chart: [Color; 8],
    pub chart_count: usize,
}

fn rgb(value: u32) -> Color {
    Color::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

const DEFAULT_CHART: [Color; 8] = [
    Color::Rgb(68, 136, 255),
    Color::Rgb(136, 238, 51),
    Color::Rgb(255, 238, 68),
    Color::Rgb(255, 60, 60),
    Color::Rgb(255, 68, 238),
    Color::Rgb(68, 230, 255),
    Color::Rgb(255, 153, 0),
    Color::Rgb(255, 182, 193),
];

impl Theme {
    pub(super) fn from_name(name: ThemeName) -> Self {
        let (
            background,
            text,
            secondary,
            border,
            primary,
            red,
            green,
            yellow,
            _blue,
            purple,
            _aqua,
            orange,
            chart,
        ) = match name {
            ThemeName::Default => (
                None,
                rgb(0xcbd5e1),
                rgb(0x8997a8),
                rgb(0x526d88),
                rgb(0x7fa6c9),
                rgb(0xf87171),
                rgb(0x34d399),
                rgb(0xfacc15),
                rgb(0x7fa6c9),
                rgb(0xad97c4),
                rgb(0x8ec07c),
                rgb(0xfb923c),
                DEFAULT_CHART,
            ),
            ThemeName::CatppuccinLatte => (
                Some(rgb(0xeff1f5)),
                rgb(0x4c4f69),
                rgb(0x6c6f85),
                rgb(0x9ca0b0),
                rgb(0x1e66f5),
                rgb(0xd20f39),
                rgb(0x40a02b),
                rgb(0xdf8e1d),
                rgb(0x1e66f5),
                rgb(0x8839ef),
                rgb(0x179299),
                rgb(0xfe640b),
                [
                    rgb(0x1e66f5),
                    rgb(0x40a02b),
                    rgb(0xdf8e1d),
                    rgb(0xd20f39),
                    rgb(0x8839ef),
                    rgb(0x179299),
                    rgb(0xfe640b),
                    rgb(0xdd7878),
                ],
            ),
            ThemeName::CatppuccinFrappe => (
                Some(rgb(0x303446)),
                rgb(0xc6d0f5),
                rgb(0xa5adce),
                rgb(0x626880),
                rgb(0x8caaee),
                rgb(0xe78284),
                rgb(0xa6d189),
                rgb(0xe5c890),
                rgb(0x8caaee),
                rgb(0xca9ee6),
                rgb(0x81c8be),
                rgb(0xef9f76),
                [
                    rgb(0x8caaee),
                    rgb(0xa6d189),
                    rgb(0xe5c890),
                    rgb(0xe78284),
                    rgb(0xca9ee6),
                    rgb(0x81c8be),
                    rgb(0xef9f76),
                    rgb(0xeebebe),
                ],
            ),
            ThemeName::CatppuccinMacchiato => (
                Some(rgb(0x24273a)),
                rgb(0xcad3f5),
                rgb(0xa5adcb),
                rgb(0x5b6078),
                rgb(0x8aadf4),
                rgb(0xed8796),
                rgb(0xa6da95),
                rgb(0xeed49f),
                rgb(0x8aadf4),
                rgb(0xc6a0f6),
                rgb(0x8bd5ca),
                rgb(0xf5a97f),
                [
                    rgb(0x8aadf4),
                    rgb(0xa6da95),
                    rgb(0xeed49f),
                    rgb(0xed8796),
                    rgb(0xc6a0f6),
                    rgb(0x8bd5ca),
                    rgb(0xf5a97f),
                    rgb(0xf0c6c6),
                ],
            ),
            ThemeName::CatppuccinMocha => (
                Some(rgb(0x1e1e2e)),
                rgb(0xcdd6f4),
                rgb(0xa6adc8),
                rgb(0x585b70),
                rgb(0x89b4fa),
                rgb(0xf38ba8),
                rgb(0xa6e3a1),
                rgb(0xf9e2af),
                rgb(0x89b4fa),
                rgb(0xcba6f7),
                rgb(0x94e2d5),
                rgb(0xfab387),
                [
                    rgb(0x89b4fa),
                    rgb(0xa6e3a1),
                    rgb(0xf9e2af),
                    rgb(0xf38ba8),
                    rgb(0xcba6f7),
                    rgb(0x94e2d5),
                    rgb(0xfab387),
                    rgb(0xf2cdcd),
                ],
            ),
            ThemeName::GruvboxDark => (
                Some(rgb(0x282828)),
                rgb(0xebdbb2),
                rgb(0xa89984),
                rgb(0x665c54),
                rgb(0x83a598),
                rgb(0xfb4934),
                rgb(0xb8bb26),
                rgb(0xfabd2f),
                rgb(0x83a598),
                rgb(0xd3869b),
                rgb(0x8ec07c),
                rgb(0xfe8019),
                [
                    rgb(0x83a598),
                    rgb(0xb8bb26),
                    rgb(0xfabd2f),
                    rgb(0xfb4934),
                    rgb(0xd3869b),
                    rgb(0x8ec07c),
                    rgb(0xfe8019),
                    rgb(0xf2e5bc),
                ],
            ),
            // Gruvbox Light uses the official faded hues from the Medium palette.
            ThemeName::GruvboxLight => (
                Some(rgb(0xfbf1c7)),
                rgb(0x3c3836),
                rgb(0x7c6f64),
                rgb(0xbdae93),
                rgb(0x076678),
                rgb(0x9d0006),
                rgb(0x79740e),
                rgb(0xb57614),
                rgb(0x076678),
                rgb(0x8f3f71),
                rgb(0x427b58),
                rgb(0xaf3a03),
                [
                    rgb(0x076678),
                    rgb(0x79740e),
                    rgb(0xb57614),
                    rgb(0x9d0006),
                    rgb(0x8f3f71),
                    rgb(0x427b58),
                    rgb(0xaf3a03),
                    rgb(0x8f3f71),
                ],
            ),
            ThemeName::Nord => (
                Some(rgb(0x2e3440)),
                rgb(0xd8dee9),
                rgb(0x81a1c1),
                rgb(0x4c566a),
                rgb(0x88c0d0),
                rgb(0xbf616a),
                rgb(0xa3be8c),
                rgb(0xebcb8b),
                rgb(0x81a1c1),
                rgb(0xb48ead),
                rgb(0x8fbcbb),
                rgb(0xd08770),
                [
                    rgb(0x88c0d0),
                    rgb(0xa3be8c),
                    rgb(0xebcb8b),
                    rgb(0xbf616a),
                    rgb(0xb48ead),
                    rgb(0x8fbcbb),
                    rgb(0xd08770),
                    rgb(0x81a1c1),
                ],
            ),
            ThemeName::SolarizedDark => (
                Some(rgb(0x002b36)),
                rgb(0x839496),
                rgb(0x657b83),
                rgb(0x586e75),
                rgb(0x268bd2),
                rgb(0xdc322f),
                rgb(0x859900),
                rgb(0xb58900),
                rgb(0x268bd2),
                rgb(0xd33682),
                rgb(0x2aa198),
                rgb(0xcb4b16),
                [
                    rgb(0x268bd2),
                    rgb(0x859900),
                    rgb(0xb58900),
                    rgb(0xdc322f),
                    rgb(0xd33682),
                    rgb(0x2aa198),
                    rgb(0xcb4b16),
                    rgb(0x6c71c4),
                ],
            ),
            ThemeName::SolarizedLight => (
                Some(rgb(0xfdf6e3)),
                rgb(0x586e75),
                rgb(0x657b83),
                rgb(0x93a1a1),
                rgb(0x268bd2),
                rgb(0xdc322f),
                rgb(0x859900),
                rgb(0xb58900),
                rgb(0x268bd2),
                rgb(0xd33682),
                rgb(0x2aa198),
                rgb(0xcb4b16),
                [
                    rgb(0x268bd2),
                    rgb(0x859900),
                    rgb(0xb58900),
                    rgb(0xdc322f),
                    rgb(0xd33682),
                    rgb(0x2aa198),
                    rgb(0xcb4b16),
                    rgb(0x6c71c4),
                ],
            ),
            // Tango colors follow the official dark Aluminum background and named hues.
            ThemeName::Tango => (
                Some(rgb(0x2e3436)),
                rgb(0xeeeeec),
                rgb(0xbabdb6),
                rgb(0x555753),
                rgb(0x729fcf),
                rgb(0xef2929),
                rgb(0x8ae234),
                rgb(0xfce94f),
                rgb(0x729fcf),
                rgb(0xad7fa8),
                rgb(0x729fcf),
                rgb(0xfcaf3e),
                [
                    rgb(0x729fcf),
                    rgb(0x8ae234),
                    rgb(0xfce94f),
                    rgb(0xef2929),
                    rgb(0xad7fa8),
                    rgb(0x729fcf),
                    rgb(0xfcaf3e),
                    rgb(0xe9b96e),
                ],
            ),
        };
        let (panel_title, success, warning) = if name == ThemeName::Default {
            (rgb(0xb9d7ee), rgb(0x69c6a0), rgb(0xe5bc70))
        } else {
            (text, green, yellow)
        };
        let flow = if name == ThemeName::Default {
            rgb(0xffd666)
        } else {
            yellow
        };
        let chart_count = match name {
            ThemeName::GruvboxLight => 7,
            _ => 8,
        };
        Self {
            background,
            primary,
            panel_title,
            border,
            text,
            secondary,
            success,
            warning,
            wave: purple,
            start: green,
            destination: red,
            intermediate: yellow,
            route: orange,
            flow,
            error_background: background.unwrap_or(rgb(0x401818)),
            chart,
            chart_count,
        }
    }
}

thread_local! {
    static ACTIVE: Cell<ThemeName> = const { Cell::new(ThemeName::Default) };
}

pub(super) fn set_active(name: ThemeName) {
    ACTIVE.set(name);
}

pub(super) fn active() -> Theme {
    let name = ACTIVE.get();
    Theme::from_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;
    #[test]
    fn all_themes_have_background_except_default() {
        assert!(Theme::from_name(ThemeName::Default).background.is_none());
        for &name in ThemeName::value_variants().iter().skip(1) {
            assert!(Theme::from_name(name).background.is_some());
        }
    }

    #[test]
    fn palettes_use_their_official_background_and_accent_colors() {
        assert_eq!(
            Theme::from_name(ThemeName::CatppuccinLatte).background,
            Some(rgb(0xeff1f5))
        );
        assert_eq!(
            Theme::from_name(ThemeName::CatppuccinMocha).background,
            Some(rgb(0x1e1e2e))
        );
        assert_eq!(
            Theme::from_name(ThemeName::GruvboxDark).background,
            Some(rgb(0x282828))
        );
        assert_eq!(
            Theme::from_name(ThemeName::GruvboxLight).background,
            Some(rgb(0xfbf1c7))
        );
        assert_eq!(
            Theme::from_name(ThemeName::Nord).background,
            Some(rgb(0x2e3440))
        );
        assert_eq!(
            Theme::from_name(ThemeName::SolarizedDark).background,
            Some(rgb(0x002b36))
        );
        assert_eq!(
            Theme::from_name(ThemeName::SolarizedLight).background,
            Some(rgb(0xfdf6e3))
        );
        assert_eq!(
            Theme::from_name(ThemeName::Tango).background,
            Some(rgb(0x2e3436))
        );
        assert_eq!(
            Theme::from_name(ThemeName::CatppuccinMocha).primary,
            rgb(0x89b4fa)
        );
    }

    #[test]
    fn default_theme_preserves_the_existing_terminal_palette() {
        let theme = Theme::from_name(ThemeName::Default);
        assert_eq!(theme.background, None);
        assert_eq!(theme.primary, rgb(0x7fa6c9));
        assert_eq!(theme.panel_title, rgb(0xb9d7ee));
        assert_eq!(theme.border, rgb(0x526d88));
        assert_eq!(theme.text, rgb(0xcbd5e1));
        assert_eq!(theme.secondary, rgb(0x8997a8));
        assert_eq!(theme.chart, DEFAULT_CHART);
    }
}
