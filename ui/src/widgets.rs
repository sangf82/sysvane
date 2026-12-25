//! Building blocks shared by pages: scroll area, panel, stat, meter, graph.

use crate::i18n::{t, tf};
use crate::pages::{self, PageId};
use crate::store::Store;
use crate::theme::{heat, strong_border};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::*;
use std::time::Instant;
use sysvane_ui_logic::held::Held;
use sysvane_ui_logic::series::HISTORY;
use sysvane_wire::{ControlId, ControlValue, DeviceId, Snapshot};

// Screen readers and agent-desktop only see elements with an id and a role.

/// The scroll position of one page. Keep it in the page's view; it also scrolls by keyboard.
pub struct Scroll {
    handle: ScrollHandle,
    focus: FocusHandle,
}

impl Scroll {
    pub fn new(cx: &mut App) -> Self {
        Self {
            handle: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn area(&self, label: &'static str, content: impl IntoElement) -> impl IntoElement {
        let handle = self.handle.clone();
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id(label)
                    .role(Role::ScrollView)
                    .aria_label(label)
                    .track_focus(&self.focus)
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.handle)
                    .on_key_down({
                        let focus = self.focus.clone();
                        move |event, window, cx| {
                            // Arrows and Home/End in a focused input or slider are not ours.
                            if !focus.is_focused(window) {
                                return;
                            }
                            let page = f32::from(handle.bounds().size.height) * 0.9;
                            let down = match event.keystroke.key.as_str() {
                                "up" => -48.,
                                "down" => 48.,
                                "pageup" => -page,
                                "pagedown" => page,
                                "home" => -1e7,
                                "end" => 1e7,
                                _ => return,
                            };
                            let mut at = handle.offset();
                            at.y = (at.y - px(down)).clamp(-handle.max_offset().y, px(0.));
                            handle.set_offset(at);
                            cx.stop_propagation();
                            window.refresh();
                        }
                    })
                    .child(content),
            )
            .vertical_scrollbar(&self.handle)
    }
}

/// Muted small text.
pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Label left, value right.
pub fn row(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .flex()
        .justify_between()
        .items_center()
        .gap_3()
        .child(left)
        .child(right)
}

/// A bordered card that fills its grid cell. `name` is unique on the page.
pub fn panel(name: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let name = name.into();
    div()
        .id(name.clone())
        .role(Role::Group)
        .aria_label(name)
        .flex()
        .flex_col()
        .gap_3()
        .min_w_0()
        .p_4()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius_lg)
}

/// A line of text a screen reader can read. UIA reads a label's value, not its name.
pub fn said(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).role(Role::Label).aria_value(text.into())
}

pub fn stat(label: &'static str, value: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let value = value.into();
    said(label, format!("{label}: {value}"))
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(muted(label, cx))
        .child(
            div()
                .text_size(px(22.))
                .font_weight(FontWeight::MEDIUM)
                .child(value),
        )
}

pub fn bar(value: f64, color: Hsla, cx: &App) -> Div {
    div()
        .h(px(6.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(cx.theme().muted)
        .child(
            div()
                .h_full()
                .w(relative(value.clamp(0., 100.) as f32 / 100.))
                .bg(color),
        )
}

pub fn meter(label: &'static str, value: f64, right: String, cx: &App) -> Stateful<Div> {
    div()
        .id(label)
        .role(Role::Meter)
        .aria_label(format!("{label}: {right}"))
        .aria_numeric_value(value)
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(100.)
        .flex()
        .flex_col()
        .gap_1()
        .child(row(label, div().child(right)).text_xs())
        .child(bar(value, heat(value, 60., 85.), cx))
}

/// History line with a soft fill, newest sample at the right edge. `flip` hangs it from the top.
pub fn graph(data: &[f64], max: f64, flip: bool, color: Hsla) -> impl IntoElement {
    let data = data[data.len().saturating_sub(HISTORY)..].to_vec();
    // No scale yet: draw against 1 rather than divide by zero.
    let max = if max > 0. { max } else { 1. };
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            if data.len() < 2 {
                return;
            }
            let start = HISTORY - data.len();
            let at = |i: usize| {
                let x = (start + i) as f32 / (HISTORY - 1) as f32;
                let f = (data[i] / max).clamp(0., 1.) as f32 * 0.96;
                let y = if flip { f } else { 1. - f };
                point(b.left() + b.size.width * x, b.top() + b.size.height * y)
            };
            let base = if flip { b.top() } else { b.bottom() };
            let mut fill = PathBuilder::fill();
            let mut line = PathBuilder::stroke(px(1.5));
            fill.move_to(point(at(0).x, base));
            line.move_to(at(0));
            for i in 0..data.len() {
                fill.line_to(at(i));
                line.line_to(at(i));
            }
            fill.line_to(point(at(data.len() - 1).x, base));
            fill.close();
            if let Ok(path) = fill.build() {
                window.paint_path(path, color.opacity(0.16));
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
}

/// The faint 10 by 4 measuring lines behind a plot.
fn grid(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            for i in 1..10 {
                let x = b.left() + b.size.width * (i as f32 / 10.);
                let line = Bounds::new(point(x, b.top()), size(px(1.), b.size.height));
                window.paint_quad(fill(line, color));
            }
            for i in 1..4 {
                let y = b.top() + b.size.height * (i as f32 / 4.);
                let line = Bounds::new(point(b.left(), y), size(b.size.width, px(1.)));
                window.paint_quad(fill(line, color));
            }
        },
    )
    .absolute()
    .size_full()
}

/// A titled plot with its scale and time axis.
pub fn chart(
    title: &'static str,
    scale: String,
    plot: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("chart-{title}")))
        .role(Role::Image)
        .aria_label(tf(
            "{title}, last 2 minutes, scale {scale}",
            &[("title", title), ("scale", &scale)],
        ))
        .flex()
        .flex_col()
        .flex_1()
        .gap_1()
        .child(row(muted(title, cx), muted(scale, cx)))
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(96.))
                .border_1()
                .border_color(strong_border(cx))
                .rounded(cx.theme().radius)
                .overflow_hidden()
                .child(grid(cx.theme().muted))
                .child(plot),
        )
        .child(row(muted(t("2 minutes ago"), cx), muted(t("now"), cx)))
}

/// A command's failure, or `Device.error` from the snapshot, on the page that asked. `id` is
/// unique on the page.
#[allow(dead_code)] // For the control pages.
pub fn error_line(
    id: impl Into<ElementId>,
    message: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let message = message.into();
    div()
        .id(id)
        .role(Role::Alert)
        .aria_label(message.clone())
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .child(
            div()
                .flex_none()
                .size_2()
                .rounded_full()
                .bg(cx.theme().danger),
        )
        .child(message)
}

/// Which control a `HeldSlider` is, and where it lives.
#[allow(dead_code)]
pub struct SliderSpec {
    pub page: PageId,
    pub device: DeviceId,
    pub control: ControlId,
    /// An i18n key.
    pub label: &'static str,
    pub min: i64,
    pub max: i64,
}

/// A whole-number slider. It sends when the drag ends, keeps showing the chosen value while older
/// snapshots arrive, goes back to the device's value when the command fails, is disabled while the
/// core is away, and does nothing while its page is hidden. `read` finds the device's value.
#[allow(dead_code)] // For the control pages.
pub struct HeldSlider {
    store: Entity<Store>,
    state: Entity<SliderState>,
    /// Unique for each device and control.
    id: SharedString,
    label: &'static str,
    held: Held,
    epoch: Instant,
    device_value: i64,
    error: Option<String>,
}

#[allow(dead_code)]
impl HeldSlider {
    pub fn new(
        store: Entity<Store>,
        spec: SliderSpec,
        read: impl Fn(&Snapshot) -> Option<i64> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let SliderSpec {
            page,
            device,
            control,
            label,
            min,
            max,
        } = spec;
        let id = SharedString::from(format!("slider-{device:?}-{control:?}"));
        let first = store
            .read(cx)
            .snap
            .as_deref()
            .and_then(&read)
            .unwrap_or(min);
        let state = cx.new(|_| {
            SliderState::new()
                .min(min as f32)
                .max(max as f32)
                .step(1.)
                .default_value(first as f32)
        });
        cx.subscribe_in(
            &state,
            window,
            move |this: &mut Self, _, event, window, cx| match event {
                SliderEvent::Change(v) => {
                    this.held.drag(v.end().round() as i64);
                    cx.notify();
                }
                SliderEvent::Release(v) => {
                    let value = v.end().round() as i64;
                    let ticket = this.held.release(value, this.epoch.elapsed());
                    this.error = None;
                    let reply = this.store.read(cx).send(
                        device.clone(),
                        control.clone(),
                        ControlValue::Int(value),
                    );
                    cx.spawn_in(window, async move |this, cx| {
                        let result = reply.await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            if this.held.answered(ticket, result.is_ok()) {
                                this.error = result.err();
                                this.sync(window, cx);
                            }
                        });
                    })
                    .detach();
                }
            },
        )
        .detach();
        cx.observe_in(&store, window, move |this, store, window, cx| {
            let store = store.read(cx);
            if !pages::shown(store, page) {
                return;
            }
            if let Some(value) = store.snap.as_deref().and_then(&read) {
                this.device_value = value;
            }
            this.sync(window, cx);
        })
        .detach();
        Self {
            store,
            state,
            id,
            label,
            held: Held::default(),
            epoch: Instant::now(),
            device_value: first,
            error: None,
        }
    }

    /// Puts the thumb where `held` says.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.held.shown(self.device_value, self.epoch.elapsed());
        self.state.update(cx, |state, cx| {
            if state.value().end().round() as i64 != shown {
                state.set_value(shown as f32, window, cx);
            }
        });
        cx.notify();
    }
}

impl Render for HeldSlider {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let online = self.store.read(cx).online();
        let value = self.state.read(cx).value().end().round();
        let label = t(self.label);
        div()
            .id(self.id.clone())
            .role(Role::Group)
            .aria_label(format!("{label}: {value}"))
            .flex()
            .flex_col()
            .gap_1()
            .child(row(label, div().child(format!("{value}"))).text_xs())
            .child(
                Slider::new(&self.state)
                    .accessibility_label(label)
                    .disabled(!online),
            )
            .children(
                self.error
                    .clone()
                    .map(|e| error_line(SharedString::from(format!("{}-error", self.id)), e, cx)),
            )
    }
}
