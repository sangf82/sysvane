//! One module per page. To build a page, edit only its module; this list already holds it.

mod devices;
mod fan;
mod lcd;
mod monitor;
mod overview;
mod performance;
mod processes;
mod rgb;
mod settings;

use crate::store::Store;
use gpui_kit::component::{ActiveTheme, IconName};
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub enum PageId {
    #[default]
    Overview,
    Performance,
    Processes,
    Devices,
    Rgb,
    Fan,
    Monitor,
    Lcd,
    Settings,
}

pub type Build = fn(Entity<Store>, &mut Window, &mut App) -> AnyView;

pub struct Page {
    pub id: PageId,
    pub label: &'static str,
    pub icon: IconName,
    pub build: Build,
}

macro_rules! page {
    ($id:ident, $label:literal, $icon:ident, $module:ident) => {
        Page {
            id: PageId::$id,
            label: $label,
            icon: IconName::$icon,
            build: $module::build,
        }
    };
}

/// Same order as `PageId`.
pub static PAGES: [Page; 9] = [
    page!(Overview, "Overview", LayoutDashboard, overview),
    page!(Performance, "Performance", ChartPie, performance),
    page!(Processes, "Processes", SquareTerminal, processes),
    page!(Devices, "Devices", Cpu, devices),
    page!(Rgb, "RGB", Palette, rgb),
    page!(Fan, "Fans", Asterisk, fan),
    page!(Monitor, "Monitor", Frame, monitor),
    page!(Lcd, "LCD", Inbox, lcd),
    page!(Settings, "Settings", Settings, settings),
];

impl PageId {
    pub fn page(self) -> &'static Page {
        &PAGES[self as usize]
    }
}

struct Placeholder(&'static str);

impl Render for Placeholder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_6()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.0),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("Not built yet. Use the SysVane app for this page."),
            )
    }
}

fn placeholder(title: &'static str, cx: &mut App) -> AnyView {
    cx.new(|_| Placeholder(title)).into()
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::PAGES;

    #[test]
    fn list_order_matches_the_ids() {
        for (i, p) in PAGES.iter().enumerate() {
            assert_eq!(p.id as usize, i);
        }
    }
}
