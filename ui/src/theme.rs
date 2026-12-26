//! Tokens from `DESIGN.md`, as adapted in `desktop/src/styles.css`, on top of the Kit theme.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Scheme {
    #[default]
    System,
    Light,
    Dark,
}

impl Scheme {
    /// Anything unknown is `System`.
    pub fn parse(name: &str) -> Self {
        match name {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    /// How it is written in the preferences and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    /// The i18n key of its name.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Emerald: the primary action, the active state and graph series only.
pub const PRIMARY: u32 = 0x3ecf8e;
pub const PRIMARY_DEEP: u32 = 0x24b47e;
/// Yellow and red are for temperature and load warnings only.
pub const WARN: u32 = 0xffdb13;
pub const HOT: u32 = 0xff2201;

/// Meter colour by load, or by temperature with `warm` 75 and `hot` 90.
pub fn heat(v: f64, warm: f64, hot: f64) -> Hsla {
    rgb(if v < warm {
        PRIMARY
    } else if v < hot {
        WARN
    } else {
        HOT
    })
    .into()
}

/// `--hairline-strong`: borders that must show on both themes.
pub fn strong_border(cx: &App) -> Hsla {
    use gpui_kit::component::ActiveTheme;
    rgb(if cx.theme().mode.is_dark() {
        0x4a4a4a
    } else {
        0xc7c7c7
    })
    .into()
}

/// Digits of one width, so a changing number does not shake.
pub fn tabular_numbers() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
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
        t.colors.primary_hover = rgb(PRIMARY_DEEP).into();
        t.colors.primary_active = rgb(PRIMARY_DEEP).into();
        t.colors.primary_foreground = rgb(0x171717).into();
        // `gpui-component` reads component-specific tokens for Button::primary, Slider and TabBar.
        t.colors.button_primary = rgb(PRIMARY).into();
        t.colors.button_primary_hover = rgb(PRIMARY_DEEP).into();
        t.colors.button_primary_active = rgb(PRIMARY_DEEP).into();
        t.colors.button_primary_foreground = rgb(0x171717).into();
        t.colors.slider_bar = rgb(PRIMARY).into();
        t.colors.slider_thumb = c(0xffffff, 0xfafafa);
        t.colors.tab_active = Hsla::from(rgb(PRIMARY)).opacity(0.16);
        t.colors.tab_active_foreground = c(0x171717, 0xffffff);
        t.colors.tab_foreground = c(0x707070, 0x9a9a9a);
        t.colors.warning = rgb(WARN).into();
        t.colors.danger = rgb(HOT).into();
        t.radius = px(6.);
        t.radius_lg = px(12.);
        t.font_size = px(14.);
        // shortcut: the Windows UI font; bundle an Inter TTF when the design review asks for it.
    });
    window.refresh();
    let dark = mode.is_dark();
    // Deferred: on a system theme change GPUI sets the title bar after the observers run.
    window.defer(cx, move |window, _| title_bar(window, dark));
}

fn title_bar(window: &Window, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let value = i32::from(dark);
    // SAFETY: the handle is this live window's and the value is a BOOL of the size passed.
    unsafe {
        DwmSetWindowAttribute(
            handle.hwnd.get() as _,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        );
    }
}
