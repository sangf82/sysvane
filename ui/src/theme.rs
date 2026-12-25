//! Tokens from `DESIGN.md`, as adapted in `desktop/src/styles.css`, on top of the Kit theme.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Scheme {
    #[default]
    System,
    Light,
    Dark,
}

impl Scheme {
    pub fn from_args(args: &[String]) -> Self {
        match args
            .iter()
            .position(|a| a == "--theme")
            .and_then(|i| args.get(i + 1))
        {
            Some(v) if v == "light" => Self::Light,
            Some(v) if v == "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Theme: system",
            Self::Light => "Theme: light",
            Self::Dark => "Theme: dark",
        }
    }
}

/// Emerald: the primary action, the active state and graph series only.
pub const PRIMARY: u32 = 0x3ecf8e;
/// Yellow and red are for temperature and load warnings only.
pub const WARN: u32 = 0xffdb13;
pub const HOT: u32 = 0xff2201;

/// Meter colour by load, or by temperature with `warm` 75 and `hot` 90.
pub fn heat(v: f32, warm: f32, hot: f32) -> Hsla {
    rgb(if v < warm {
        PRIMARY
    } else if v < hot {
        WARN
    } else {
        HOT
    })
    .into()
}

pub fn apply(scheme: Scheme, window: &mut Window, cx: &mut App) {
    let mode = match scheme {
        Scheme::Light => ThemeMode::Light,
        Scheme::Dark => ThemeMode::Dark,
        Scheme::System => window.appearance().into(),
    };
    Theme::change(mode, Some(window), cx);
    Theme::update(cx, |t| {
        let dark = mode.is_dark();
        let c = |light: u32, night: u32| -> Hsla { rgb(if dark { night } else { light }).into() };
        t.colors.background = c(0xffffff, 0x1c1c1c);
        t.colors.sidebar = c(0xfafafa, 0x202020);
        t.colors.popover = c(0xffffff, 0x202020);
        t.colors.foreground = c(0x171717, 0xffffff);
        t.colors.muted = c(0xededed, 0x2a2a2a);
        t.colors.muted_foreground = c(0x707070, 0x9a9a9a);
        t.colors.secondary = c(0xfafafa, 0x202020);
        t.colors.border = c(0xdfdfdf, 0x333333);
        // The selected nav item: `--sel` in styles.css.
        t.colors.secondary_active = Hsla::from(rgb(PRIMARY)).opacity(0.16);
        t.colors.primary = rgb(PRIMARY).into();
        t.colors.primary_foreground = rgb(0x171717).into();
        t.colors.warning = rgb(WARN).into();
        t.colors.danger = rgb(HOT).into();
        t.radius = px(6.);
        t.radius_lg = px(12.);
        t.font_size = px(14.);
        // shortcut: the Windows UI font; bundle an Inter TTF when the design review asks for it.
    });
}
