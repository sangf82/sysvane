//! The window: navigation on the left, the open page on the right. The navigation is its own
//! cached view, so a new snapshot redraws the page only.

use crate::pages::{PAGES, PageId};
use crate::store::{Link, Store};
use crate::theme::{self, PRIMARY_DEEP, Scheme};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Selectable};
use gpui_kit::*;
use std::collections::HashMap;

const SIDEBAR: f32 = 188.;

fn left(icon: Option<(IconName, Hsla)>, label: &'static str) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .gap_2()
        .children(icon.map(|(i, color)| Icon::new(i).text_color(color)))
        .child(label)
}

struct Sidebar {
    store: Entity<Store>,
}

impl Sidebar {
    fn nav(&self, id: PageId, cx: &App) -> AnyElement {
        let page = id.page();
        let store = self.store.clone();
        let active = self.store.read(cx).page == id;
        let (text, icon) = if active {
            (cx.theme().foreground, rgb(PRIMARY_DEEP).into())
        } else {
            (cx.theme().muted_foreground, cx.theme().muted_foreground)
        };
        Button::new(page.label)
            .ghost()
            .w_full()
            .selected(active)
            .aria_selected(active)
            // UIA gives a button no selected state, so the name says which page is open.
            .accessibility_label(if active {
                format!("{}, current page", page.label)
            } else {
                page.label.to_string()
            })
            // A Button centres its content; one full-width child keeps it left.
            .child(left(Some((page.icon.clone(), icon)), page.label).text_color(text))
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.open(id, "", cx)))
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let link = self.store.read(cx).link.clone();
        let scheme = self.store.read(cx).scheme;
        let dot = match link {
            Link::Connected => cx.theme().primary,
            Link::Mismatch(_) | Link::Bad(_) | Link::Denied => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let mut nav = Vec::new();
        let mut group = "";
        for page in PAGES {
            if page.group != group {
                group = page.group;
                nav.push(
                    div()
                        .id(SharedString::from(format!("group-{}", page.label)))
                        .role(Role::Label)
                        .aria_value(group)
                        .px_2()
                        .pt_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(group.to_uppercase())
                        .into_any_element(),
                );
            }
            nav.push(self.nav(page.id, cx));
        }
        let store = self.store.clone();
        div()
            .flex()
            .flex_col()
            .size_full()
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
                    .accessibility_label(scheme.label())
                    .child(left(None, scheme.label()))
                    .on_click(move |_, _, cx| {
                        store.update(cx, |s, cx| s.set_scheme(s.scheme.next(), cx))
                    }),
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
            )
    }
}

/// The line above the page: what is old or missing. It takes its own row and covers nothing.
fn notice(store: &Store) -> Option<String> {
    let snap = store.snap.as_ref()?;
    if store.link != Link::Connected {
        return Some(format!(
            "These are the last values received. {}",
            store.link.label()
        ));
    }
    (!snap.host.admin).then(|| {
        "The core has no administrator rights: CPU temperature is unavailable.".to_string()
    })
}

pub struct Shell {
    store: Entity<Store>,
    sidebar: Entity<Sidebar>,
    scheme: Scheme,
    /// Built on first visit, then kept so a page keeps its state.
    views: HashMap<PageId, AnyView>,
}

impl Shell {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scheme = store.read(cx).scheme;
        theme::apply(scheme, window, cx);
        cx.observe_window_appearance(window, |this, window, cx| {
            theme::apply(this.scheme, window, cx);
        })
        .detach();

        let sidebar = cx.new(|cx| {
            let key = |s: &Store| (s.page, s.link.clone(), s.scheme);
            let mut last = key(store.read(cx));
            cx.observe(&store, move |_, store, cx| {
                let now = key(store.read(cx));
                if now != last {
                    last = now;
                    cx.notify();
                }
            })
            .detach();
            Sidebar {
                store: store.clone(),
            }
        });

        let key = |s: &Store| (s.page, s.scheme, s.snap.is_some(), notice(s));
        let mut last = key(store.read(cx));
        cx.observe_in(&store, window, move |this, store, window, cx| {
            let now = key(store.read(cx));
            if now != last {
                last = now;
                let scheme = store.read(cx).scheme;
                if scheme != this.scheme {
                    this.scheme = scheme;
                    theme::apply(scheme, window, cx);
                }
                cx.notify();
            }
        })
        .detach();

        Self {
            store,
            sidebar,
            scheme,
            views: HashMap::new(),
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let page = store.page;
        let notice = notice(store);
        let stale = store.snap.is_some() && store.link != Link::Connected;
        let handle = self.store.clone();
        let view = self
            .views
            .entry(page)
            .or_insert_with(|| (page.page().build)(handle, window, cx))
            .clone();
        div()
            .flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_features(theme::tabular_numbers())
            .child(
                AnyView::from(self.sidebar.clone()).cached(
                    StyleRefinement::default()
                        .flex_none()
                        .w(px(SIDEBAR))
                        .h_full(),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(notice.map(|text| {
                        div()
                            .id("notice")
                            .role(Role::Status)
                            .aria_label(text.clone())
                            .flex_none()
                            .px_6()
                            .py_2()
                            .text_xs()
                            .bg(cx.theme().sidebar)
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(text)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .opacity(if stale { 0.6 } else { 1. })
                            .child(view),
                    ),
            )
    }
}
