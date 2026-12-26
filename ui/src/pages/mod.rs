//! One module per page. To build a page, edit only its module; this list already holds it.
//! `build` gets the shared `Store`: `follow` it (not `cx.observe`), read `snap`/`history`, call `send`
//! or use `widgets::HeldSlider` / `HeldToggle` to change things (`widgets::control` reads a value),
//! and disable controls unless `store.online()`. Show a file with `cx.reveal_path`; see `host.rs`.
//! The shell draws the waiting and version screens; a page is only built once there is a snapshot.
//! Every visible string is `i18n::t("English")` with its translation in `locales/vi.json`.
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

use crate::i18n::t;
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

/// Whether a page is the open one.
struct Visibility {
    page: PageId,
    visible: bool,
}

impl Visibility {
    /// `Some(visible)` when that changed. Without data the shell covers every page.
    fn update(&mut self, open: PageId, has_data: bool) -> Option<bool> {
        let visible = open == self.page && has_data;
        (visible != std::mem::replace(&mut self.visible, visible)).then_some(visible)
    }
}

/// Whether `page` is on screen.
pub fn shown(store: &Store, page: PageId) -> bool {
    store.page == page && store.snap.is_some()
}

/// Redraws the page's view on store changes only while the page is on screen. `changed` hears when
/// it leaves (`false`: stop timers, drop previews) and returns (`true`); a page starts on screen.
/// Compute in `render`, not here: a hidden page does not render.
pub fn follow<V: 'static>(
    store: &Entity<Store>,
    page: PageId,
    cx: &mut Context<V>,
    mut changed: impl FnMut(&mut V, bool, &mut Context<V>) + 'static,
) {
    let mut seen = Visibility {
        page,
        visible: true,
    };
    cx.observe(store, move |view, store, cx| {
        let state = store.read(cx);
        if let Some(visible) = seen.update(state.page, state.snap.is_some()) {
            changed(view, visible, cx);
        }
        if seen.visible {
            cx.notify();
        }
    })
    .detach();
}

struct Placeholder(&'static str);

impl Render for Placeholder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = t(self.0);
        let text = t("Not built yet. Use the SysVane app for this page.");
        div()
            .id("placeholder")
            .role(Role::Group)
            .aria_label(format!("{title}. {text}"))
            .p_6()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(text))
    }
}

fn placeholder(title: &'static str, cx: &mut App) -> AnyView {
    cx.new(|_| Placeholder(title)).into()
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{PAGES, PageId, Visibility};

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

    #[test]
    fn a_page_hears_only_changes_of_its_visibility() {
        let mut v = Visibility {
            page: PageId::Lcd,
            visible: true,
        };
        assert_eq!(v.update(PageId::Lcd, true), None);
        assert_eq!(v.update(PageId::Fan, true), Some(false));
        assert_eq!(v.update(PageId::Rgb, true), None);
        assert_eq!(v.update(PageId::Lcd, true), Some(true));
        // The data goes (a core of another version) while the page stays open, and comes back.
        assert_eq!(v.update(PageId::Lcd, false), Some(false));
        assert_eq!(v.update(PageId::Lcd, false), None);
        assert_eq!(v.update(PageId::Lcd, true), Some(true));
    }
}
