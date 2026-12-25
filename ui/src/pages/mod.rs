//! One module per page. To build a page, edit only its module; this list already holds it.
//! `build` gets the shared `Store`: observe it, read `snap`/`history`, call `send` to change things.
//! The page fills its area and scrolls itself: wrap a long page in `widgets::Scroll`; give a long
//! list its own fixed-height `uniform_list` (see `bench.rs`), which draws visible rows only.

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
    /// Heading in the navigation; empty for none. Neighbours with one name form a group.
    pub group: &'static str,
    pub label: &'static str,
    pub icon: IconName,
    pub build: Build,
}

macro_rules! page {
    ($group:literal, $id:ident, $label:literal, $icon:ident, $module:ident) => {
        Page {
            group: $group,
            id: PageId::$id,
            label: $label,
            icon: IconName::$icon,
            build: $module::build,
        }
    };
}

/// The navigation, in the order shown.
pub static PAGES: &[Page] = &[
    page!("", Overview, "Overview", LayoutDashboard, overview),
    page!(
        "Activity",
        Performance,
        "Performance",
        ChartPie,
        performance
    ),
    page!(
        "Activity",
        Processes,
        "Processes",
        SquareTerminal,
        processes
    ),
    page!("Control", Rgb, "RGB lighting", Palette, rgb),
    page!("Control", Fan, "Fans", Asterisk, fan),
    page!("Control", Monitor, "Monitor", Frame, monitor),
    page!("Control", Lcd, "Cooler LCD", Inbox, lcd),
    page!("Devices", Devices, "All and battery", Cpu, devices),
    page!("", Settings, "Settings", Settings, settings),
];

impl PageId {
    pub fn page(self) -> &'static Page {
        // `every_page_is_listed_once` keeps the lookup total.
        PAGES.iter().find(|p| p.id == self).unwrap_or(&PAGES[0])
    }
}

struct Placeholder(&'static str);

impl Render for Placeholder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const TEXT: &str = "Not built yet. Use the SysVane app for this page.";
        div()
            .id("placeholder")
            .role(Role::Group)
            .aria_label(format!("{}. {TEXT}", self.0))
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
            .child(div().text_color(cx.theme().muted_foreground).child(TEXT))
    }
}

fn placeholder(title: &'static str, cx: &mut App) -> AnyView {
    cx.new(|_| Placeholder(title)).into()
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{PAGES, PageId};

    #[test]
    fn every_page_is_listed_once() {
        use PageId::*;
        let all = [
            Overview,
            Performance,
            Processes,
            Devices,
            Rgb,
            Fan,
            Monitor,
            Lcd,
            Settings,
        ];
        assert_eq!(PAGES.len(), all.len());
        for id in all {
            assert_eq!(id.page().id, id);
        }
    }
}
