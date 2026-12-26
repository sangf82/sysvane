//! Generic, capability-driven device overview and peripheral battery page.
//! Devices are rendered from declared `DeviceCapability` flags, `Extra` descriptors,
//! `connection`, `parent`, and `Snapshot.batteries` — never by vendor or model name.

use super::{PageId, follow};
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::{PRIMARY, WARN, badge_text, danger_text};
use crate::widgets::{
    HeldSlider, HeldToggle, Scroll, SliderSpec, bar, error_line, muted, row, said,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use sysvane_wire::{
    BatteryDevice, BatteryKind, BatteryStatus, ConnectionKind, ConnectionState, ControlId,
    ControlValue, Device, DeviceCapability, DeviceId, DeviceStatus, Extra, ExtraKind, Snapshot,
};

const TWO_COLUMNS: f32 = 720.;
const MAX_WIDTH: f32 = 1360.;
/// Sidebar + horizontal page padding.
const AROUND: f32 = 188. + 48.;

type ControlKey = (DeviceId, ControlId);

/// Descriptor signature for a cached control; recreated whenever any field changes (V4).
#[derive(Clone, PartialEq, Eq)]
struct ControlSpecKey {
    kind: ExtraKind,
    label: String,
    min: i64,
    max: i64,
    step: i64,
    unit: Option<String>,
}

enum CachedControl {
    Slider(Entity<HeldSlider>),
    Toggle(Entity<HeldToggle>),
}

impl CachedControl {
    fn view(&self) -> AnyView {
        match self {
            Self::Slider(e) => e.clone().into(),
            Self::Toggle(e) => e.clone().into(),
        }
    }

    fn set_state(&self, enabled: bool, busy: bool, window: &mut Window, cx: &mut App) {
        match self {
            Self::Slider(e) => e.update(cx, |s, cx| {
                s.set_enabled(enabled, window, cx);
                s.set_busy(busy, window, cx);
            }),
            Self::Toggle(e) => e.update(cx, |t, cx| {
                t.set_enabled(enabled, cx);
                t.set_busy(busy, cx);
            }),
        }
    }
}

struct Devices {
    store: Entity<Store>,
    scroll: Scroll,
    scanning: bool,
    scan_error: Option<String>,
    /// Cached stateful controls so `Held` drag/release state survives snapshot ticks.
    controls: HashMap<ControlKey, (ControlSpecKey, CachedControl)>,
    /// Per-control error messages for list/button controls.
    list_errors: HashMap<ControlKey, String>,
    /// Active capability filter (`None` = show all).
    filter: Option<DeviceCapability>,
}

pub fn build(store: Entity<Store>, _window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        follow(&store, PageId::Devices, cx, |_, _, _| {});
        Devices {
            store,
            scroll: Scroll::new(cx),
            scanning: false,
            scan_error: None,
            controls: HashMap::new(),
            list_errors: HashMap::new(),
            filter: None,
        }
    })
    .into()
}

fn capability_label(cap: DeviceCapability) -> &'static str {
    match cap {
        DeviceCapability::Display => "Display",
        DeviceCapability::Lighting => "Lighting",
        DeviceCapability::Fan => "Fans",
        DeviceCapability::Lcd => "Cooler LCD",
        DeviceCapability::Keyboard => "Keyboard",
        DeviceCapability::Mouse => "Mouse",
        DeviceCapability::Headset => "Headset",
        DeviceCapability::Battery => "Battery",
    }
}

fn capability_icon(cap: DeviceCapability) -> IconName {
    match cap {
        DeviceCapability::Display => IconName::Frame,
        DeviceCapability::Lighting => IconName::Palette,
        DeviceCapability::Fan => IconName::Asterisk,
        DeviceCapability::Lcd => IconName::Inbox,
        DeviceCapability::Keyboard => IconName::Cpu,
        DeviceCapability::Mouse => IconName::Cpu,
        DeviceCapability::Headset => IconName::Cpu,
        DeviceCapability::Battery => IconName::Cpu,
    }
}

fn capability_page(cap: DeviceCapability) -> Option<(PageId, &'static str)> {
    match cap {
        DeviceCapability::Display => Some((PageId::Monitor, "Monitor")),
        DeviceCapability::Lighting => Some((PageId::Rgb, "RGB lighting")),
        DeviceCapability::Fan => Some((PageId::Fan, "Fans")),
        DeviceCapability::Lcd => Some((PageId::Lcd, "Cooler LCD")),
        _ => None,
    }
}

fn connection_kind_label(kind: ConnectionKind) -> &'static str {
    match kind {
        ConnectionKind::Wireless24 => "2.4 GHz wireless",
        ConnectionKind::Bluetooth => "Bluetooth",
        ConnectionKind::Wired => "Wired",
        ConnectionKind::Unknown => "Unknown connection",
    }
}

pub(super) fn battery_kind_label(kind: BatteryKind) -> &'static str {
    match kind {
        BatteryKind::Keyboard => "Keyboard",
        BatteryKind::Mouse => "Mouse",
        BatteryKind::Headset => "Headset",
        BatteryKind::Controller => "Controller",
        BatteryKind::Other => "Other",
    }
}

fn connection_state_label(state: ConnectionState) -> &'static str {
    match state {
        ConnectionState::Online => "Online",
        ConnectionState::Sleeping => "Sleeping",
        ConnectionState::Disconnected => "Disconnected",
    }
}

/// Maps well-known generic setting keys to i18n keys. Unknown keys return `None`
/// and display their wire label directly so new devices never require UI edits.
fn known_label(label: &str) -> Option<&'static str> {
    match label {
        "brightness" => Some("Brightness"),
        "contrast" => Some("Contrast"),
        "level" => Some("Level"),
        "sharpness" => Some("Sharpness"),
        "saturation" => Some("Saturation"),
        "hue" => Some("Hue"),
        "display_mode" => Some("Picture mode"),
        "volume" => Some("Volume"),
        "dpi" => Some("DPI"),
        "polling_rate" => Some("Polling rate"),
        "sleep_timeout" => Some("Sleep timeout"),
        "low_battery_warning" => Some("Low battery warning"),
        "sidetone" => Some("Sidetone"),
        "mic_volume" => Some("Mic volume"),
        "auto_off" => Some("Auto off"),
        "eq_preset" => Some("EQ preset"),
        _ => None,
    }
}

/// Pure formatting summary for a battery reading; distinguishes genuine 0% from unknown/disconnected.
pub(super) fn battery_summary(b: &BatteryDevice) -> (Option<u8>, &'static str, bool) {
    match b.status {
        BatteryStatus::Disconnected => (None, "Disconnected", false),
        BatteryStatus::Unreadable => (None, "Unknown", false),
        BatteryStatus::Sleeping => (b.percent, "Sleeping", false),
        BatteryStatus::Ok => {
            let pct = b.percent;
            let low = pct.is_some_and(|p| p <= b.low_threshold_pct && b.charging != Some(true));
            let state = if b.charging == Some(true) {
                "Charging"
            } else if low {
                "Low battery"
            } else {
                ""
            };
            (pct, state, low)
        }
    }
}

/// The reading and state in words.
pub(super) fn battery_status_text(b: &BatteryDevice) -> String {
    let (pct, state_key, _) = battery_summary(b);
    match (b.status, pct) {
        (BatteryStatus::Ok, Some(p)) if !state_key.is_empty() => {
            format!("{p}% · {}", t(state_key))
        }
        (BatteryStatus::Ok, Some(p)) => format!("{p}%"),
        (BatteryStatus::Sleeping, Some(p)) => format!(
            "{} · {}",
            tf("{p}% (last known)", &[("p", &p.to_string())]),
            t("Sleeping")
        ),
        (BatteryStatus::Sleeping, None) => t("Sleeping").into(),
        (BatteryStatus::Disconnected, _) => t("Disconnected").into(),
        _ => t("Unknown").into(),
    }
}

pub(super) fn battery_color(b: &BatteryDevice, low: bool, cx: &App) -> Hsla {
    if b.status == BatteryStatus::Ok && b.charging == Some(true) {
        rgb(PRIMARY).into()
    } else if low {
        cx.theme().danger
    } else if b.status == BatteryStatus::Sleeping {
        cx.theme().muted_foreground
    } else if b.percent.is_some_and(|p| p <= b.low_threshold_pct + 10) {
        rgb(WARN).into()
    } else {
        rgb(PRIMARY).into()
    }
}

fn device_title(d: &Device) -> String {
    if !d.name.is_empty() {
        return d.name.clone();
    }
    if d.id == DeviceId::Fake {
        return t("Test device").into();
    }
    if let Some(cap) = d.capabilities.first() {
        return t(capability_label(*cap)).into();
    }
    t("Unknown device").into()
}

fn device_key_str(id: &DeviceId) -> String {
    match id {
        DeviceId::Core => "core".into(),
        DeviceId::Fake => "fake".into(),
        DeviceId::Monitor(n) => format!("mon-{n}"),
        DeviceId::Lcd => "lcd".into(),
        DeviceId::Rgb => "rgb".into(),
        DeviceId::Fan(n) => format!("fan-{n}"),
        DeviceId::Id(s) => format!("id-{}", s.as_str()),
    }
}

fn extra_control_id(extra: &Extra) -> Option<ControlId> {
    if let Some(key) = &extra.key {
        Some(ControlId::Setting(key.clone()))
    } else if extra.code > 0 {
        Some(ControlId::Vcp(extra.code))
    } else {
        None
    }
}

fn format_int_value(value: i64, unit: Option<&str>) -> String {
    match unit {
        Some("%") => format!("{value}%"),
        Some(u) if !u.is_empty() => format!("{value} {u}"),
        _ => value.to_string(),
    }
}

fn control_int(d: &Device, id: &ControlId) -> Option<i64> {
    d.controls
        .iter()
        .find(|c| c.id == *id)
        .and_then(|c| match c.value {
            ControlValue::Int(v) => Some(v),
            _ => None,
        })
}

fn control_text<'a>(d: &'a Device, id: &ControlId) -> Option<&'a str> {
    d.controls
        .iter()
        .find(|c| c.id == *id)
        .and_then(|c| match &c.value {
            ControlValue::Text(s) => Some(s.as_str()),
            _ => None,
        })
}

fn control_bool(d: &Device, id: &ControlId) -> Option<bool> {
    d.controls
        .iter()
        .find(|c| c.id == *id)
        .and_then(|c| match c.value {
            ControlValue::Bool(v) => Some(v),
            _ => None,
        })
}

/// Devices that belong on the device overview (excludes `DeviceId::Core`).
fn hardware_devices(snap: &Snapshot) -> Vec<&Device> {
    snap.devices
        .iter()
        .filter(|d| d.id != DeviceId::Core)
        .collect()
}

/// Collects unique capabilities across all hardware devices in declaration order.
fn present_capabilities(devices: &[&Device]) -> Vec<DeviceCapability> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for d in devices {
        for &cap in &d.capabilities {
            if seen.insert(cap) {
                out.push(cap);
            }
        }
    }
    out
}

/// Pure tree builder that preserves every device even under cycles (`A -> A`, `A <-> B`)
/// and multi-level hierarchies (e.g. hub -> receiver -> mouse) (V3).
struct DeviceNode<'a> {
    device: &'a Device,
    children: Vec<DeviceNode<'a>>,
}

fn build_device_tree<'a>(hw: &[&'a Device]) -> Vec<DeviceNode<'a>> {
    let by_id: HashMap<&'a DeviceId, &'a Device> = hw.iter().map(|&d| (&d.id, d)).collect();

    // Determine effective parent for each device, breaking any cycle by promoting to root.
    let mut effective_parent: HashMap<&'a DeviceId, &'a DeviceId> = HashMap::new();
    for &d in hw {
        let Some(p) = d.parent.as_ref().filter(|p| by_id.contains_key(p)) else {
            continue;
        };
        let mut cur: &DeviceId = p;
        let mut seen: HashSet<&DeviceId> = HashSet::new();
        seen.insert(&d.id);
        let mut has_cycle = false;
        loop {
            if cur == &d.id {
                has_cycle = true;
                break;
            }
            if !seen.insert(cur) {
                break;
            }
            if let Some(next_p) = by_id[cur]
                .parent
                .as_ref()
                .filter(|np| by_id.contains_key(np))
            {
                cur = next_p;
            } else {
                break;
            }
        }
        if !has_cycle {
            effective_parent.insert(&d.id, p);
        }
    }

    let mut kids_map: HashMap<&'a DeviceId, Vec<&'a Device>> = HashMap::new();
    let mut roots: Vec<&'a Device> = Vec::new();
    for &d in hw {
        if let Some(&p) = effective_parent.get(&d.id) {
            kids_map.entry(p).or_default().push(d);
        } else {
            roots.push(d);
        }
    }

    // Standalone cards pair cleanly in 2 columns before full-width parent+children groups.
    roots.sort_by_key(|d| kids_map.contains_key(&d.id));

    fn build_node<'a>(
        d: &'a Device,
        kids_map: &HashMap<&'a DeviceId, Vec<&'a Device>>,
        visited: &mut HashSet<&'a DeviceId>,
    ) -> DeviceNode<'a> {
        let mut children = Vec::new();
        if let Some(kids) = kids_map.get(&d.id) {
            for &kid in kids {
                if visited.insert(&kid.id) {
                    children.push(build_node(kid, kids_map, visited));
                }
            }
        }
        DeviceNode {
            device: d,
            children,
        }
    }

    let mut visited = HashSet::new();
    let mut out = Vec::new();
    for d in roots {
        if visited.insert(&d.id) {
            out.push(build_node(d, &kids_map, &mut visited));
        }
    }
    out
}

fn node_matches_filter(node: &DeviceNode<'_>, filter: Option<DeviceCapability>) -> bool {
    match filter {
        None => true,
        Some(f) => {
            node.device.capabilities.contains(&f)
                || node
                    .children
                    .iter()
                    .any(|c| node_matches_filter(c, Some(f)))
        }
    }
}

/// Matches a `BatteryDevice` to a `Device` when the device's `StableId` equals `b.id`.
fn battery_for<'a>(snap: &'a Snapshot, device: &Device) -> Option<&'a BatteryDevice> {
    let DeviceId::Id(id) = &device.id else {
        return None;
    };
    snap.batteries.iter().find(|b| b.id == id.as_str())
}

fn badge(text: impl Into<SharedString>, color: Hsla, bg: Hsla) -> Div {
    div()
        .flex_none()
        .px_2()
        .py_0p5()
        .rounded_full()
        .text_xs()
        .text_color(color)
        .bg(bg)
        .child(text.into())
}

fn status_dot(color: Hsla) -> Div {
    div().flex_none().size_2().rounded_full().bg(color)
}

impl Devices {
    fn trigger_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scanning || !self.store.read(cx).online() {
            return;
        }
        self.scanning = true;
        self.scan_error = None;
        let reply =
            self.store
                .read(cx)
                .send(DeviceId::Core, ControlId::Scan, ControlValue::Bool(true));
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.await;
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1200))
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.scanning = false;
                this.scan_error = result.err();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn send_list_choice(
        &mut self,
        device: DeviceId,
        control: ControlId,
        value: ControlValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (device.clone(), control.clone());
        self.list_errors.remove(&key);
        let reply = self.store.read(cx).send(device, control, value);
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Err(err) = result {
                    this.list_errors.insert(key, err);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Ensures cached `HeldSlider` / `HeldToggle` views match current descriptors (V4)
    /// and updates device-level lock state (`online && Online && !busy`) (V2).
    fn sync_controls(&mut self, snap: &Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        let online = self.store.read(cx).online();
        let mut live = HashSet::new();
        for d in hardware_devices(snap) {
            let dev_online = online && d.connection == ConnectionState::Online;
            let dev_busy = d.busy;
            // Standalone Level / Brightness controls (e.g. fake device, receiver) without an Extra descriptor.
            let has_extra = |cid: &ControlId| {
                d.extras
                    .iter()
                    .any(|e| extra_control_id(e).as_ref() == Some(cid))
            };
            if control_int(d, &ControlId::Level).is_some() && !has_extra(&ControlId::Level) {
                let key = (d.id.clone(), ControlId::Level);
                let spec_key = ControlSpecKey {
                    kind: ExtraKind::Range,
                    label: "Level".into(),
                    min: 0,
                    max: 100,
                    step: 1,
                    unit: None,
                };
                live.insert(key.clone());
                let recreate = self.controls.get(&key).is_none_or(|(k, _)| k != &spec_key);
                if recreate {
                    let store = self.store.clone();
                    let dev = d.id.clone();
                    let entity = cx.new(|cx| {
                        HeldSlider::new(
                            store,
                            SliderSpec::new(
                                PageId::Devices,
                                dev.clone(),
                                ControlId::Level,
                                "Level",
                                0,
                                100,
                            ),
                            move |s| {
                                s.devices
                                    .iter()
                                    .find(|x| x.id == dev)
                                    .and_then(|x| control_int(x, &ControlId::Level))
                            },
                            window,
                            cx,
                        )
                    });
                    self.controls
                        .insert(key.clone(), (spec_key, CachedControl::Slider(entity)));
                }
                if let Some((_, ctl)) = self.controls.get(&key) {
                    ctl.set_state(dev_online, dev_busy, window, cx);
                }
            }
            // Only show inline Brightness on devices that don't have a dedicated Monitor/LCD page.
            let has_dedicated_brightness = d.capabilities.contains(&DeviceCapability::Display)
                || d.capabilities.contains(&DeviceCapability::Lcd);
            if !has_dedicated_brightness
                && control_int(d, &ControlId::Brightness).is_some()
                && !has_extra(&ControlId::Brightness)
            {
                let key = (d.id.clone(), ControlId::Brightness);
                let spec_key = ControlSpecKey {
                    kind: ExtraKind::Range,
                    label: "Brightness".into(),
                    min: 0,
                    max: 100,
                    step: 1,
                    unit: None,
                };
                live.insert(key.clone());
                let recreate = self.controls.get(&key).is_none_or(|(k, _)| k != &spec_key);
                if recreate {
                    let store = self.store.clone();
                    let dev = d.id.clone();
                    let entity = cx.new(|cx| {
                        HeldSlider::new(
                            store,
                            SliderSpec::new(
                                PageId::Devices,
                                dev.clone(),
                                ControlId::Brightness,
                                "Brightness",
                                0,
                                100,
                            ),
                            move |s| {
                                s.devices
                                    .iter()
                                    .find(|x| x.id == dev)
                                    .and_then(|x| control_int(x, &ControlId::Brightness))
                            },
                            window,
                            cx,
                        )
                    });
                    self.controls
                        .insert(key.clone(), (spec_key, CachedControl::Slider(entity)));
                }
                if let Some((_, ctl)) = self.controls.get(&key) {
                    ctl.set_state(dev_online, dev_busy, window, cx);
                }
            }

            // Generic peripheral `Extra` controls (`ControlId::Setting(key)`).
            // Monitor VCP extras (`code > 0`, `key: None`) belong on the Monitor page.
            for extra in &d.extras {
                if extra.key.is_none() || extra.read_only {
                    continue;
                }
                let Some(cid) = extra_control_id(extra) else {
                    continue;
                };
                let label_text: String =
                    known_label(&extra.label).map_or_else(|| extra.label.clone(), str::to_owned);
                match extra.kind {
                    ExtraKind::Range => {
                        let min = extra.min.unwrap_or(0);
                        let max = extra.max.unwrap_or(100);
                        if max <= min || control_int(d, &cid).is_none() {
                            continue;
                        }
                        let step = extra.step.unwrap_or(1);
                        let unit = extra.unit.clone();
                        let key = (d.id.clone(), cid.clone());
                        let spec_key = ControlSpecKey {
                            kind: ExtraKind::Range,
                            label: label_text.clone(),
                            min,
                            max,
                            step,
                            unit: unit.clone(),
                        };
                        live.insert(key.clone());
                        let recreate = self.controls.get(&key).is_none_or(|(k, _)| k != &spec_key);
                        if recreate {
                            let store = self.store.clone();
                            let dev = d.id.clone();
                            let cid_read = cid.clone();
                            let mut spec = SliderSpec::new(
                                PageId::Devices,
                                dev.clone(),
                                cid,
                                SharedString::from(label_text),
                                min,
                                max,
                            )
                            .step(step);
                            if let Some(u) = unit {
                                spec = spec.unit(u);
                            }
                            let entity = cx.new(|cx| {
                                HeldSlider::new(
                                    store,
                                    spec,
                                    move |s| {
                                        s.devices
                                            .iter()
                                            .find(|x| x.id == dev)
                                            .and_then(|x| control_int(x, &cid_read))
                                    },
                                    window,
                                    cx,
                                )
                            });
                            self.controls
                                .insert(key.clone(), (spec_key, CachedControl::Slider(entity)));
                        }
                        if let Some((_, ctl)) = self.controls.get(&key) {
                            ctl.set_state(dev_online, dev_busy, window, cx);
                        }
                    }
                    ExtraKind::Toggle => {
                        if control_bool(d, &cid).is_none() {
                            continue;
                        }
                        let key = (d.id.clone(), cid.clone());
                        let spec_key = ControlSpecKey {
                            kind: ExtraKind::Toggle,
                            label: label_text.clone(),
                            min: 0,
                            max: 0,
                            step: 0,
                            unit: None,
                        };
                        live.insert(key.clone());
                        let recreate = self.controls.get(&key).is_none_or(|(k, _)| k != &spec_key);
                        if recreate {
                            let store = self.store.clone();
                            let dev = d.id.clone();
                            let entity = cx.new(|cx| {
                                HeldToggle::new(
                                    store,
                                    PageId::Devices,
                                    (dev, cid),
                                    SharedString::from(label_text),
                                    cx,
                                )
                            });
                            self.controls
                                .insert(key.clone(), (spec_key, CachedControl::Toggle(entity)));
                        }
                        if let Some((_, ctl)) = self.controls.get(&key) {
                            ctl.set_state(dev_online, dev_busy, window, cx);
                        }
                    }
                    ExtraKind::List => {}
                }
            }
        }
        self.controls.retain(|k, _| live.contains(k));
        self.list_errors
            .retain(|(d, _), _| snap.devices.iter().any(|dev| dev.id == *d));
    }

    fn battery_card(&self, b: &BatteryDevice, cx: &App) -> Stateful<Div> {
        let (pct, _, low) = battery_summary(b);
        let conn = t(connection_kind_label(b.connection));
        let kind = t(battery_kind_label(b.kind));
        let status_text = battery_status_text(b);
        let dot_color = match b.status {
            BatteryStatus::Ok if low => cx.theme().danger,
            BatteryStatus::Ok => rgb(PRIMARY).into(),
            BatteryStatus::Sleeping => cx.theme().muted_foreground,
            BatteryStatus::Disconnected | BatteryStatus::Unreadable => cx.theme().muted_foreground,
        };
        let bar_color = battery_color(b, low, cx);
        let fill_pct = pct.map_or(0.0, f64::from);
        let accessible = format!("{}, {kind}, {conn}: {status_text}", b.name);

        div()
            .id(SharedString::from(format!("bat-{}", b.id)))
            .role(Role::Group)
            .aria_label(accessible)
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .p_4()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .opacity(if b.status == BatteryStatus::Disconnected {
                0.72
            } else {
                1.0
            })
            .child(row(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(b.name.clone()),
                    )
                    .child(muted(format!("{kind} · {conn}"), cx).truncate()),
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(status_dot(dot_color))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .when(low, |d| d.text_color(danger_text(cx)))
                            .child(match (b.status, pct) {
                                (BatteryStatus::Ok, Some(p))
                                | (BatteryStatus::Sleeping, Some(p)) => {
                                    format!("{p}%")
                                }
                                _ => "—".into(),
                            }),
                    ),
            ))
            .children(pct.map(|_| bar(fill_pct, bar_color, cx)))
            .child(muted(status_text, cx))
    }

    fn render_extra(
        &self,
        d: &Device,
        extra: &Extra,
        online: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cid = extra_control_id(extra)?;
        let display_label = match known_label(&extra.label) {
            Some(key) => t(key).to_string(),
            None => extra.label.clone(),
        };
        let key = (d.id.clone(), cid.clone());

        if extra.read_only {
            let value_text = match extra.kind {
                ExtraKind::Range => control_int(d, &cid)
                    .map(|v| format_int_value(v, extra.unit.as_deref()))
                    .unwrap_or_else(|| t("Unknown").into()),
                ExtraKind::Toggle => match control_bool(d, &cid) {
                    Some(true) => t("On").into(),
                    Some(false) => t("Off").into(),
                    None => t("Unknown").into(),
                },
                ExtraKind::List => control_text(d, &cid)
                    .map(|s| format_int_or_text(s, extra.unit.as_deref()))
                    .or_else(|| control_int(d, &cid).map(|v| v.to_string()))
                    .unwrap_or_else(|| t("Unknown").into()),
            };
            return Some(
                row(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(div().min_w_0().truncate().child(display_label))
                        .child(badge(t("Read-only"), badge_text(cx), cx.theme().muted)),
                    div()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .child(value_text),
                )
                .text_xs()
                .into_any_element(),
            );
        }

        match extra.kind {
            ExtraKind::Range | ExtraKind::Toggle => {
                let (_, ctl) = self.controls.get(&key)?;
                Some(ctl.view().into_any_element())
            }
            ExtraKind::List => {
                if extra.choices.is_empty() {
                    return None;
                }
                let current = control_text(d, &cid).unwrap_or("");
                let dev_id = d.id.clone();
                let err = self.list_errors.get(&key).cloned();
                let group_id =
                    SharedString::from(format!("list-{}-{}", device_key_str(&dev_id), extra.label));
                let buttons = extra.choices.iter().enumerate().map(|(i, choice)| {
                    let active = choice == current;
                    let text = format_int_or_text(choice, extra.unit.as_deref());
                    let dev = dev_id.clone();
                    let ctrl = cid.clone();
                    let val = choice.clone();
                    let accessible = format!("{display_label}: {text}");
                    Button::new(SharedString::from(format!("{group_id}-{i}")))
                        .ghost()
                        .xsmall()
                        .selected(active)
                        .toggled(active)
                        .disabled(!online)
                        .label(text)
                        .accessibility_label(accessible)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.send_list_choice(
                                dev.clone(),
                                ctrl.clone(),
                                ControlValue::Text(val.clone()),
                                window,
                                cx,
                            );
                        }))
                });
                Some(
                    div()
                        .id(group_id.clone())
                        .role(Role::Group)
                        .aria_label(display_label.clone())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().child(display_label.clone()))
                        .child(div().flex().flex_wrap().gap_1().children(buttons))
                        .children(err.map(|e| {
                            error_line(
                                SharedString::from(format!("{group_id}-error")),
                                tf("Could not change this: {why}", &[("why", &e)]),
                                cx,
                            )
                        }))
                        .into_any_element(),
                )
            }
        }
    }

    fn device_card(
        &self,
        node: &DeviceNode<'_>,
        snap: &Snapshot,
        parent_name: Option<String>,
        cols: u16,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let d = node.device;
        let online = self.store.read(cx).online();
        let dev_writable = online && d.connection == ConnectionState::Online && !d.busy;
        let title = device_title(d);
        let id_str = device_key_str(&d.id);
        let failed = d.status == DeviceStatus::Failed || d.error.is_some();
        let dot_color = if failed {
            cx.theme().danger
        } else if d.connection == ConnectionState::Online {
            rgb(PRIMARY).into()
        } else {
            cx.theme().muted_foreground
        };
        let state_text = if failed {
            t("Not working")
        } else if d.busy {
            t("Busy…")
        } else {
            t(connection_state_label(d.connection))
        };

        let sub_parts: Vec<String> = [
            d.model.clone().filter(|m| !m.is_empty()),
            parent_name.map(|p| tf("Paired with {parent}", &[("parent", &p)])),
        ]
        .into_iter()
        .flatten()
        .collect();

        // Capability badges (declared by the device driver, never hardcoded per brand).
        let cap_badges: Vec<Div> = d
            .capabilities
            .iter()
            .map(|&cap| badge(t(capability_label(cap)), badge_text(cx), cx.theme().muted))
            .collect();

        // Links to dedicated control pages driven strictly by declared capabilities.
        let mut jump_pages: Vec<(PageId, &'static str)> = Vec::new();
        for &cap in &d.capabilities {
            if let Some(target) = capability_page(cap)
                && !jump_pages.iter().any(|(p, _)| *p == target.0)
            {
                jump_pages.push(target);
            }
        }
        let jump_buttons: Vec<Button> = jump_pages
            .into_iter()
            .map(|(page, label)| {
                let store = self.store.clone();
                let target_label = t(label);
                Button::new(SharedString::from(format!("jump-{id_str}-{page:?}")))
                    .outline()
                    .xsmall()
                    .label(target_label)
                    .accessibility_label(format!("{}: {target_label}", t("Open page")))
                    .on_click(move |_, _, cx| {
                        store.update(cx, |s, cx| s.open(page, "", cx));
                    })
            })
            .collect();

        // Inline summaries derived from capability data.
        let mut summaries: Vec<String> = Vec::new();
        if let Some(bat) = battery_for(snap, d) {
            let (pct, st, _) = battery_summary(bat);
            let txt = match (pct, st.is_empty()) {
                (Some(p), true) => format!("{}: {p}%", t("Battery")),
                (Some(p), false) => format!("{}: {p}% · {}", t("Battery"), t(st)),
                (None, false) => format!("{}: {}", t("Battery"), t(st)),
                (None, true) => format!("{}: {}", t("Battery"), t("Unknown")),
            };
            summaries.push(txt);
        }
        if !d.fans.is_empty() {
            summaries.push(tf("{n} fans", &[("n", &d.fans.len().to_string())]));
        }
        if !d.rgb_devices.is_empty() {
            summaries.push(tf(
                "{n} zones",
                &[(
                    "n",
                    &d.rgb_devices
                        .iter()
                        .map(|r| r.zones.len().max(1))
                        .sum::<usize>()
                        .to_string(),
                )],
            ));
        }

        // Inline controls: standalone `Level`/`Brightness` + peripheral `Extra` descriptors.
        let mut controls_ui: Vec<AnyElement> = Vec::new();
        let has_extra = |cid: &ControlId| {
            d.extras
                .iter()
                .any(|e| extra_control_id(e).as_ref() == Some(cid))
        };
        if !has_extra(&ControlId::Level)
            && let Some((_, ctl)) = self.controls.get(&(d.id.clone(), ControlId::Level))
        {
            controls_ui.push(ctl.view().into_any_element());
        }
        if !has_extra(&ControlId::Brightness)
            && let Some((_, ctl)) = self.controls.get(&(d.id.clone(), ControlId::Brightness))
        {
            controls_ui.push(ctl.view().into_any_element());
        }
        for extra in &d.extras {
            if extra.key.is_none() {
                continue;
            }
            if let Some(el) = self.render_extra(d, extra, dev_writable, cx) {
                controls_ui.push(el);
            }
        }

        // Child cards (paired peripherals behind a receiver/hub, supports N-tier trees).
        let has_children = !node.children.is_empty();
        let child_cards: Vec<Stateful<Div>> = node
            .children
            .iter()
            .map(|c| self.device_card(c, snap, Some(title.clone()), cols, cx))
            .collect();

        let cap_icon = d
            .capabilities
            .first()
            .map_or(IconName::Cpu, |&c| capability_icon(c));

        let card_label = if sub_parts.is_empty() {
            format!("{title}: {state_text}")
        } else {
            format!("{title}, {}: {state_text}", sub_parts.join(" · "))
        };

        div()
            .id(SharedString::from(format!("dev-{id_str}")))
            .role(Role::Group)
            .aria_label(card_label)
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .p_4()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .when(cols == 2 && has_children, |el| el.col_span(2))
            .child(row(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(Icon::new(cap_icon).text_color(cx.theme().muted_foreground))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(title.clone()),
                            )
                            .children(
                                (!sub_parts.is_empty())
                                    .then(|| muted(sub_parts.join(" · "), cx).truncate()),
                            ),
                    ),
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(status_dot(dot_color))
                    .child(muted(state_text, cx)),
            ))
            .children(
                (!cap_badges.is_empty())
                    .then(|| div().flex().flex_wrap().gap_1().children(cap_badges)),
            )
            .children((!summaries.is_empty()).then(|| {
                said(
                    SharedString::from(format!("sum-{id_str}")),
                    summaries.join(" · "),
                )
                .child(muted(summaries.join(" · "), cx))
            }))
            .children((!controls_ui.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .children(controls_ui)
            }))
            .children(d.error.clone().map(|err| {
                // V11: `Device.error` may be a read error, so display it directly without a write prefix.
                error_line(SharedString::from(format!("err-{id_str}")), err, cx)
            }))
            .children((!jump_buttons.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .pt_1()
                    .children(jump_buttons)
            }))
            .children((!child_cards.is_empty()).then(|| {
                let grid = div().grid().gap_3().children(child_cards);
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(if cols == 2 {
                        grid.grid_cols(2)
                    } else {
                        grid.grid_cols(1)
                    })
            }))
    }
}

fn format_int_or_text(raw: &str, unit: Option<&str>) -> String {
    match unit {
        Some(u) if !u.is_empty() && raw.parse::<f64>().is_ok() => format!("{raw} {u}"),
        _ => raw.to_string(),
    }
}

impl Render for Devices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let online = store.online();
        let Some(snap) = store.snap.clone() else {
            return div().into_any_element();
        };
        self.sync_controls(&snap, window, cx);

        let width = (f32::from(window.viewport_size().width) - AROUND).min(MAX_WIDTH - 48.);
        let cols: u16 = if width + 48. > TWO_COLUMNS { 2 } else { 1 };
        let hw = hardware_devices(&snap);
        let caps = present_capabilities(&hw);

        // Reset filter if no device exposes that capability anymore.
        if let Some(f) = self.filter
            && !caps.contains(&f)
        {
            self.filter = None;
        }
        let active_filter = self.filter;

        // Build cycle-safe N-tier device tree (V3).
        let tree = build_device_tree(&hw);
        let battery_cards: Vec<Stateful<Div>> = snap
            .batteries
            .iter()
            .map(|b| self.battery_card(b, cx))
            .collect();

        let device_cards: Vec<Stateful<Div>> = tree
            .iter()
            .filter(|n| node_matches_filter(n, active_filter))
            .map(|n| self.device_card(n, &snap, None, cols, cx))
            .collect();

        let scan_label = if self.scanning {
            t("Scanning…")
        } else {
            t("Scan")
        };

        let filter_bar = (caps.len() > 1).then(|| {
            let all_btn = Button::new("filter-all")
                .ghost()
                .xsmall()
                .selected(active_filter.is_none())
                .toggled(active_filter.is_none())
                .label(t("All devices"))
                .accessibility_label(t("All devices"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filter = None;
                    cx.notify();
                }));
            let cap_btns = caps.iter().map(|&cap| {
                let label = t(capability_label(cap));
                Button::new(SharedString::from(format!("filter-{cap:?}")))
                    .ghost()
                    .xsmall()
                    .selected(active_filter == Some(cap))
                    .toggled(active_filter == Some(cap))
                    .label(label)
                    .accessibility_label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = Some(cap);
                        cx.notify();
                    }))
            });
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(all_btn)
                .children(cap_btns)
        });

        let grid = |cards: Vec<Stateful<Div>>| {
            let el = div().grid().gap_4().children(cards);
            if cols == 2 {
                el.grid_cols(2)
            } else {
                el.grid_cols(1)
            }
        };

        let empty = battery_cards.is_empty() && hw.is_empty();

        let page = div()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .w_full()
            .max_w(px(MAX_WIDTH))
            .mx_auto()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id("title")
                                    .role(Role::Heading)
                                    .aria_label(t("All and battery"))
                                    .text_2xl()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t("All and battery")),
                            )
                            .child(muted(
                                t("Devices are shown by their declared capabilities. Battery and connection status update automatically."),
                                cx,
                            )),
                    )
                    .child(
                        Button::new("scan")
                            .outline()
                            .disabled(!online || self.scanning)
                            .label(scan_label)
                            .accessibility_label(scan_label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.trigger_scan(window, cx);
                            })),
                    ),
            )
            .children(self.scan_error.clone().map(|err| {
                error_line(
                    "scan-error",
                    tf("Could not change this: {why}", &[("why", &err)]),
                    cx,
                )
            }))
            .children((!battery_cards.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id("batteries-heading")
                            .role(Role::Heading)
                            .aria_label(t("Batteries"))
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("Batteries")),
                    )
                    .child(grid(battery_cards))
            }))
            .children((!hw.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(row(
                        div()
                            .id("devices-heading")
                            .role(Role::Heading)
                            .aria_label(t("Devices"))
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("Devices")),
                        muted(tf("{n} devices", &[("n", &hw.len().to_string())]), cx),
                    ))
                    .children(filter_bar)
                    .child(grid(device_cards))
            }))
            .children(empty.then(|| {
                let msg = t("No devices detected yet. Plug in a supported device or press Scan.");
                div()
                    .id("no-devices")
                    .role(Role::Group)
                    .aria_label(msg)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .min_w_0()
                    .p_4()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius_lg)
                    .child(muted(msg, cx))
            }));

        self.scroll
            .area(t("All and battery"), page)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        battery_summary, extra_control_id, format_int_or_text, format_int_value, hardware_devices,
        present_capabilities,
    };
    use sysvane_wire::{
        BatteryDevice, BatteryKind, BatteryStatus, ConnectionKind, ControlId, DeviceCapability,
        DeviceId, Extra, SettingKey,
    };

    fn battery(
        status: BatteryStatus,
        percent: Option<u8>,
        charging: Option<bool>,
    ) -> BatteryDevice {
        BatteryDevice {
            id: "dev:1".into(),
            name: "Dev".into(),
            kind: BatteryKind::Mouse,
            connection: ConnectionKind::Wireless24,
            status,
            percent,
            charging,
            read_at_s: percent.map(|_| 1),
            low_threshold_pct: 20,
        }
    }

    #[test]
    fn battery_distinguishes_zero_from_unknown_and_disconnected() {
        assert_eq!(
            battery_summary(&battery(BatteryStatus::Ok, Some(0), Some(false))),
            (Some(0), "Low battery", true)
        );
        assert_eq!(
            battery_summary(&battery(BatteryStatus::Ok, Some(15), Some(true))),
            (Some(15), "Charging", false)
        );
        assert_eq!(
            battery_summary(&battery(BatteryStatus::Ok, Some(80), Some(false))),
            (Some(80), "", false)
        );
        assert_eq!(
            battery_summary(&battery(BatteryStatus::Sleeping, Some(50), None)),
            (Some(50), "Sleeping", false)
        );
        assert_eq!(
            battery_summary(&battery(BatteryStatus::Disconnected, None, None)),
            (None, "Disconnected", false)
        );
        assert_eq!(
            battery_summary(&battery(BatteryStatus::Unreadable, None, None)),
            (None, "Unknown", false)
        );
    }

    #[test]
    fn hardware_filter_excludes_core_and_collects_capabilities() {
        let mut s = sysvane_wire::sample();
        let mut extra = s.devices[0].clone();
        extra.id = DeviceId::Fake;
        extra.capabilities = vec![DeviceCapability::Mouse, DeviceCapability::Battery];
        s.devices.push(extra);
        let hw = hardware_devices(&s);
        assert_eq!(hw.len(), 1);
        assert_eq!(hw[0].id, DeviceId::Fake);
        assert_eq!(
            present_capabilities(&hw),
            vec![DeviceCapability::Mouse, DeviceCapability::Battery]
        );
    }

    #[test]
    fn extra_control_id_prefers_setting_key_over_vcp() {
        let s = Extra::toggle(SettingKey::new("sidetone"), "sidetone", false);
        assert_eq!(
            extra_control_id(&s),
            Some(ControlId::Setting(SettingKey::new("sidetone")))
        );
        let v = Extra::vcp(0x62, "volume", sysvane_wire::ExtraKind::Range, vec![]);
        assert_eq!(extra_control_id(&v), Some(ControlId::Vcp(0x62)));
        assert_eq!(format_int_value(50, Some("%")), "50%");
        assert_eq!(format_int_value(1600, Some("DPI")), "1600 DPI");
        assert_eq!(format_int_or_text("1000", Some("Hz")), "1000 Hz");
        assert_eq!(format_int_or_text("flat", None), "flat");
    }

    #[test]
    fn device_tree_keeps_cycles_and_three_tier_descendants() {
        use super::{DeviceNode, build_device_tree};
        use sysvane_wire::StableId;

        fn count(nodes: &[DeviceNode<'_>]) -> usize {
            nodes.iter().map(|n| 1 + count(&n.children)).sum()
        }

        let base = sysvane_wire::sample().devices[0].clone();
        let make = |id: &str, parent: Option<&str>| {
            let mut d = base.clone();
            d.id = DeviceId::Id(StableId::new(id));
            d.parent = parent.map(|p| DeviceId::Id(StableId::new(p)));
            d
        };

        // Self-cycle A -> A must stay visible.
        let a = make("dev:a", Some("dev:a"));
        let tree = build_device_tree(&[&a]);
        assert_eq!(count(&tree), 1);

        // Two-node cycle A <-> B plus a tail child C -> A must keep all three devices.
        let ca = make("dev:ca", Some("dev:cb"));
        let cb = make("dev:cb", Some("dev:ca"));
        let cc = make("dev:cc", Some("dev:ca"));
        let tree = build_device_tree(&[&ca, &cb, &cc]);
        assert_eq!(count(&tree), 3);

        // Three-tier tree: hub -> receiver -> mouse.
        let hub = make("dev:hub", None);
        let recv = make("dev:recv", Some("dev:hub"));
        let mouse = make("dev:mouse", Some("dev:recv"));
        let tree = build_device_tree(&[&hub, &recv, &mouse]);
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].device.id, hub.id);
        assert_eq!(tree[0].children.len(), 1);
        assert_eq!(tree[0].children[0].device.id, recv.id);
        assert_eq!(tree[0].children[0].children.len(), 1);
        assert_eq!(tree[0].children[0].children[0].device.id, mouse.id);
        assert_eq!(count(&tree), 3);
    }
}
