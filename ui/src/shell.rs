//! The window: navigation on the left, the open page on the right.

use crate::pages::{PAGES, PageId};
use crate::store::{Link, Store};
use crate::theme::{self, Scheme};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Selectable};
use gpui_kit::*;
use std::collections::HashMap;

fn left(icon: Option<IconName>, label: &'static str) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .gap_2()
        .children(icon.map(Icon::new))
        .child(label)
}

pub struct Shell {
    store: Entity<Store>,
    scheme: Scheme,
    /// Built on first visit, then kept so a page keeps its state.
    views: HashMap<PageId, AnyView>,
}

impl Shell {
    pub fn new(
        store: Entity<Store>,
        scheme: Scheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        theme::apply(scheme, window, cx);
        cx.observe_window_appearance(window, |this, window, cx| {
            theme::apply(this.scheme, window, cx);
        })
        .detach();
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            scheme,
            views: HashMap::new(),
        }
    }

    fn nav(&self, id: PageId, cx: &mut Context<Self>) -> impl IntoElement {
        let page = id.page();
        let store = self.store.clone();
        Button::new(page.label)
            .ghost()
            .w_full()
            .selected(self.store.read(cx).page == id)
            .accessibility_label(page.label)
            // A Button centres its content; one full-width child keeps it left.
            .child(left(Some(page.icon.clone()), page.label))
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.open(id, "", cx)))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.store.read(cx).page;
        let link = self.store.read(cx).link.clone();
        let store = self.store.clone();
        let view = self
            .views
            .entry(page)
            .or_insert_with(|| (page.page().build)(store, window, cx))
            .clone();
        let dot = match link {
            Link::Connected => cx.theme().primary,
            Link::Mismatch(_) | Link::Bad(_) => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let nav: Vec<_> = PAGES
            .iter()
            .map(|p| self.nav(p.id, cx).into_any_element())
            .collect();
        div()
            .flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(188.))
                    .p_2()
                    .gap_1()
                    .bg(cx.theme().sidebar)
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .children(nav)
                    .child(div().flex_1())
                    .child(
                        Button::new("theme")
                            .ghost()
                            .w_full()
                            .accessibility_label(self.scheme.label())
                            .child(left(None, self.scheme.label()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.scheme = this.scheme.next();
                                theme::apply(this.scheme, window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("link-status")
                            .role(Role::Status)
                            .aria_label(link.label())
                            .flex()
                            .items_start()
                            .gap_2()
                            .px_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(div().flex_none().mt_1().size_2().rounded_full().bg(dot))
                            .child(div().min_w_0().child(link.label())),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(div().size_full().overflow_y_scrollbar().child(view)),
            )
    }
}
