//! Official palette sources:
//! - Catppuccin: https://catppuccin.com/palette/
//! - Gruvbox: https://github.com/morhetz/gruvbox
//! - Nord: https://www.nordtheme.com/docs/colors-and-palettes
//! - Solarized: https://ethanschoonover.com/solarized/
//! - Tango: https://sobac.com/sobac/tangocolors.htm
//! - Ayu: https://github.com/ayu-theme/ayu-vim/blob/master/colors/ayu.vim
//! - Bluloco: https://github.com/uloco/bluloco
//! - Cobalt2: https://github.com/wesbos/cobalt2-vscode
//! - Kanagawa: https://github.com/rebelot/kanagawa.nvim/blob/master/lua/kanagawa/colors.lua
//! - Nightfox: https://github.com/EdenEast/nightfox.nvim/tree/main/lua/nightfox/palette
//! - Oxocarbon: https://github.com/nyoom-engineering/oxocarbon.nvim
//! - Poimandres: https://github.com/olivercederborg/poimandres.nvim
//! - Sonokai: https://github.com/sainnhe/sonokai
//! - SynthWave '84: https://github.com/robb0wen/synthwave-vscode
//! - Tokyo Night: https://github.com/folke/tokyonight.nvim/tree/main/extras/lua

use crate::cli::ThemeName;
use ratatui::style::Color;
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Theme {
    pub background_enabled: bool,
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
    pub latency: [Color; 5],
    pub chart: [Color; 8],
    pub chart_count: usize,
    pub indexed_chart: bool,
}

fn rgb(value: u32) -> Color {
    Color::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub(super) fn mix_rgb(from: Color, to: Color, amount: f64) -> Color {
    let amount = amount.clamp(0.0, 1.0);
    let (Color::Rgb(from_red, from_green, from_blue), Color::Rgb(to_red, to_green, to_blue)) =
        (from, to)
    else {
        return if amount < 0.5 { from } else { to };
    };
    let mix = |from: u8, to: u8| {
        (f64::from(from) + (f64::from(to) - f64::from(from)) * amount).round() as u8
    };
    Color::Rgb(
        mix(from_red, to_red),
        mix(from_green, to_green),
        mix(from_blue, to_blue),
    )
}

macro_rules! palette {
    ($bg:expr, $text:expr, $secondary:expr, $border:expr, $primary:expr, $red:expr, $green:expr, $yellow:expr, $blue:expr, $purple:expr, $aqua:expr, $orange:expr, [$($chart:expr),* $(,)?]) => {
        (Some(rgb($bg)), rgb($text), rgb($secondary), rgb($border), rgb($primary), rgb($red), rgb($green), rgb($yellow), rgb($blue), rgb($purple), rgb($aqua), rgb($orange), [$(rgb($chart)),*])
    };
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
            blue,
            purple,
            aqua,
            orange,
            chart,
        ) = match name {
            ThemeName::Default => (
                Some(rgb(0x111111)),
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
            ThemeName::AyuDark => palette!(
                0x0f1419,
                0xe6e1cf,
                0x5c6773,
                0x2d3640,
                0xf29718,
                0xff3333,
                0xb8cc52,
                0xe7c547,
                0x36a3d9,
                0xa37acc,
                0x95e6cb,
                0xffb454,
                [
                    0x36a3d9, 0xb8cc52, 0xe7c547, 0xff3333, 0xa37acc, 0x95e6cb, 0xffb454, 0xe6b673
                ]
            ),
            ThemeName::AyuLight => palette!(
                0xfafafa,
                0x5c6773,
                0x828c99,
                0xd9d8d7,
                0xff6a00,
                0xff3333,
                0x86b300,
                0xe7c547,
                0x36a3d9,
                0xa37acc,
                0x4cbf99,
                0xf29718,
                [
                    0x36a3d9, 0x86b300, 0xe7c547, 0xff3333, 0xa37acc, 0x4cbf99, 0xf29718, 0xabb0b6
                ]
            ),
            ThemeName::AyuMirage => palette!(
                0x212733,
                0xd9d7ce,
                0x607080,
                0x3d4751,
                0xffcc66,
                0xff3333,
                0xbbe67e,
                0xffae57,
                0x5ccfe6,
                0xd4bfff,
                0x95e6cb,
                0xffd57f,
                [
                    0xffcc66, 0xbbe67e, 0xffae57, 0xf07178, 0xd4bfff, 0x5ccfe6, 0xffd57f, 0x95e6cb
                ]
            ),
            ThemeName::BlulocoDark => palette!(
                0x282c34,
                0xabb2bf,
                0x636d83,
                0x3d434f,
                0x3691ff,
                0xff6480,
                0x3fc56b,
                0xf6be48,
                0x285bff,
                0x8c62fd,
                0x10b1fe,
                0xfd7e57,
                [
                    0x285bff, 0x3fc56b, 0xf6be48, 0xfc4a6d, 0x8c62fd, 0x10b1fe, 0xfd7e57, 0xff6480
                ]
            ),
            ThemeName::BlulocoLight => palette!(
                0xf9f9f9,
                0x383a42,
                0xa0a1a7,
                0xd5d7d8,
                0x0099e1,
                0xd52753,
                0x23974a,
                0xc5a332,
                0x275fe4,
                0x823ff1,
                0x0098dd,
                0xdf631c,
                [
                    0x275fe4, 0x23974a, 0xc5a332, 0xd52753, 0x823ff1, 0x0098dd, 0xdf631c, 0xe45649
                ]
            ),
            ThemeName::Cobalt2 => palette!(
                0x193549,
                0xffffff,
                0x9effff,
                0x234e6d,
                0x0088ff,
                0xff628c,
                0x3ad900,
                0xffc600,
                0x0088ff,
                0xfb94ff,
                0x80fcff,
                0xff9d00,
                [
                    0x0088ff, 0x3ad900, 0xffc600, 0xff628c, 0xfb94ff, 0x80fcff, 0xff9d00, 0x9effff
                ]
            ),
            ThemeName::KanagawaWave => palette!(
                0x1f1f28,
                0xdcd7ba,
                0x727169,
                0x54546d,
                0x7e9cd8,
                0xe46876,
                0x98bb6c,
                0xe6c384,
                0x7fb4ca,
                0x957fb8,
                0x7aa89f,
                0xffa066,
                [
                    0x7e9cd8, 0x98bb6c, 0xe6c384, 0xe46876, 0x957fb8, 0x7aa89f, 0xffa066, 0xd27e99
                ]
            ),
            ThemeName::KanagawaLotus => palette!(
                0xf2ecbc,
                0x545464,
                0x716e61,
                0xa09cac,
                0x4d699b,
                0xc84053,
                0x6f894e,
                0xde9800,
                0x4e8ca2,
                0x766b90,
                0x597b75,
                0xcc6d00,
                [
                    0x4d699b, 0x6f894e, 0xde9800, 0xc84053, 0x766b90, 0x597b75, 0xcc6d00, 0xb35b79
                ]
            ),
            ThemeName::Nightfox => palette!(
                0x192330,
                0xcdcecf,
                0x71839b,
                0x39506d,
                0x719cd6,
                0xc94f6d,
                0x81b29a,
                0xdbc074,
                0x63cdcf,
                0x9d79d6,
                0x63cdcf,
                0xf4a261,
                [
                    0x719cd6, 0x81b29a, 0xdbc074, 0xc94f6d, 0x9d79d6, 0x63cdcf, 0xf4a261, 0xd67ad2
                ]
            ),
            ThemeName::Dayfox => palette!(
                0xf6f2ee,
                0x3d2b5a,
                0x766b81,
                0xc8b8d0,
                0x2848a9,
                0xb4637a,
                0x396847,
                0x8f6b2e,
                0x287980,
                0x6e33ce,
                0x287980,
                0xac5402,
                [
                    0x2848a9, 0x396847, 0x8f6b2e, 0xb4637a, 0x6e33ce, 0x287980, 0xac5402, 0xd82b66
                ]
            ),
            ThemeName::OxocarbonDark => palette!(
                0x161616,
                0xf2f4f8,
                0xadaeb1,
                0x393939,
                0x78a9ff,
                0xee5396,
                0x42be65,
                0x08bdba,
                0x78a9ff,
                0xbe95ff,
                0x33b1ff,
                0x3ddbd9,
                [
                    0x78a9ff, 0x42be65, 0x08bdba, 0xee5396, 0xbe95ff, 0x33b1ff, 0x3ddbd9, 0x82cfff
                ]
            ),
            ThemeName::OxocarbonLight => palette!(
                0xf2f4f8,
                0x161616,
                0x525252,
                0xc6c6c6,
                0x0f62fe,
                0xa2191f,
                0x198038,
                0x08bdba,
                0x0f62fe,
                0x8a3ffc,
                0x1192e8,
                0x009d9a,
                [
                    0x0f62fe, 0x198038, 0x08bdba, 0xa2191f, 0x8a3ffc, 0x1192e8, 0x009d9a, 0x570408
                ]
            ),
            ThemeName::Poimandres => palette!(
                0x1b1e28,
                0xe4f0fb,
                0x767c9d,
                0x303340,
                0x5de4c7,
                0xd0679d,
                0x5de4c7,
                0xfffac2,
                0x89ddff,
                0xadd7ff,
                0x5de4c7,
                0xfffac2,
                [
                    0xadd7ff, 0x5de4c7, 0xfffac2, 0xd0679d, 0xa6accd, 0x89ddff, 0xfffac2, 0xe4f0fb
                ]
            ),
            ThemeName::Sonokai => palette!(
                0x2c2e34,
                0xe2e2e3,
                0x7f8490,
                0x4b4f59,
                0x76cce0,
                0xfc5d7c,
                0x9ed072,
                0xe7c664,
                0x76cce0,
                0xb39df3,
                0x9ed072,
                0xf39660,
                [
                    0x76cce0, 0x9ed072, 0xe7c664, 0xfc5d7c, 0xb39df3, 0x76cce0, 0xf39660, 0xe2e2e3
                ]
            ),
            ThemeName::Synthwave84 => palette!(
                0x262335,
                0xffffff,
                0x848bbd,
                0x495495,
                0xff7edb,
                0xfe4450,
                0x72f1b8,
                0xfede5d,
                0x36f9f6,
                0xff7edb,
                0x36f9f6,
                0xf97e72,
                [
                    0xff7edb, 0x72f1b8, 0xfede5d, 0xfe4450, 0x36f9f6, 0x36f9f6, 0xf97e72, 0xffffff
                ]
            ),
            ThemeName::TokyoNightLight => palette!(
                0xe1e2e7,
                0x3760bf,
                0x6172b0,
                0xa8aecb,
                0x2e7de9,
                0xf52a65,
                0x587539,
                0x8c6c3e,
                0x007197,
                0x9854f1,
                0x007197,
                0xb15c00,
                [
                    0x2e7de9, 0x587539, 0x8c6c3e, 0xf52a65, 0x9854f1, 0x007197, 0xb15c00, 0x188092
                ]
            ),
            ThemeName::TokyoNightDark => palette!(
                0x1a1b26,
                0xc0caf5,
                0xa9b1d6,
                0x414868,
                0x7aa2f7,
                0xf7768e,
                0x9ece6a,
                0xe0af68,
                0x7dcfff,
                0xbb9af7,
                0x7dcfff,
                0xff9e64,
                [
                    0x7aa2f7, 0x9ece6a, 0xe0af68, 0xf7768e, 0xbb9af7, 0x7dcfff, 0xff9e64, 0x73daca
                ]
            ),
        };
        let (panel_title, success, warning) = if name == ThemeName::Default {
            (rgb(0xb9d7ee), rgb(0x69c6a0), rgb(0xe5bc70))
        } else {
            (text, green, yellow)
        };
        let flow = match name {
            ThemeName::Default => rgb(0xffd666),
            ThemeName::AyuLight => text,
            ThemeName::CatppuccinLatte
            | ThemeName::GruvboxLight
            | ThemeName::SolarizedLight
            | ThemeName::BlulocoLight
            | ThemeName::KanagawaLotus
            | ThemeName::Dayfox
            | ThemeName::OxocarbonLight
            | ThemeName::TokyoNightLight => primary,
            _ => yellow,
        };
        let chart_count = match name {
            ThemeName::GruvboxLight => 7,
            _ => 8,
        };
        Self {
            background_enabled: true,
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
            latency: [blue, aqua, green, yellow, red],
            chart,
            chart_count,
            indexed_chart: name == ThemeName::Default,
        }
    }

    fn with_background(mut self, enabled: bool) -> Self {
        if !enabled {
            self.background_enabled = false;
            self.background = None;
            self.error_background = Color::Reset;
        }
        self
    }
}

thread_local! {
    static ACTIVE: Cell<(ThemeName, bool)> = const { Cell::new((ThemeName::Default, true)) };
}

pub(super) fn set_active(name: ThemeName, background: bool) {
    ACTIVE.set((name, background));
}

pub(super) fn active() -> Theme {
    let (name, background) = ACTIVE.get();
    Theme::from_name(name).with_background(background)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;
    #[test]
    fn all_themes_have_background() {
        for &name in ThemeName::value_variants() {
            assert!(Theme::from_name(name).background.is_some());
        }
    }

    #[test]
    fn latency_palette_uses_semantic_colors_and_ignores_background_state() {
        let expected = [
            rgb(0x7fa6c9),
            rgb(0x8ec07c),
            rgb(0x34d399),
            rgb(0xfacc15),
            rgb(0xf87171),
        ];
        assert_eq!(Theme::from_name(ThemeName::Default).latency, expected);
        for &name in ThemeName::value_variants() {
            let theme = Theme::from_name(name);
            assert!(
                theme
                    .latency
                    .iter()
                    .all(|color| matches!(color, Color::Rgb(..))),
                "{name:?} latency palette contains a non-RGB color"
            );
            assert_eq!(theme.with_background(false).latency, theme.latency);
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
        assert_eq!(Theme::from_name(ThemeName::Cobalt2).border, rgb(0x234e6d));
    }

    #[test]
    fn default_theme_preserves_its_colors_and_uses_its_background() {
        let theme = Theme::from_name(ThemeName::Default);
        assert_eq!(theme.background, Some(rgb(0x111111)));
        assert_eq!(theme.primary, rgb(0x7fa6c9));
        assert_eq!(theme.panel_title, rgb(0xb9d7ee));
        assert_eq!(theme.border, rgb(0x526d88));
        assert_eq!(theme.text, rgb(0xcbd5e1));
        assert_eq!(theme.secondary, rgb(0x8997a8));
        assert_eq!(theme.chart, DEFAULT_CHART);
    }

    #[test]
    fn disabling_background_uses_the_terminal_background() {
        let theme = Theme::from_name(ThemeName::Cobalt2).with_background(false);
        assert!(!theme.background_enabled);
        assert_eq!(theme.background, None);
        assert_eq!(theme.error_background, Color::Reset);

        let default = Theme::from_name(ThemeName::Default).with_background(false);
        assert!(!default.background_enabled);
        assert_eq!(default.background, None);
        assert_eq!(default.error_background, Color::Reset);
    }

    #[test]
    fn light_theme_flow_has_contrast_against_its_background() {
        fn luminance(color: Color) -> f64 {
            let Color::Rgb(red, green, blue) = color else {
                panic!("expected an RGB theme color");
            };
            let linear = |channel: u8| {
                let channel = f64::from(channel) / 255.0;
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
        }

        for name in [
            ThemeName::CatppuccinLatte,
            ThemeName::GruvboxLight,
            ThemeName::SolarizedLight,
            ThemeName::AyuLight,
            ThemeName::BlulocoLight,
            ThemeName::KanagawaLotus,
            ThemeName::Dayfox,
            ThemeName::OxocarbonLight,
            ThemeName::TokyoNightLight,
        ] {
            let theme = Theme::from_name(name);
            let contrast =
                (luminance(theme.background.unwrap()) + 0.05) / (luminance(theme.flow) + 0.05);
            assert!(contrast >= 3.0, "{name:?} flow contrast was {contrast}");
            assert_ne!(theme.flow, theme.route);
        }
        assert_eq!(Theme::from_name(ThemeName::Default).flow, rgb(0xffd666));
        assert_eq!(Theme::from_name(ThemeName::Cobalt2).flow, rgb(0xffc600));
    }
}
