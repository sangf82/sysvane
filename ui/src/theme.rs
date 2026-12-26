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
/// Darker emerald for graphic UI elements like light-mode slider bars (>= 3:1 against track).
pub const SLIDER_LIGHT: u32 = 0x168f61;
/// Red text tuned for >= 4.5:1 contrast on light and dark backgrounds.
pub const DANGER_TEXT_LIGHT: u32 = 0xc81e06;
pub const DANGER_TEXT_DARK: u32 = 0xff6347;
/// Badge text tuned for >= 4.5:1 contrast on `muted`.
pub const BADGE_TEXT_LIGHT: u32 = 0x555555;
pub const BADGE_TEXT_DARK: u32 = 0xa8a8a8;
/// Yellow and red are for temperature and load warnings only.
pub const WARN: u32 = 0xffdb13;
pub const HOT: u32 = 0xff2201;

/// High-contrast danger text color for the current theme.
pub fn danger_text(cx: &App) -> Hsla {
    use gpui_kit::component::ActiveTheme;
    rgb(if cx.theme().mode.is_dark() {
        DANGER_TEXT_DARK
    } else {
        DANGER_TEXT_LIGHT
    })
    .into()
}

/// High-contrast badge text color for the current theme (`muted` background).
pub fn badge_text(cx: &App) -> Hsla {
    use gpui_kit::component::ActiveTheme;
    rgb(if cx.theme().mode.is_dark() {
        BADGE_TEXT_DARK
    } else {
        BADGE_TEXT_LIGHT
    })
    .into()
}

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
        t.colors.slider_bar = rgb(if dark { PRIMARY } else { SLIDER_LIGHT }).into();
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

#[cfg(test)]
mod tests {
    use super::{
        BADGE_TEXT_DARK, BADGE_TEXT_LIGHT, DANGER_TEXT_DARK, DANGER_TEXT_LIGHT, PRIMARY,
        PRIMARY_DEEP, SLIDER_LIGHT,
    };

    fn channel(c: u32, shift: u32) -> f64 {
        let s = ((c >> shift) & 0xff) as f64 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }

    fn luminance(c: u32) -> f64 {
        0.2126 * channel(c, 16) + 0.7152 * channel(c, 8) + 0.0722 * channel(c, 0)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (hi, lo) = if luminance(a) >= luminance(b) {
            (luminance(a), luminance(b))
        } else {
            (luminance(b), luminance(a))
        };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn contrast_meets_wcag_for_controls_and_text() {
        // Graphic controls >= 3:1 against both background and muted track.
        assert!(contrast(SLIDER_LIGHT, 0xffffff) >= 3.0);
        assert!(contrast(SLIDER_LIGHT, 0xededed) >= 3.0);
        assert!(contrast(PRIMARY, 0x1c1c1c) >= 3.0);
        assert!(contrast(PRIMARY, 0x2a2a2a) >= 3.0);

        // Text >= 4.5:1.
        assert!(contrast(0x171717, PRIMARY) >= 4.5);
        assert!(contrast(0x171717, PRIMARY_DEEP) >= 4.5);
        assert!(contrast(DANGER_TEXT_LIGHT, 0xffffff) >= 4.5);
        assert!(contrast(DANGER_TEXT_DARK, 0x1c1c1c) >= 4.5);
        assert!(contrast(BADGE_TEXT_LIGHT, 0xededed) >= 4.5);
        assert!(contrast(BADGE_TEXT_DARK, 0x2a2a2a) >= 4.5);
    }
}
