//! Building blocks shared by pages: scroll area, panel, stat, meter, graph.

use crate::i18n::{t, t_str, tf};
use crate::pages::{self, PageId};
use crate::store::Store;
use crate::theme::{heat, strong_border};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{SelectItem, SelectState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath};
use gpui_kit::*;
use std::time::{Duration, Instant};
use sysvane_ui_logic::held::Held;
use sysvane_ui_logic::series::HISTORY;
use sysvane_wire::{ControlId, ControlValue, DeviceId, Snapshot};

const ARROW_DEBOUNCE: Duration = Duration::from_millis(200);

/// Returns `Some(err)` only when `cur_err` is present and differs from `err_at_send`,
/// so a stale error already in the snapshot before sending does not falsely cancel a new command.
fn new_device_error(err_at_send: Option<&str>, cur_err: Option<&str>) -> Option<String> {
    match cur_err {
        Some(err) if Some(err) != err_at_send => Some(err.to_string()),
        _ => None,
    }
}

fn device_error<'a>(snap: &'a Snapshot, device: &DeviceId) -> Option<&'a str> {
    snap.devices
        .iter()
        .find(|d| d.id == *device)
        .and_then(|d| d.error.as_deref())
}

/// Coalesces rapid slider releases (e.g. held keyboard arrows) into one command after `ARROW_DEBOUNCE`.
#[derive(Default)]
struct SendDebounce {
    seq: u64,
    pending: Option<(u64, u64, i64)>, // (seq, ticket, value)
}

impl SendDebounce {
    fn schedule(&mut self, ticket: u64, value: i64) -> u64 {
        self.seq += 1;
        self.pending = Some((self.seq, ticket, value));
        self.seq
    }

    fn cancel(&mut self) {
        self.seq += 1;
        self.pending = None;
    }

    fn take_if_current(&mut self, seq: u64) -> Option<(u64, i64)> {
        if let Some((p_seq, ticket, value)) = self.pending
            && p_seq == seq
        {
            self.pending = None;
            return Some((ticket, value));
        }
        None
    }
}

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
        .child(div().flex_1().min_w_0().child(message))
}

/// Which control a `HeldSlider` is, and where it lives.
#[allow(dead_code)]
pub struct SliderSpec {
    pub page: PageId,
    pub device: DeviceId,
    pub control: ControlId,
    /// An i18n key or a dynamic label from a device descriptor.
    pub label: SharedString,
    pub min: i64,
    pub max: i64,
    /// Step size (values `<= 0` are treated as `1`).
    pub step: i64,
    /// Optional unit shown beside the current value (e.g. `"%"`, `"DPI"`).
    pub unit: Option<SharedString>,
}

#[allow(dead_code)]
impl SliderSpec {
    /// Creates a slider spec with `step = 1` and no unit.
    pub fn new(
        page: PageId,
        device: DeviceId,
        control: ControlId,
        label: impl Into<SharedString>,
        min: i64,
        max: i64,
    ) -> Self {
        Self {
            page,
            device,
            control,
            label: label.into(),
            min,
            max,
            step: 1,
            unit: None,
        }
    }

    pub fn step(mut self, step: i64) -> Self {
        self.step = step.max(1);
        self
    }

    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        let u = unit.into();
        self.unit = (!u.is_empty()).then_some(u);
        self
    }
}

fn snap_step(value: i64, min: i64, max: i64, step: i64) -> i64 {
    if max <= min {
        return min;
    }
    let step = step.max(1);
    if value <= min {
        return min;
    }
    if value >= max {
        return max;
    }
    let offset = value.saturating_sub(min);
    let rounded = ((offset + step / 2) / step) * step;
    min.saturating_add(rounded).clamp(min, max)
}

/// Guards `Held` so a stale `Release` emitted after going offline cannot send a command.
#[derive(Default)]
struct DragSession {
    held: Held,
    active: bool,
}

impl DragSession {
    fn drag(&mut self, value: i64) {
        self.active = true;
        self.held.drag(value);
    }

    fn release(&mut self, value: i64, now: std::time::Duration) -> Option<u64> {
        if !self.active {
            return None;
        }
        self.active = false;
        Some(self.held.release(value, now))
    }

    /// Cancels any in-flight drag/held value when the control is locked or goes offline (R5).
    fn cancel(&mut self) {
        self.active = false;
        self.held.cancel();
    }

    fn answered(&mut self, ticket: u64, ok: bool) -> bool {
        self.held.answered(ticket, ok)
    }

    fn shown(&mut self, device: i64, now: std::time::Duration) -> i64 {
        self.held.shown(device, now)
    }
}

/// Pure state transitions for `HeldSlider`, extracted so snapshot/offline/busy rules are
/// directly unit-testable (R2, R6).
struct SliderLogic {
    min: i64,
    max: i64,
    step: i64,
    enabled: bool,
    busy: bool,
    drag: DragSession,
    /// Raw value from the latest snapshot (never snapped so off-grid readings show truthfully).
    device_value: i64,
}

impl SliderLogic {
    fn new(min: i64, max: i64, step: i64, first: i64) -> Self {
        Self {
            min,
            max,
            step: step.max(1),
            enabled: true,
            busy: false,
            drag: DragSession::default(),
            device_value: first,
        }
    }

    fn interactive(&self, online: bool) -> bool {
        online && self.enabled && !self.busy
    }

    /// A value already released still goes out while the device is busy; the core queues it.
    fn can_send(&self, online: bool) -> bool {
        online && self.enabled
    }

    fn on_store_update(&mut self, online: bool, visible: bool, read_value: Option<i64>) -> bool {
        if !online {
            self.drag.cancel();
            return true;
        }
        if !visible {
            return false;
        }
        if let Some(value) = read_value {
            // C4: keep raw device value without snapping.
            self.device_value = value;
        }
        true
    }

    fn on_change(&mut self, raw: f32, online: bool) -> bool {
        if !self.interactive(online) {
            return false;
        }
        let snapped = snap_step(raw.round() as i64, self.min, self.max, self.step);
        self.drag.drag(snapped);
        true
    }

    fn on_release(
        &mut self,
        raw: f32,
        online: bool,
        now: std::time::Duration,
    ) -> Option<(u64, i64)> {
        if !self.interactive(online) {
            if !online || !self.enabled {
                self.drag.cancel();
            }
            return None;
        }
        let value = snap_step(raw.round() as i64, self.min, self.max, self.step);
        let ticket = self.drag.release(value, now)?;
        Some((ticket, value))
    }

    fn set_enabled(&mut self, enabled: bool) -> bool {
        if self.enabled == enabled {
            return false;
        }
        self.enabled = enabled;
        if !enabled {
            self.drag.cancel();
        }
        true
    }

    /// R2: `busy` locks user input without discarding a held value sent moments earlier.
    fn set_busy(&mut self, busy: bool) -> bool {
        if self.busy == busy {
            return false;
        }
        self.busy = busy;
        // The slider drops its mouse listeners while disabled, so an unfinished drag would never end.
        if busy && self.drag.active {
            self.drag.cancel();
        }
        true
    }

    fn shown(&mut self, now: std::time::Duration) -> i64 {
        self.drag.shown(self.device_value, now)
    }
}

fn format_slider_value(value: i64, unit: Option<&str>) -> String {
    match unit {
        Some("%") => format!("{value}%"),
        Some(u) if !u.is_empty() => format!("{value} {u}"),
        _ => value.to_string(),
    }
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
    label: SharedString,
    min: i64,
    max: i64,
    unit: Option<SharedString>,
    logic: SliderLogic,
    debounce: SendDebounce,
    error_at_send: Option<String>,
    awaiting_core: bool,
    epoch: Instant,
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
            step,
            unit,
        } = spec;
        let step = step.max(1);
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
                .step(step as f32)
                .default_value(first.clamp(min, max) as f32)
        });
        let send_dev = device.clone();
        let err_dev = device.clone();
        cx.subscribe_in(
            &state,
            window,
            move |this: &mut Self, _, event, window, cx| match event {
                SliderEvent::Change(v) => {
                    let online = this.store.read(cx).online();
                    if this.logic.on_change(v.end(), online) {
                        this.debounce.cancel();
                        this.awaiting_core = false;
                        cx.notify();
                    }
                }
                SliderEvent::Release(v) => {
                    let online = this.store.read(cx).online();
                    let Some((ticket, value)) =
                        this.logic.on_release(v.end(), online, this.epoch.elapsed())
                    else {
                        this.debounce.cancel();
                        this.awaiting_core = false;
                        this.sync(window, cx);
                        return;
                    };
                    this.error = None;
                    let seq = this.debounce.schedule(ticket, value);
                    let send_dev = send_dev.clone();
                    let control = control.clone();
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(ARROW_DEBOUNCE).await;
                        let send_job = this.update_in(cx, |this, window, cx| {
                            let (ticket, value) = this.debounce.take_if_current(seq)?;
                            let st = this.store.read(cx);
                            if !this.logic.can_send(st.online()) {
                                this.logic.drag.cancel();
                                this.awaiting_core = false;
                                this.sync(window, cx);
                                return None;
                            }
                            this.error_at_send = st
                                .snap
                                .as_deref()
                                .and_then(|s| device_error(s, &send_dev))
                                .map(str::to_string);
                            this.awaiting_core = true;
                            let reply = st.send(
                                send_dev.clone(),
                                control.clone(),
                                ControlValue::Int(value),
                            );
                            Some((ticket, reply))
                        });
                        if let Ok(Some((ticket, reply))) = send_job {
                            let result = reply.await;
                            let _ = this.update_in(cx, |this, window, cx| {
                                if this.logic.drag.answered(ticket, result.is_ok()) {
                                    if let Err(err) = result {
                                        this.awaiting_core = false;
                                        this.error = Some(err);
                                    }
                                    this.sync(window, cx);
                                }
                            });
                        }
                    })
                    .detach();
                }
            },
        )
        .detach();
        cx.observe_in(&store, window, move |this, store, window, cx| {
            let store = store.read(cx);
            let online = store.online();
            let read_value = store.snap.as_deref().and_then(&read);
            if !online {
                this.debounce.cancel();
                this.awaiting_core = false;
            } else if this.awaiting_core
                && let Some(err) = new_device_error(
                    this.error_at_send.as_deref(),
                    store
                        .snap
                        .as_deref()
                        .and_then(|s| device_error(s, &err_dev)),
                )
            {
                this.logic.drag.cancel();
                this.debounce.cancel();
                this.awaiting_core = false;
                this.error = Some(err);
            }
            if this
                .logic
                .on_store_update(online, pages::shown(store, page), read_value)
            {
                if read_value.is_some_and(|v| v == this.logic.shown(this.epoch.elapsed()))
                    && !this.logic.drag.active
                {
                    this.awaiting_core = false;
                }
                this.sync(window, cx);
            }
        })
        .detach();
        Self {
            store,
            state,
            id,
            label,
            min,
            max,
            unit,
            logic: SliderLogic::new(min, max, step, first),
            debounce: SendDebounce::default(),
            error_at_send: None,
            awaiting_core: false,
            epoch: Instant::now(),
            error: None,
        }
    }

    /// Optional extra lock (e.g. when a device is sleeping or disconnected). Cancels drags when `false`.
    pub fn set_enabled(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.logic.set_enabled(enabled) {
            if !enabled {
                self.debounce.cancel();
                self.awaiting_core = false;
                self.sync(window, cx);
            } else {
                cx.notify();
            }
        }
    }

    /// Locks input while the device is busy writing, preserving any held value (R2).
    pub fn set_busy(&mut self, busy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.logic.set_busy(busy) {
            self.sync(window, cx);
            cx.notify();
        }
    }

    /// Puts the thumb where `held` says without snapping raw device values.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.logic.shown(self.epoch.elapsed());
        let thumb = shown.clamp(self.min, self.max) as f32;
        self.state.update(cx, |state, cx| {
            if (state.value().end() - thumb).abs() >= 0.5 {
                state.set_value(thumb, window, cx);
            }
        });
        cx.notify();
    }
}

impl Render for HeldSlider {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let interactive = self.logic.interactive(self.store.read(cx).online());
        let value = self.logic.shown(self.epoch.elapsed());
        let label = t_str(&self.label).to_string();
        let shown = format_slider_value(value, self.unit.as_deref());
        div()
            .id(self.id.clone())
            .role(Role::Group)
            .aria_label(format!("{label}: {shown}"))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                row(
                    div().flex_1().min_w_0().truncate().child(label.clone()),
                    div().flex_none().child(shown),
                )
                .text_xs(),
            )
            .child(
                Slider::new(&self.state)
                    .accessibility_label(label)
                    .disabled(!interactive),
            )
            .children(
                self.error
                    .clone()
                    .map(|e| error_line(SharedString::from(format!("{}-error", self.id)), e, cx)),
            )
    }
}

/// A device's value for one control in the snapshot.
#[allow(dead_code)] // For the control pages.
pub fn control<'a>(
    snap: &'a Snapshot,
    device: &DeviceId,
    control: &ControlId,
) -> Option<&'a ControlValue> {
    snap.devices
        .iter()
        .find(|d| d.id == *device)?
        .controls
        .iter()
        .find(|c| c.id == *control)
        .map(|c| &c.value)
}

/// An on/off switch for a boolean control, with `HeldSlider`'s rules: it keeps the chosen side
/// while older snapshots arrive, goes back when the command fails, is disabled while the core is
/// away, and does nothing while its page is hidden.
#[allow(dead_code)] // For the control pages.
pub struct HeldToggle {
    store: Entity<Store>,
    device: DeviceId,
    control: ControlId,
    /// An i18n key or a dynamic label from a device descriptor.
    label: SharedString,
    /// 0 is off, 1 is on.
    held: Held,
    enabled: bool,
    busy: bool,
    awaiting_core: bool,
    error_at_send: Option<String>,
    epoch: Instant,
    device_on: bool,
    error: Option<String>,
}

#[allow(dead_code)]
impl HeldToggle {
    pub fn new(
        store: Entity<Store>,
        page: PageId,
        (device, id): (DeviceId, ControlId),
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, move |this, store, cx| {
            let store = store.read(cx);
            if !store.online() {
                this.held.cancel();
                this.awaiting_core = false;
                cx.notify();
                return;
            }
            if pages::shown(store, page) {
                if this.awaiting_core
                    && let Some(err) = new_device_error(
                        this.error_at_send.as_deref(),
                        store
                            .snap
                            .as_deref()
                            .and_then(|s| device_error(s, &this.device)),
                    )
                {
                    this.held.cancel();
                    this.awaiting_core = false;
                    this.error = Some(err);
                }
                this.read(store);
                cx.notify();
            }
        })
        .detach();
        let mut this = Self {
            store: store.clone(),
            device,
            control: id,
            label: label.into(),
            held: Held::default(),
            enabled: true,
            busy: false,
            awaiting_core: false,
            error_at_send: None,
            epoch: Instant::now(),
            device_on: false,
            error: None,
        };
        this.read(store.read(cx));
        this
    }

    /// Optional extra lock (e.g. when a device is sleeping or disconnected). Cancels held state when `false`.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            if !enabled {
                self.held.cancel();
                self.awaiting_core = false;
            }
            cx.notify();
        }
    }

    /// Locks input while the device is busy writing, preserving any held value (R2).
    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy != busy {
            self.busy = busy;
            cx.notify();
        }
    }

    fn read(&mut self, store: &Store) {
        let value = store
            .snap
            .as_deref()
            .and_then(|s| control(s, &self.device, &self.control));
        if let Some(ControlValue::Bool(on)) = value {
            self.device_on = *on;
            if i64::from(*on) == self.held.shown(i64::from(*on), self.epoch.elapsed()) {
                self.awaiting_core = false;
            }
        }
    }

    fn set(&mut self, on: bool, cx: &mut Context<Self>) {
        let st = self.store.read(cx);
        if !self.enabled || self.busy || !st.online() {
            return;
        }
        self.error_at_send = st
            .snap
            .as_deref()
            .and_then(|s| device_error(s, &self.device))
            .map(str::to_string);
        self.awaiting_core = true;
        let ticket = self.held.release(on.into(), self.epoch.elapsed());
        self.error = None;
        let reply = st.send(
            self.device.clone(),
            self.control.clone(),
            ControlValue::Bool(on),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                if this.held.answered(ticket, result.is_ok()) {
                    if let Err(err) = result {
                        this.awaiting_core = false;
                        this.error = Some(err);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for HeldToggle {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let interactive = self.store.read(cx).online() && self.enabled && !self.busy;
        let on = self.held.shown(self.device_on.into(), self.epoch.elapsed()) != 0;
        let id = SharedString::from(format!("toggle-{:?}-{:?}", self.device, self.control));
        let label = t_str(&self.label).to_string();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                row(
                    div().flex_1().min_w_0().truncate().child(label.clone()),
                    Switch::new(id.clone())
                        .checked(on)
                        .disabled(!interactive)
                        .accessibility_label(label)
                        .on_click(cx.listener(|this, on: &bool, _, cx| this.set(*on, cx))),
                )
                .text_xs(),
            )
            .children(
                self.error
                    .clone()
                    .map(|e| error_line(SharedString::from(format!("{id}-error")), e, cx)),
            )
    }
}

/// Accessible label appending selected state for tabs, chips, swatches, and pickers.
pub fn selected_aria(label: &str, active: bool) -> String {
    let key = if active {
        "{label}, selected"
    } else {
        "{label}, not selected"
    };
    tf(key, &[("label", label)])
}

/// Bordered card with separate DOM `id` and human-readable `aria_label`.
pub fn labeled_panel(
    id: impl Into<ElementId>,
    aria_label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(aria_label)
        .flex()
        .flex_col()
        .gap_3()
        .min_w_0()
        .p_4()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius_lg)
}

#[derive(Clone, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub label: SharedString,
}

impl SelectItem for Choice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

fn eq_opt_ci(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
        (None, None) => true,
        _ => false,
    }
}

fn needs_reapply(widget_val: Option<&str>, shown: Option<&str>) -> bool {
    !eq_opt_ci(widget_val, shown)
}

fn pos_ci(items: &[Choice], value: &str) -> Option<IndexPath> {
    items
        .iter()
        .position(|c| c.value.eq_ignore_ascii_case(value))
        .map(|row| IndexPath::default().row(row))
}

/// Pure hold state for `HeldSelect`, backed by `Held::cancel` so stale replies never clobber
/// newer choices and comparisons are case-insensitive throughout.
#[derive(Default)]
struct SelectHold {
    held: Held,
    held_value: Option<String>,
    shown: Option<String>,
    device: Option<String>,
    error_at_send: Option<String>,
    epoch_base: Option<Instant>,
}

impl SelectHold {
    fn elapsed(&mut self, now: Instant) -> Duration {
        let base = *self.epoch_base.get_or_insert(now);
        now.saturating_duration_since(base)
    }

    fn pick(&mut self, value: String, err_at_send: Option<String>, now: Instant) -> u64 {
        let at = self.elapsed(now);
        let ticket = self.held.release(1, at);
        self.held_value = Some(value.clone());
        self.shown = Some(value);
        self.error_at_send = err_at_send;
        ticket
    }

    fn answered(&mut self, ticket: u64, ok: bool) -> Option<Option<String>> {
        if !self.held.answered(ticket, ok) {
            return None;
        }
        if ok {
            return None;
        }
        self.held_value = None;
        self.error_at_send = None;
        let target = self.device.clone();
        if !eq_opt_ci(self.shown.as_deref(), target.as_deref()) {
            self.shown = target.clone();
            Some(target)
        } else {
            None
        }
    }

    fn cancel(&mut self) -> Option<Option<String>> {
        self.held.cancel();
        self.held_value = None;
        self.error_at_send = None;
        let target = self.device.clone();
        if !eq_opt_ci(self.shown.as_deref(), target.as_deref()) {
            self.shown = target.clone();
            Some(target)
        } else {
            None
        }
    }

    /// Updates state from snapshot. Returns `Some(new_value)` only when `set_selected_value` must run.
    fn sync(
        &mut self,
        device: Option<String>,
        device_err: Option<&str>,
        online: bool,
        now: Instant,
    ) -> Option<Option<String>> {
        self.device = device.clone();
        if !online {
            return self.cancel();
        }
        if self.held_value.is_some()
            && new_device_error(self.error_at_send.as_deref(), device_err).is_some()
        {
            return self.cancel();
        }
        let at = self.elapsed(now);
        if let Some(held_val) = self.held_value.clone() {
            let matched = eq_opt_ci(device.as_deref(), Some(&held_val));
            // Let `Held` decide timeout expiry (PATIENCE = 3 s).
            if matched || self.held.shown(0, at) == 0 {
                self.held.cancel();
                self.held_value = None;
                self.error_at_send = None;
            }
        }
        let target = self.held_value.clone().or(device);
        if !eq_opt_ci(target.as_deref(), self.shown.as_deref()) {
            self.shown = target.clone();
            Some(target)
        } else {
            None
        }
    }
}

/// Shared `Select` wrapper used by RGB, Monitor, and LCD pages: avoids 1 s scroll resets,
/// matches case-insensitively, holds sent choices across stale ticks, and cancels immediately on
/// command failure, new `Device.error`, disconnect, or device switch.
pub struct HeldSelect {
    pub state: Entity<SelectState<Vec<Choice>>>,
    hold: SelectHold,
    items_cache: Vec<(String, String)>,
    pub syncing: bool,
}

impl HeldSelect {
    pub fn new(
        items: Vec<Choice>,
        initial: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let sel = initial.and_then(|v| pos_ci(&items, v));
        let items_cache: Vec<(String, String)> = items
            .iter()
            .map(|c| (c.value.clone(), c.label.to_string()))
            .collect();
        let state = cx.new(|cx| SelectState::new(items, sel, window, cx));
        let hold = SelectHold {
            device: initial.map(str::to_string),
            shown: initial.map(str::to_string),
            ..Default::default()
        };
        Self {
            state,
            hold,
            items_cache,
            syncing: false,
        }
    }

    /// Use for controls sent to the core (holds until snapshot matches, timeout, error, or disconnect).
    pub fn pick(&mut self, value: String, err_at_send: Option<&str>) -> u64 {
        self.hold
            .pick(value, err_at_send.map(str::to_string), Instant::now())
    }

    /// Use for local draft selectors (updates display immediately with no 3 s hold).
    pub fn pick_draft(&mut self, value: String) {
        self.hold.cancel();
        self.hold.shown = Some(value);
    }

    pub fn answered(&mut self, ticket: u64, ok: bool, window: &mut Window, cx: &mut App) {
        if let Some(target) = self.hold.answered(ticket, ok) {
            self.apply_selected(target.as_deref(), window, cx);
        }
    }

    /// Clears any hold (e.g. when switching which monitor is active).
    pub fn cancel(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(target) = self.hold.cancel() {
            self.apply_selected(target.as_deref(), window, cx);
        }
    }

    pub fn sync(
        &mut self,
        items: Vec<Choice>,
        device_value: Option<&str>,
        device_err: Option<&str>,
        online: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let next_cache: Vec<(String, String)> = items
            .iter()
            .map(|c| (c.value.clone(), c.label.to_string()))
            .collect();
        if next_cache != self.items_cache {
            self.items_cache = next_cache;
            self.syncing = true;
            self.state
                .update(cx, |s, cx| s.set_items(items, window, cx));
            self.syncing = false;
        }
        let target = self.hold.sync(
            device_value.map(str::to_string),
            device_err,
            online,
            Instant::now(),
        );
        if let Some(val) = target {
            self.apply_selected(val.as_deref(), window, cx);
        } else {
            // Only re-apply if the widget's actual selected value drifted from `hold.shown`
            // (so open menus keep their highlight and scroll position during `replace_items`).
            let widget_val = self.state.read(cx).selected_value().map(|s| s.as_str());
            if needs_reapply(widget_val, self.hold.shown.as_deref()) {
                let keep = self.hold.shown.clone();
                self.apply_selected(keep.as_deref(), window, cx);
            }
        }
    }

    fn apply_selected(&mut self, value: Option<&str>, window: &mut Window, cx: &mut App) {
        self.syncing = true;
        match value {
            Some(v) => {
                // Match case-insensitively against current items so `SelectState` finds the row.
                let canonical = self
                    .items_cache
                    .iter()
                    .find(|(iv, _)| iv.eq_ignore_ascii_case(v))
                    .map(|(iv, _)| iv.clone())
                    .unwrap_or_else(|| v.to_string());
                self.state
                    .update(cx, |s, cx| s.set_selected_value(&canonical, window, cx));
            }
            None => {
                self.state
                    .update(cx, |s, cx| s.set_selected_index(None, window, cx));
            }
        }
        self.syncing = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Choice, SelectHold, SendDebounce, SliderLogic, format_slider_value, needs_reapply,
        new_device_error, pos_ci, snap_step,
    };
    use std::time::{Duration, Instant};

    const SELECT_PATIENCE: Duration = Duration::from_secs(3);

    #[test]
    fn slider_snaps_to_step_and_formats_unit() {
        assert_eq!(snap_step(123, 100, 42000, 50), 100);
        assert_eq!(snap_step(126, 100, 42000, 50), 150);
        assert_eq!(snap_step(42500, 100, 42000, 50), 42000);
        // C3: exact endpoints stay reachable when range is not divisible by step.
        assert_eq!(snap_step(100, 0, 100, 30), 100);
        assert_eq!(snap_step(90, 0, 100, 30), 90);
        assert_eq!(snap_step(1, 0, 1, 7), 1);
        assert_eq!(snap_step(0, 0, 1, 7), 0);
        assert_eq!(snap_step(5, 10, 100, 0), 10);
        assert_eq!(format_slider_value(60, Some("%")), "60%");
        assert_eq!(format_slider_value(1600, Some("DPI")), "1600 DPI");
        assert_eq!(format_slider_value(20, None), "20");
    }

    #[test]
    fn device_value_stays_raw_without_snapping() {
        // C4/R6: exercises the real `on_store_update` -> `shown` path, not just string formatting.
        let mut logic = SliderLogic::new(100, 42000, 50, 825);
        assert_eq!(logic.shown(Duration::from_secs(0)), 825);
        assert!(logic.on_store_update(true, true, Some(825)));
        assert_eq!(logic.shown(Duration::from_secs(1)), 825);
        assert_eq!(
            format_slider_value(logic.shown(Duration::from_secs(1)), Some("DPI")),
            "825 DPI"
        );

        let mut pct = SliderLogic::new(0, 100, 10, 15);
        assert_eq!(pct.shown(Duration::from_secs(0)), 15);
        assert!(pct.on_store_update(true, true, Some(15)));
        assert_eq!(pct.shown(Duration::from_secs(1)), 15);
    }

    #[test]
    fn offline_update_cancels_drag_and_blocks_later_release() {
        // C2/R6: exercises the real `on_store_update(false, ...)` path.
        let mut logic = SliderLogic::new(0, 100, 1, 10);
        assert!(logic.on_change(40.0, true));
        assert_eq!(logic.shown(Duration::from_secs(0)), 40);
        // Core drops mid-drag.
        assert!(logic.on_store_update(false, true, None));
        assert_eq!(logic.shown(Duration::from_secs(1)), 10);
        // Core returns and a stray Release fires without a new Change -> no command sent.
        assert!(logic.on_store_update(true, true, Some(10)));
        assert_eq!(logic.on_release(40.0, true, Duration::from_secs(2)), None);
        assert_eq!(logic.shown(Duration::from_secs(2)), 10);
        // Fresh drag + release in the new session works normally.
        assert!(logic.on_change(60.0, true));
        assert!(
            logic
                .on_release(60.0, true, Duration::from_secs(3))
                .is_some()
        );
        assert_eq!(logic.shown(Duration::from_secs(3)), 60);
    }

    #[test]
    fn busy_locks_input_without_dropping_held_value() {
        // R2: releasing a slider then receiving `busy: true` keeps the chosen value shown.
        let mut logic = SliderLogic::new(0, 100, 1, 20);
        assert!(logic.on_change(75.0, true));
        assert!(
            logic
                .on_release(75.0, true, Duration::from_secs(0))
                .is_some()
        );
        assert!(logic.set_busy(true));
        assert!(!logic.interactive(true));
        assert!(logic.can_send(true) && !logic.can_send(false));
        assert!(logic.on_store_update(true, true, Some(20)));
        assert_eq!(logic.shown(Duration::from_secs(1)), 75);
        // New user input is ignored while busy.
        assert!(!logic.on_change(10.0, true));
        assert_eq!(logic.on_release(10.0, true, Duration::from_secs(1)), None);
        // Once the write finishes, busy clears and the device's new value shows.
        assert!(logic.set_busy(false));
        assert!(logic.on_store_update(true, true, Some(75)));
        assert_eq!(logic.shown(Duration::from_secs(2)), 75);
        // Busy in the middle of a drag ends it: a later stray release sends nothing.
        assert!(logic.on_change(40.0, true));
        assert!(logic.set_busy(true));
        assert_eq!(logic.shown(Duration::from_secs(3)), 75);
        assert!(logic.set_busy(false));
        assert_eq!(logic.on_release(40.0, true, Duration::from_secs(4)), None);
    }

    #[test]
    fn new_device_error_ignores_stale_error_and_cancels_fresh_error() {
        // Pre-existing error already on snapshot before send must NOT cancel.
        assert_eq!(new_device_error(Some("old"), Some("old")), None);
        assert_eq!(new_device_error(None, None), None);
        // Fresh error (from None -> Some, or changed text) cancels immediately.
        assert_eq!(
            new_device_error(None, Some("refused")),
            Some("refused".into())
        );
        assert_eq!(
            new_device_error(Some("old"), Some("new")),
            Some("new".into())
        );
    }

    #[test]
    fn debounce_coalesces_rapid_releases_and_keeps_final_value() {
        let mut d = SendDebounce::default();
        let s1 = d.schedule(1, 51);
        let s2 = d.schedule(2, 52);
        let s3 = d.schedule(3, 55);
        assert_eq!(d.take_if_current(s1), None);
        assert_eq!(d.take_if_current(s2), None);
        assert_eq!(d.take_if_current(s3), Some((3, 55)));
        // Disconnect cancels a pending debounced send.
        let s4 = d.schedule(4, 70);
        d.cancel();
        assert_eq!(d.take_if_current(s4), None);
    }

    #[test]
    fn select_hold_covers_timeout_rejection_disconnect_switch_and_case() {
        let t0 = Instant::now();
        let mut h = SelectHold::default();
        assert_eq!(
            h.sync(Some("Static".into()), None, true, t0),
            Some(Some("Static".into()))
        );
        // Case-insensitive match: no spurious reset.
        assert_eq!(
            h.sync(
                Some("static".into()),
                None,
                true,
                t0 + Duration::from_secs(1)
            ),
            None
        );

        // Stale snapshot holds choice; fresh core error cancels immediately.
        let _ = h.pick("Rainbow".into(), None, t0);
        assert_eq!(
            h.sync(
                Some("Static".into()),
                None,
                true,
                t0 + Duration::from_secs(1)
            ),
            None
        );
        assert_eq!(
            h.sync(
                Some("Static".into()),
                Some("refused"),
                true,
                t0 + Duration::from_secs(1)
            ),
            Some(Some("Static".into()))
        );

        // Stale pre-existing error already on snapshot before send must NOT cancel.
        let _ = h.pick("Breathing".into(), Some("old-err".into()), t0);
        assert_eq!(
            h.sync(
                Some("Static".into()),
                Some("old-err"),
                true,
                t0 + Duration::from_secs(1)
            ),
            None
        );
        // Changed error cancels immediately.
        assert_eq!(
            h.sync(
                Some("Static".into()),
                Some("new-err"),
                true,
                t0 + Duration::from_secs(1)
            ),
            Some(Some("Static".into()))
        );

        // Timeout after 3 s reverts to device value.
        let _ = h.pick("Breathing".into(), None, t0);
        assert_eq!(
            h.sync(Some("Static".into()), None, true, t0 + SELECT_PATIENCE),
            Some(Some("Static".into()))
        );

        // Disconnect cancels immediately.
        let _ = h.pick("Direct".into(), None, t0);
        assert_eq!(
            h.sync(
                Some("Static".into()),
                None,
                false,
                t0 + Duration::from_millis(200)
            ),
            Some(Some("Static".into()))
        );

        // Monitor switch (`cancel`) clears hold cleanly.
        let _ = h.pick("2560x1440".into(), None, t0);
        assert_eq!(h.cancel(), Some(Some("Static".into())));

        // Command-level rejection (`answered(..., false)`) reverts immediately.
        let t_rej = h.pick("Breathing".into(), None, t0);
        assert_eq!(h.answered(t_rej, false), Some(Some("Static".into())));

        // Items list changed: only re-apply when widget selection drifted from `shown`.
        assert!(!needs_reapply(Some("static"), Some("Static")));
        assert!(needs_reapply(None, Some("Static")));
        assert!(needs_reapply(Some("Rainbow"), Some("Static")));
        let items = vec![
            Choice {
                value: "Static".into(),
                label: "Static".into(),
            },
            Choice {
                value: "Rainbow".into(),
                label: "Rainbow".into(),
            },
        ];
        assert_eq!(pos_ci(&items, "rainbow").map(|p| p.row), Some(1));
    }
}
