//! Monitor control page matching `desktop/src/pages/Devices.tsx`.
//! Shows only controls declared by the core and preserves the display-mode trial/revert flow.
//! Sends no DDC code directly; every change goes through `Store::send`.

use super::PageId;
use crate::i18n::{Lang, t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{
    Choice, HeldSelect, HeldSlider, Scroll, SliderSpec, error_line, labeled_panel, muted, panel,
    row, selected_aria,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use sysvane_wire::{ControlId, ControlValue, Device, DeviceId, Extra, ExtraKind, Snapshot, TICK};

const MAX_WIDTH: f32 = 960.;
const MAX_PROFILE_NAME_LEN: usize = 48;
const PROFILE_SETTLE: Duration = Duration::from_millis(TICK.as_millis() as u64 * 3 / 2);

const PICTURE: [(ControlId, &str); 2] = [
    (ControlId::Brightness, "Brightness"),
    (ControlId::Contrast, "Contrast"),
];
const GAINS: [(ControlId, &str); 3] = [
    (ControlId::RedGain, "Red gain"),
    (ControlId::GreenGain, "Green gain"),
    (ControlId::BlueGain, "Blue gain"),
];
const GPU: [(ControlId, &str, i64); 6] = [
    (ControlId::GpuBrightness, "Brightness", 50),
    (ControlId::GpuContrast, "Contrast", 50),
    (ControlId::GpuGamma, "Gamma", 50),
    (ControlId::GpuRed, "Red", 100),
    (ControlId::GpuGreen, "Green", 100),
    (ControlId::GpuBlue, "Blue", 100),
];
const MORE_PICTURE: [(u8, &str); 1] = [(0x62, "Volume")];
const MORE_COLOUR: [(u8, &str); 15] = [
    (0x6c, "Red black level"),
    (0x6e, "Green black level"),
    (0x70, "Blue black level"),
    (0x59, "Red saturation"),
    (0x5a, "Yellow saturation"),
    (0x5b, "Green saturation"),
    (0x5c, "Cyan saturation"),
    (0x5d, "Blue saturation"),
    (0x5e, "Magenta saturation"),
    (0x9b, "Red hue"),
    (0x9c, "Yellow hue"),
    (0x9d, "Green hue"),
    (0x9e, "Cyan hue"),
    (0x9f, "Blue hue"),
    (0xa0, "Magenta hue"),
];
const TURNS: [&str; 4] = [
    "Landscape",
    "Portrait",
    "Landscape (flipped)",
    "Portrait (flipped)",
];

const PICTURE_IDS: [ControlId; 2] = [ControlId::Brightness, ControlId::Contrast];
const GAIN_IDS: [ControlId; 3] = [
    ControlId::RedGain,
    ControlId::GreenGain,
    ControlId::BlueGain,
];
const GPU_IDS: [ControlId; 6] = [
    ControlId::GpuBrightness,
    ControlId::GpuContrast,
    ControlId::GpuGamma,
    ControlId::GpuRed,
    ControlId::GpuGreen,
    ControlId::GpuBlue,
];
const MORE_PICTURE_IDS: [ControlId; 1] = [ControlId::Vcp(0x62)];
const MORE_COLOUR_IDS: [ControlId; 15] = [
    ControlId::Vcp(0x6c),
    ControlId::Vcp(0x6e),
    ControlId::Vcp(0x70),
    ControlId::Vcp(0x59),
    ControlId::Vcp(0x5a),
    ControlId::Vcp(0x5b),
    ControlId::Vcp(0x5c),
    ControlId::Vcp(0x5d),
    ControlId::Vcp(0x5e),
    ControlId::Vcp(0x9b),
    ControlId::Vcp(0x9c),
    ControlId::Vcp(0x9d),
    ControlId::Vcp(0x9e),
    ControlId::Vcp(0x9f),
    ControlId::Vcp(0xa0),
];

fn is_shown_above(code: u8) -> bool {
    MORE_PICTURE.iter().any(|(c, _)| *c == code) || MORE_COLOUR.iter().any(|(c, _)| *c == code)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    General,
    Advanced,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ColourSource {
    Monitor,
    Gpu,
}

fn parse_mode(m: &str) -> Option<(&str, u32)> {
    let (size, hz) = m.split_once('@')?;
    Some((size, hz.parse().ok()?))
}

fn size_label(size: &str) -> String {
    size.replace('x', " × ")
}

fn extra_label(label: &str) -> SharedString {
    let translated = match label {
        "sharpness" => t("Sharpness"),
        "saturation" => t("Saturation"),
        "hue" => t("Hue"),
        "display_mode" => t("Picture mode"),
        "volume" => t("Volume"),
        _ => label,
    };
    SharedString::from(translated.to_string())
}

fn extra_mode_name(n: u16) -> String {
    match n {
        0 => t("Standard").into(),
        1 => t("Productivity").into(),
        2 => t("Mixed").into(),
        3 => t("Movie").into(),
        4 => t("User defined").into(),
        5 => t("Games").into(),
        6 => t("Sports").into(),
        7 => t("Professional").into(),
        0xa => t("Demonstration").into(),
        0xf0 => t("Dynamic contrast").into(),
        _ => tf("Mode {n}", &[("n", &n.to_string())]),
    }
}

fn preset_label(i: u16) -> String {
    match i {
        1 => "sRGB".into(),
        2 => t("Native").into(),
        3 => "4000K".into(),
        4 => "5000K".into(),
        5 => "6500K".into(),
        6 => "7500K".into(),
        7 => "8200K".into(),
        8 => "9300K".into(),
        9 => "10000K".into(),
        10 => "11500K".into(),
        11 => tf("User {n}", &[("n", "1")]),
        12 => tf("User {n}", &[("n", "2")]),
        13 => tf("User {n}", &[("n", "3")]),
        _ => i.to_string(),
    }
}

fn dev_num(d: &Device, id: &ControlId) -> Option<i64> {
    match d.controls.iter().find(|c| &c.id == id)?.value {
        ControlValue::Int(n) => Some(n),
        _ => None,
    }
}

fn dev_text<'a>(d: &'a Device, id: &ControlId) -> Option<&'a str> {
    match &d.controls.iter().find(|c| &c.id == id)?.value {
        ControlValue::Text(s) => Some(s.as_str()),
        _ => None,
    }
}

fn white(gains: [Option<i64>; 3], brightness: i64) -> Option<[f32; 3]> {
    let [Some(r), Some(g), Some(b)] = gains else {
        return None;
    };
    let top = r.max(g).max(b).max(1) as f32;
    let light = 0.35 + 0.65 * (brightness.clamp(0, 100) as f32 / 100.);
    Some([
        (r as f32 / top) * light,
        (g as f32 / top) * light,
        (b as f32 / top) * light,
    ])
}

fn seen_color(d: &Device) -> Option<Hsla> {
    let m = white(
        [
            dev_num(d, &ControlId::RedGain),
            dev_num(d, &ControlId::GreenGain),
            dev_num(d, &ControlId::BlueGain),
        ],
        dev_num(d, &ControlId::Brightness).unwrap_or(100),
    );
    let g = white(
        [
            dev_num(d, &ControlId::GpuRed),
            dev_num(d, &ControlId::GpuGreen),
            dev_num(d, &ControlId::GpuBlue),
        ],
        50 + dev_num(d, &ControlId::GpuBrightness).unwrap_or(50),
    );
    let rgb_f = match (m, g) {
        (Some(m), Some(g)) => [m[0] * g[0], m[1] * g[1], m[2] * g[2]],
        (Some(m), None) => m,
        (None, Some(g)) => g,
        (None, None) => return None,
    };
    let r = (rgb_f[0].clamp(0., 1.) * 255.).round() as u32;
    let g = (rgb_f[1].clamp(0., 1.) * 255.).round() as u32;
    let b = (rgb_f[2].clamp(0., 1.) * 255.).round() as u32;
    Some(rgb((r << 16) | (g << 8) | b).into())
}

fn monitors(snap: &Snapshot) -> Vec<(u8, &Device)> {
    snap.devices
        .iter()
        .filter_map(|d| match d.id {
            DeviceId::Monitor(idx) => Some((idx, d)),
            _ => None,
        })
        .collect()
}

fn find_monitor(snap: &Snapshot, idx: u8) -> Option<&Device> {
    snap.devices.iter().find(|d| d.id == DeviceId::Monitor(idx))
}

fn split_name(name: &str) -> (&str, &str) {
    if let Some((model, display)) = name.split_once(" · ") {
        (display, model)
    } else {
        (name, "")
    }
}

fn turn_choices() -> Vec<Choice> {
    TURNS
        .iter()
        .enumerate()
        .map(|(i, label)| Choice {
            value: i.to_string(),
            label: SharedString::from(t(label)),
        })
        .collect()
}

fn slider_key(idx: u8, id: &ControlId) -> (u8, String) {
    let tag = match id {
        ControlId::Vcp(c) => format!("vcp:{c}"),
        other => format!("{other:?}"),
    };
    (idx, tag)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingOp {
    ApplyProfile,
    SaveProfile,
}

enum SelectKind {
    Size(u64),
    Rate(u64),
    Turn(u64),
    Preset(u64),
    Extra(u8, u8, u64),
}

struct MonitorPage {
    store: Entity<Store>,
    scroll: Scroll,
    selected: Option<u8>,
    tab: Tab,
    tab_focus: [FocusHandle; 2],
    keep_focus: FocusHandle,
    keep_was_open: bool,
    colour_source: Option<ColourSource>,
    scanning: bool,
    error: Option<String>,
    pending: Option<(u8, PendingOp, Instant)>,
    picked_profile: String,
    profile_input: Entity<InputState>,
    profile_select: HeldSelect,
    size_select: HeldSelect,
    rate_select: HeldSelect,
    turn_select: HeldSelect,
    preset_select: HeldSelect,
    extra_selects: HashMap<(u8, u8), HeldSelect>,
    sliders: HashMap<(u8, String), Entity<HeldSlider>>,
    presets_cache: Vec<u16>,
    syncing: bool,
    active_idx: Option<u8>,
    last_lang: Lang,
}

pub fn build(store: Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| MonitorPage::new(store, window, cx)).into()
}

impl MonitorPage {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let profile_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("Save current settings as")));
        cx.subscribe_in(
            &profile_input,
            window,
            |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let cur = state.read(cx).value();
                    if cur.chars().count() > MAX_PROFILE_NAME_LEN {
                        let trimmed: String = cur.chars().take(MAX_PROFILE_NAME_LEN).collect();
                        state.update(cx, |s, cx| s.set_value(trimmed, window, cx));
                    }
                    cx.notify();
                }
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let name = this.profile_input.read(cx).value().trim().to_string();
                    if !name.is_empty()
                        && let Some(idx) = this.active_idx
                    {
                        this.run_profile(idx, PendingOp::SaveProfile, name, cx);
                    }
                }
            },
        )
        .detach();

        let profile_select = HeldSelect::new(Vec::new(), None, window, cx);
        cx.subscribe_in(
            &profile_select.state,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, _, _| {
                if this.syncing || this.profile_select.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(v)) = event {
                    this.picked_profile = v.clone();
                    this.profile_select.pick_draft(v.clone());
                }
            },
        )
        .detach();

        let size_select = HeldSelect::new(Vec::new(), None, window, cx);
        cx.subscribe_in(
            &size_select.state,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                if this.syncing || this.size_select.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(size)) = event
                    && let Some(idx) = this.active_idx
                    && let Some(snap) = this.store.read(cx).snap.clone()
                    && let Some(d) = find_monitor(&snap, idx)
                    && let Some(mode) = d
                        .modes
                        .iter()
                        .find(|m| parse_mode(m).is_some_and(|(s, _)| s == size))
                        .cloned()
                {
                    let err_at = this
                        .store
                        .read(cx)
                        .snap
                        .as_deref()
                        .and_then(|s| find_monitor(s, idx))
                        .and_then(|d| d.error.as_deref());
                    let ticket = this.size_select.pick(size.clone(), err_at);
                    this.send_select(
                        DeviceId::Monitor(idx),
                        ControlId::DisplayMode,
                        ControlValue::Text(mode),
                        SelectKind::Size(ticket),
                        window,
                        cx,
                    );
                    window.focus(&this.keep_focus, cx);
                }
            },
        )
        .detach();

        let rate_select = HeldSelect::new(Vec::new(), None, window, cx);
        cx.subscribe_in(
            &rate_select.state,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                if this.syncing || this.rate_select.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(mode)) = event
                    && let Some(idx) = this.active_idx
                {
                    let err_at = this
                        .store
                        .read(cx)
                        .snap
                        .as_deref()
                        .and_then(|s| find_monitor(s, idx))
                        .and_then(|d| d.error.as_deref());
                    let ticket = this.rate_select.pick(mode.clone(), err_at);
                    this.send_select(
                        DeviceId::Monitor(idx),
                        ControlId::DisplayMode,
                        ControlValue::Text(mode.clone()),
                        SelectKind::Rate(ticket),
                        window,
                        cx,
                    );
                    window.focus(&this.keep_focus, cx);
                }
            },
        )
        .detach();

        let turn_select = HeldSelect::new(turn_choices(), None, window, cx);
        cx.subscribe_in(
            &turn_select.state,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                if this.syncing || this.turn_select.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(v)) = event
                    && let Ok(n) = v.parse::<i64>()
                    && let Some(idx) = this.active_idx
                {
                    let err_at = this
                        .store
                        .read(cx)
                        .snap
                        .as_deref()
                        .and_then(|s| find_monitor(s, idx))
                        .and_then(|d| d.error.as_deref());
                    let ticket = this.turn_select.pick(v.clone(), err_at);
                    this.send_select(
                        DeviceId::Monitor(idx),
                        ControlId::Orientation,
                        ControlValue::Int(n),
                        SelectKind::Turn(ticket),
                        window,
                        cx,
                    );
                    window.focus(&this.keep_focus, cx);
                }
            },
        )
        .detach();

        let preset_select = HeldSelect::new(Vec::new(), None, window, cx);
        cx.subscribe_in(
            &preset_select.state,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                if this.syncing || this.preset_select.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(v)) = event
                    && let Ok(n) = v.parse::<i64>()
                    && let Some(idx) = this.active_idx
                {
                    let err_at = this
                        .store
                        .read(cx)
                        .snap
                        .as_deref()
                        .and_then(|s| find_monitor(s, idx))
                        .and_then(|d| d.error.as_deref());
                    let ticket = this.preset_select.pick(v.clone(), err_at);
                    this.send_select(
                        DeviceId::Monitor(idx),
                        ControlId::ColorPreset,
                        ControlValue::Int(n),
                        SelectKind::Preset(ticket),
                        window,
                        cx,
                    );
                }
            },
        )
        .detach();

        let last_lang = store.read(cx).lang;
        let mut page = Self {
            store: store.clone(),
            scroll: Scroll::new(cx),
            selected: None,
            tab: Tab::General,
            tab_focus: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            keep_focus: cx.focus_handle().tab_stop(true),
            keep_was_open: false,
            colour_source: None,
            scanning: false,
            error: None,
            pending: None,
            picked_profile: String::new(),
            profile_input,
            profile_select,
            size_select,
            rate_select,
            turn_select,
            preset_select,
            extra_selects: HashMap::new(),
            sliders: HashMap::new(),
            presets_cache: Vec::new(),
            syncing: false,
            active_idx: None,
            last_lang,
        };

        if let Some(snap) = store.read(cx).snap.clone() {
            let online = store.read(cx).online();
            page.sync_from_snapshot(&snap, online, window, cx);
        }

        // Single observer (no duplicate `follow`).
        let store_obs = store.clone();
        cx.observe_in(&store, window, move |this, _, window, cx| {
            let state = store_obs.read(cx);
            let shown = super::shown(state, PageId::Monitor);
            if !shown {
                this.keep_was_open = false;
                if !state.online()
                    && let Some(snap) = state.snap.clone()
                {
                    this.sync_from_snapshot(&snap, false, window, cx);
                }
                return;
            }
            let online = state.online();
            let lang = state.lang;
            let snap = state.snap.clone();
            if lang != this.last_lang {
                this.last_lang = lang;
                this.profile_input.update(cx, |s, cx| {
                    s.set_placeholder(t("Save current settings as"), window, cx);
                });
            }
            if let Some(snap) = snap {
                this.sync_from_snapshot(&snap, online, window, cx);
            }
            cx.notify();
        })
        .detach();

        page
    }

    fn send_select(
        &mut self,
        device: DeviceId,
        control_id: ControlId,
        value: ControlValue,
        kind: SelectKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let reply = self.store.read(cx).send(device, control_id, value);
        cx.spawn_in(window, async move |this, cx| {
            let res = reply.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let ok = res.is_ok();
                match kind {
                    SelectKind::Size(tk) => this.size_select.answered(tk, ok, window, cx),
                    SelectKind::Rate(tk) => this.rate_select.answered(tk, ok, window, cx),
                    SelectKind::Turn(tk) => this.turn_select.answered(tk, ok, window, cx),
                    SelectKind::Preset(tk) => this.preset_select.answered(tk, ok, window, cx),
                    SelectKind::Extra(idx, code, tk) => {
                        if let Some(sel) = this.extra_selects.get_mut(&(idx, code)) {
                            sel.answered(tk, ok, window, cx);
                        }
                    }
                }
                if let Err(e) = res {
                    this.error = Some(e);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ensure_slider(
        &mut self,
        idx: u8,
        id: ControlId,
        label: &'static str,
        range: (i64, i64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (min, max) = range;
        let key = slider_key(idx, &id);
        self.sliders.entry(key).or_insert_with(|| {
            let store = self.store.clone();
            let read_id = id.clone();
            cx.new(|cx| {
                HeldSlider::new(
                    store,
                    SliderSpec::new(PageId::Monitor, DeviceId::Monitor(idx), id, label, min, max),
                    move |s| find_monitor(s, idx).and_then(|d| dev_num(d, &read_id)),
                    window,
                    cx,
                )
            })
        });
    }

    fn sync_from_snapshot(
        &mut self,
        snap: &Snapshot,
        online: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let list = monitors(snap);
        let live_idxs: Vec<u8> = list.iter().map(|(i, _)| *i).collect();
        self.sliders.retain(|(i, _), _| live_idxs.contains(i));
        self.extra_selects.retain(|(i, _), _| live_idxs.contains(i));

        let picked = self
            .selected
            .and_then(|idx| list.iter().find(|(i, _)| *i == idx).copied())
            .or_else(|| list.first().copied());
        let Some((idx, d)) = picked else {
            self.active_idx = None;
            self.keep_was_open = false;
            return;
        };
        if self.active_idx != Some(idx) {
            self.active_idx = Some(idx);
            self.selected = Some(idx);
            self.colour_source = None;
            self.presets_cache.clear();
            // Cancel any hold carried over from the previously selected monitor.
            self.profile_select.cancel(window, cx);
            self.size_select.cancel(window, cx);
            self.rate_select.cancel(window, cx);
            self.turn_select.cancel(window, cx);
            self.preset_select.cancel(window, cx);
            self.keep_was_open = false;
        }
        let dev_err = d.error.as_deref();

        // Move keyboard focus into the KeepDisplayMode alert banner as soon as it opens so Escape reverts immediately.
        let keep_open = dev_num(d, &ControlId::KeepDisplayMode).is_some();
        if keep_open && !self.keep_was_open {
            window.focus(&self.keep_focus, cx);
        }
        self.keep_was_open = keep_open;

        // Clear profile pending once settled.
        if let Some((p_idx, _, at)) = self.pending
            && (p_idx != idx || d.error.is_some() || (!d.busy && at.elapsed() > PROFILE_SETTLE))
        {
            self.pending = None;
        }

        self.syncing = true;

        // Profiles via shared HeldSelect.
        let profile_items: Vec<Choice> = d
            .profiles
            .iter()
            .map(|p| Choice {
                value: p.clone(),
                label: SharedString::from(p.clone()),
            })
            .collect();
        let profile = if d.profiles.iter().any(|p| p == &self.picked_profile) {
            self.picked_profile.clone()
        } else {
            d.profiles.first().cloned().unwrap_or_default()
        };
        self.picked_profile = profile.clone();
        self.profile_select.sync(
            profile_items,
            (!profile.is_empty()).then_some(profile.as_str()),
            dev_err,
            online,
            window,
            cx,
        );

        // Display modes via shared HeldSelect.
        let now_mode = dev_text(d, &ControlId::DisplayMode);
        let now_size = now_mode.and_then(parse_mode).map(|(s, _)| s);
        let mut sizes = Vec::new();
        for m in &d.modes {
            if let Some((s, _)) = parse_mode(m)
                && !sizes.iter().any(|x: &String| x == s)
            {
                sizes.push(s.to_string());
            }
        }
        let size_items: Vec<Choice> = sizes
            .iter()
            .map(|s| Choice {
                value: s.clone(),
                label: SharedString::from(size_label(s)),
            })
            .collect();
        self.size_select
            .sync(size_items, now_size, dev_err, online, window, cx);

        let rate_items: Vec<Choice> = d
            .modes
            .iter()
            .filter(|m| parse_mode(m).is_some_and(|(s, _)| Some(s) == now_size))
            .map(|m| {
                let hz = parse_mode(m).map_or(0, |(_, hz)| hz);
                Choice {
                    value: m.clone(),
                    label: SharedString::from(format!("{hz} Hz")),
                }
            })
            .collect();
        self.rate_select
            .sync(rate_items, now_mode, dev_err, online, window, cx);

        // Orientation (rebuilt automatically when language changes).
        let turn_str = dev_num(d, &ControlId::Orientation).map(|v| v.to_string());
        self.turn_select.sync(
            turn_choices(),
            turn_str.as_deref(),
            dev_err,
            online,
            window,
            cx,
        );

        // Colour preset.
        let current_preset =
            dev_num(d, &ControlId::ColorPreset).and_then(|v| u16::try_from(v).ok());
        let preset_values: Vec<u16> = (1..=13u16)
            .filter(|v| d.presets.is_empty() || d.presets.contains(v) || Some(*v) == current_preset)
            .collect();
        self.presets_cache = preset_values.clone();
        let preset_items: Vec<Choice> = preset_values
            .iter()
            .map(|v| Choice {
                value: v.to_string(),
                label: SharedString::from(preset_label(*v)),
            })
            .collect();
        let preset_str = current_preset.map(|p| p.to_string());
        self.preset_select.sync(
            preset_items,
            preset_str.as_deref(),
            dev_err,
            online,
            window,
            cx,
        );

        // Create HeldSliders ONLY for controls the core declared, and retain only live ones.
        let mut live_slider_keys = Vec::new();
        for (id, label) in PICTURE {
            if dev_num(d, &id).is_some() {
                live_slider_keys.push(slider_key(idx, &id));
                self.ensure_slider(idx, id, label, (0, 100), window, cx);
            }
        }
        for (id, label) in GAINS {
            if dev_num(d, &id).is_some() {
                live_slider_keys.push(slider_key(idx, &id));
                self.ensure_slider(idx, id, label, (0, 100), window, cx);
            }
        }
        for (id, label, _) in GPU {
            if dev_num(d, &id).is_some() {
                live_slider_keys.push(slider_key(idx, &id));
                self.ensure_slider(idx, id, label, (0, 100), window, cx);
            }
        }
        for (code, label) in MORE_PICTURE.into_iter().chain(MORE_COLOUR) {
            let id = ControlId::Vcp(code);
            if dev_num(d, &id).is_some() {
                live_slider_keys.push(slider_key(idx, &id));
                self.ensure_slider(idx, id, label, (0, 100), window, cx);
            }
        }

        let mut live_extra_keys = Vec::new();
        for ex in &d.extras {
            if is_shown_above(ex.code) {
                continue;
            }
            let id = ControlId::Vcp(ex.code);
            let Some(cur) = dev_num(d, &id) else {
                continue;
            };
            match ex.kind {
                ExtraKind::Range => {
                    live_slider_keys.push(slider_key(idx, &id));
                    let min = ex.min.unwrap_or(0);
                    let max = ex.max.unwrap_or(100);
                    let label: &'static str = match ex.label.as_str() {
                        "sharpness" => "Sharpness",
                        "saturation" => "Saturation",
                        "hue" => "Hue",
                        "volume" => "Volume",
                        _ => "Level",
                    };
                    self.ensure_slider(idx, id, label, (min, max), window, cx);
                }
                ExtraKind::List => {
                    let key = (idx, ex.code);
                    live_extra_keys.push(key);
                    let mut values = ex.values.clone();
                    let cur_u16 = u16::try_from(cur).ok();
                    if let Some(c) = cur_u16
                        && !values.contains(&c)
                    {
                        values.push(c);
                    }
                    let items: Vec<Choice> = values
                        .iter()
                        .map(|&v| Choice {
                            value: v.to_string(),
                            label: SharedString::from(if ex.label == "display_mode" {
                                extra_mode_name(v)
                            } else {
                                v.to_string()
                            }),
                        })
                        .collect();
                    let cur_s = cur.to_string();
                    let code = ex.code;
                    if let Some(sel) = self.extra_selects.get_mut(&key) {
                        sel.sync(items, Some(&cur_s), dev_err, online, window, cx);
                    } else {
                        let sel = HeldSelect::new(items, Some(&cur_s), window, cx);
                        cx.subscribe_in(
                            &sel.state,
                            window,
                            move |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                                if this.syncing {
                                    return;
                                }
                                let is_syncing = this
                                    .extra_selects
                                    .get(&(idx, code))
                                    .is_some_and(|s| s.syncing);
                                if is_syncing {
                                    return;
                                }
                                if let SelectEvent::Confirm(Some(v)) = event
                                    && let Ok(n) = v.parse::<i64>()
                                {
                                    let err_at = this
                                        .store
                                        .read(cx)
                                        .snap
                                        .as_deref()
                                        .and_then(|s| find_monitor(s, idx))
                                        .and_then(|d| d.error.as_deref());
                                    let ticket = this
                                        .extra_selects
                                        .get_mut(&(idx, code))
                                        .map_or(0, |s| s.pick(v.clone(), err_at));
                                    this.send_select(
                                        DeviceId::Monitor(idx),
                                        ControlId::Vcp(code),
                                        ControlValue::Int(n),
                                        SelectKind::Extra(idx, code, ticket),
                                        window,
                                        cx,
                                    );
                                }
                            },
                        )
                        .detach();
                        self.extra_selects.insert(key, sel);
                    }
                }
                ExtraKind::Toggle => {}
            }
        }
        self.sliders.retain(|(i, k), _| {
            *i != idx || live_slider_keys.iter().any(|(li, lk)| li == i && lk == k)
        });
        self.extra_selects
            .retain(|k, _| k.0 != idx || live_extra_keys.contains(k));

        self.syncing = false;
    }

    fn send(
        &mut self,
        device: DeviceId,
        control_id: ControlId,
        value: ControlValue,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let reply = self.store.read(cx).send(device, control_id, value);
        cx.spawn(async move |this, cx| {
            if let Err(e) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(e);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        self.scanning = true;
        self.send(
            DeviceId::Core,
            ControlId::Scan,
            ControlValue::Bool(true),
            cx,
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| {
                this.scanning = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn run_profile(&mut self, idx: u8, op: PendingOp, name: String, cx: &mut Context<Self>) {
        self.error = None;
        self.pending = Some((idx, op, Instant::now()));
        let control_id = match op {
            PendingOp::ApplyProfile => ControlId::Profile,
            PendingOp::SaveProfile => ControlId::SaveProfile,
        };
        let reply =
            self.store
                .read(cx)
                .send(DeviceId::Monitor(idx), control_id, ControlValue::Text(name));
        cx.spawn(async move |this, cx| {
            if let Err(e) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(e);
                    this.pending = None;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn render_sliders(&self, idx: u8, ids: &[ControlId], d: &Device) -> Vec<Entity<HeldSlider>> {
        ids.iter()
            .filter(|id| dev_num(d, id).is_some())
            .filter_map(|id| self.sliders.get(&slider_key(idx, id)).cloned())
            .collect()
    }

    fn render_extra_row(
        &self,
        idx: u8,
        ex: &Extra,
        d: &Device,
        online: bool,
        cx: &App,
    ) -> Option<AnyElement> {
        let id = ControlId::Vcp(ex.code);
        let cur = dev_num(d, &id)?;
        match ex.kind {
            ExtraKind::Range => self.sliders.get(&slider_key(idx, &id)).cloned().map(|s| {
                let known = matches!(
                    ex.label.as_str(),
                    "sharpness" | "saturation" | "hue" | "volume"
                );
                if known {
                    s.into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(muted(ex.label.clone(), cx))
                        .child(s)
                        .into_any_element()
                }
            }),
            ExtraKind::List => {
                let sel = self.extra_selects.get(&(idx, ex.code))?;
                let label = extra_label(&ex.label);
                Some(
                    row(
                        div().flex_none().child(label.clone()),
                        div().w(px(220.)).max_w_full().child(
                            Select::new(&sel.state)
                                .accessibility_label(label)
                                .disabled(!online),
                        ),
                    )
                    .flex_wrap()
                    .into_any_element(),
                )
            }
            ExtraKind::Toggle => Some(
                row(
                    extra_label(&ex.label),
                    muted(if cur != 0 { t("On") } else { t("Off") }, cx),
                )
                .into_any_element(),
            ),
        }
    }
}

impl Render for MonitorPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let online = store.online();
        let Some(snap) = store.snap.clone() else {
            return div().into_any_element();
        };
        let list = monitors(&snap);
        let current = self
            .active_idx
            .and_then(|idx| list.iter().find(|(i, _)| *i == idx).copied())
            .or_else(|| list.first().copied());

        let scan_btn = Button::new("monitor-scan")
            .disabled(!online || self.scanning)
            .accessibility_label(if self.scanning {
                t("Scanning…")
            } else {
                t("Scan")
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(self.scanning, |d| d.child(Spinner::new().xsmall()))
                    .child(if self.scanning {
                        t("Scanning…")
                    } else {
                        t("Scan")
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| this.scan(cx)));

        let header = row(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .id("title")
                        .role(Role::Heading)
                        .aria_label(t("Monitor"))
                        .text_2xl()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("Monitor")),
                )
                .child(muted(
                    t("Changes go straight to the monitor and stay there. SysVane never switches the input, turns a monitor off or resets it."),
                    cx,
                )),
            scan_btn,
        )
        .flex_wrap();

        // Monitor picker strip when > 1 monitor exists.
        let picker = (list.len() > 1).then(|| {
            div()
                .id("monitor-picker")
                .role(Role::Group)
                .aria_label(t("Display"))
                .flex()
                .flex_wrap()
                .gap_2()
                .children(list.iter().map(|&(idx, d)| {
                    let active = current.is_some_and(|(c_idx, _)| c_idx == idx);
                    let (short, model) = split_name(&d.name);
                    let ok = d.error.is_none() && !d.controls.is_empty();
                    let swatch = seen_color(d).unwrap_or(cx.theme().muted);
                    let short_owned = short.to_string();
                    let mode_part = dev_text(d, &ControlId::DisplayMode)
                        .and_then(parse_mode)
                        .map(|(sz, hz)| format!("{} · {hz} Hz", size_label(sz)));
                    let status_part = if d.error.is_some() {
                        Some(t("Not answering").to_string())
                    } else if d.controls.is_empty() {
                        Some(t("Reading the monitor…").to_string())
                    } else {
                        let b = dev_num(d, &ControlId::Brightness)
                            .map(|v| format!("{} {v}", t("Brightness")));
                        let c = dev_num(d, &ControlId::Contrast)
                            .map(|v| format!("{} {v}", t("Contrast")));
                        let parts: Vec<String> = [b, c].into_iter().flatten().collect();
                        (!parts.is_empty()).then(|| parts.join(" · "))
                    };
                    let sub_parts: Vec<&str> =
                        [(!model.is_empty()).then_some(model), mode_part.as_deref()]
                            .into_iter()
                            .flatten()
                            .collect();
                    let sub = sub_parts.join(" · ");
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .rounded(cx.theme().radius_lg)
                        .border_1()
                        .border_color(if active {
                            cx.theme().primary
                        } else {
                            cx.theme().border
                        })
                        .bg(if active {
                            cx.theme().secondary_active
                        } else {
                            cx.theme().background
                        })
                        .child(
                            Button::new(SharedString::from(format!("monitor-pick-{idx}")))
                                .ghost()
                                .h_auto()
                                .py_1p5()
                                .px_2()
                                .selected(active)
                                .accessibility_label(selected_aria(&short_owned, active))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.selected = Some(idx);
                                    if let Some(s) = this.store.read(cx).snap.clone() {
                                        let on = this.store.read(cx).online();
                                        this.sync_from_snapshot(&s, on, window, cx);
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .size_5()
                                                .rounded(cx.theme().radius)
                                                .border_1()
                                                .border_color(strong_border(cx))
                                                .bg(swatch),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .items_start()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(div().size_2().rounded_full().bg(
                                                            if ok {
                                                                cx.theme().primary
                                                            } else {
                                                                cx.theme().muted_foreground
                                                            },
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .child(short_owned.clone()),
                                                        ),
                                                )
                                                .when(!sub.is_empty(), |d| d.child(muted(sub, cx)))
                                                .when_some(status_part, |d, st| {
                                                    d.child(muted(st, cx))
                                                }),
                                        ),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("monitor-identify-{idx}")))
                                .ghost()
                                .xsmall()
                                .disabled(!online)
                                .accessibility_label(tf(
                                    "Identify {name}",
                                    &[("name", &short_owned)],
                                ))
                                .label(t("Identify"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.send(
                                        DeviceId::Monitor(idx),
                                        ControlId::Identify,
                                        ControlValue::Bool(true),
                                        cx,
                                    );
                                })),
                        )
                }))
        });

        let body: AnyElement = match current {
            None => panel(t("Monitor"), cx)
                .child(muted(
                    t("No monitor answers over DDC/CI. Turn on DDC/CI in the monitor's own menu, then press Scan."),
                    cx,
                ))
                .into_any_element(),
            Some((idx, d)) => {
                let read = !d.controls.is_empty();
                let preset = dev_num(d, &ControlId::ColorPreset).and_then(|v| u16::try_from(v).ok());
                let turn = dev_num(d, &ControlId::Orientation);
                let left = dev_num(d, &ControlId::KeepDisplayMode);
                let now_mode = dev_text(d, &ControlId::DisplayMode);
                let has_display = now_mode.is_some() && !d.modes.is_empty();
                let has_picture = PICTURE.iter().any(|(id, _)| dev_num(d, id).is_some());
                let ddc_colour =
                    preset.is_some() || GAINS.iter().any(|(id, _)| dev_num(d, id).is_some());
                let gpu_colour = dev_num(d, &ControlId::GpuGamma).is_some();
                let gpu_changed = gpu_colour
                    && GPU
                        .iter()
                        .any(|(id, _, neutral)| dev_num(d, id) != Some(*neutral));
                let shown_source = self.colour_source.unwrap_or({
                    if !ddc_colour || gpu_changed {
                        ColourSource::Gpu
                    } else {
                        ColourSource::Monitor
                    }
                });
                let extras: Vec<&Extra> = d
                    .extras
                    .iter()
                    .filter(|x| {
                        !is_shown_above(x.code) && dev_num(d, &ControlId::Vcp(x.code)).is_some()
                    })
                    .collect();
                let has_more_picture = MORE_PICTURE
                    .iter()
                    .any(|(c, _)| dev_num(d, &ControlId::Vcp(*c)).is_some());
                let has_advanced = ddc_colour || gpu_colour || has_more_picture || !extras.is_empty();
                let shown_tab = if has_advanced { self.tab } else { Tab::General };

                let why = self.error.clone().or_else(|| d.error.clone());
                let (short, _) = split_name(&d.name);
                let short_owned = short.to_string();

                let keep_banner = left.map(|secs| {
                    div()
                        .id("monitor-keep-mode")
                        .role(Role::AlertDialog)
                        .aria_label(t("Keep these display settings?"))
                        .track_focus(&self.keep_focus)
                        .p_4()
                        .rounded(cx.theme().radius_lg)
                        .border_2()
                        .border_color(cx.theme().warning)
                        .bg(cx.theme().sidebar)
                        .flex()
                        .flex_col()
                        .gap_3()
                        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                            if e.keystroke.key == "escape" && this.store.read(cx).online() {
                                this.send(
                                    DeviceId::Monitor(idx),
                                    ControlId::KeepDisplayMode,
                                    ControlValue::Bool(false),
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t("Keep these display settings?")),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(tf(
                                    "The display goes back to the previous settings in {n} s.",
                                    &[("n", &secs.to_string())],
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    Button::new("monitor-keep-yes")
                                        .primary()
                                        .disabled(!online)
                                        .accessibility_label(t("Keep changes"))
                                        .label(t("Keep changes"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.send(
                                                DeviceId::Monitor(idx),
                                                ControlId::KeepDisplayMode,
                                                ControlValue::Bool(true),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("monitor-keep-no")
                                        .disabled(!online)
                                        .accessibility_label(t("Revert"))
                                        .label(t("Revert"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.send(
                                                DeviceId::Monitor(idx),
                                                ControlId::KeepDisplayMode,
                                                ControlValue::Bool(false),
                                                cx,
                                            );
                                        })),
                                ),
                        )
                });

                let pending_op = self
                    .pending
                    .filter(|(p_idx, _, _)| *p_idx == idx)
                    .map(|(_, op, _)| op);
                let profile_name_empty = self.profile_input.read(cx).value().trim().is_empty();
                let picked_profile = self.picked_profile.clone();

                let profiles_panel = (read && !d.profiles.is_empty()).then(|| {
                    let applying = pending_op == Some(PendingOp::ApplyProfile);
                    let saving = pending_op == Some(PendingOp::SaveProfile);
                    panel(t("Profiles"), cx)
                        .child(row(
                            div().font_weight(FontWeight::MEDIUM).child(t("Profiles")),
                            muted(t("Monitor settings only"), cx),
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(div().w(px(220.)).max_w_full().child(
                                    Select::new(&self.profile_select.state)
                                        .accessibility_label(t("Profile"))
                                        .disabled(!online),
                                ))
                                .child(
                                    Button::new("monitor-apply-profile")
                                        .disabled(!online || pending_op.is_some())
                                        .accessibility_label(if applying {
                                            t("Applying…")
                                        } else {
                                            t("Apply")
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .when(applying, |d| {
                                                    d.child(Spinner::new().xsmall())
                                                })
                                                .child(if applying {
                                                    t("Applying…")
                                                } else {
                                                    t("Apply")
                                                }),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !picked_profile.is_empty() {
                                                this.run_profile(
                                                    idx,
                                                    PendingOp::ApplyProfile,
                                                    picked_profile.clone(),
                                                    cx,
                                                );
                                            }
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div().w(px(220.)).max_w_full().child(
                                        Input::new(&self.profile_input)
                                            .aria_label(t("Profile name"))
                                            .disabled(!online),
                                    ),
                                )
                                .child(
                                    Button::new("monitor-save-profile")
                                        .disabled(
                                            !online || pending_op.is_some() || profile_name_empty,
                                        )
                                        .accessibility_label(if saving {
                                            t("Saving…")
                                        } else {
                                            t("Save")
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .when(saving, |d| {
                                                    d.child(Spinner::new().xsmall())
                                                })
                                                .child(if saving {
                                                    t("Saving…")
                                                } else {
                                                    t("Save")
                                                }),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let name = this
                                                .profile_input
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_string();
                                            if !name.is_empty() {
                                                this.run_profile(
                                                    idx,
                                                    PendingOp::SaveProfile,
                                                    name,
                                                    cx,
                                                );
                                            }
                                        })),
                                ),
                        )
                });

                let tab_bar = (read && has_advanced).then(|| {
                    div()
                        .id("monitor-tabs")
                        .role(Role::TabList)
                        .aria_label(t("Monitor settings"))
                        .flex()
                        .gap_1()
                        .p_1()
                        .rounded(cx.theme().radius)
                        .bg(cx.theme().muted)
                        .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                            if e.keystroke.key == "left" || e.keystroke.key == "right" {
                                let (next, fi) = match this.tab {
                                    Tab::General => (Tab::Advanced, 1),
                                    Tab::Advanced => (Tab::General, 0),
                                };
                                this.tab = next;
                                window.focus(&this.tab_focus[fi], cx);
                                cx.notify();
                                cx.stop_propagation();
                            }
                        }))
                        .children(
                            [(Tab::General, "General"), (Tab::Advanced, "Advanced")]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (tab_id, label))| {
                                    let active = shown_tab == tab_id;
                                    let focus = self.tab_focus[i].clone();
                                    let btn = Button::new(SharedString::from(format!(
                                        "monitor-tab-{label}"
                                    )))
                                    .small()
                                    .role(Role::Tab)
                                    .track_focus(&self.tab_focus[i])
                                    .tab_stop(active)
                                    .selected(active)
                                    .accessibility_label(selected_aria(t(label), active))
                                    .label(t(label))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        window.focus(&focus, cx);
                                        this.tab = tab_id;
                                        cx.notify();
                                    }));
                                    if active { btn.primary() } else { btn.ghost() }
                                }),
                        )
                });

                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when(list.len() == 1, |c| {
                        c.child(row(
                            div().font_weight(FontWeight::MEDIUM).child(d.name.clone()),
                            Button::new("monitor-identify-single")
                                .ghost()
                                .xsmall()
                                .disabled(!online)
                                .accessibility_label(tf("Identify {name}", &[("name", &short_owned)]))
                                .label(t("Identify"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.send(
                                        DeviceId::Monitor(idx),
                                        ControlId::Identify,
                                        ControlValue::Bool(true),
                                        cx,
                                    );
                                })),
                        ))
                    })
                    .children(keep_banner)
                    .when(!read && d.error.is_none(), |c| {
                        c.child(muted(t("Reading the monitor…"), cx))
                    })
                    .children(profiles_panel)
                    .children(tab_bar)
                    .when(shown_tab == Tab::General && read && has_display, |c| {
                        c.child(
                            panel(t("Display"), cx)
                                .child(row(
                                    div().font_weight(FontWeight::MEDIUM).child(t("Display")),
                                    muted(t("Set by Windows"), cx),
                                ))
                                .child(
                                    row(
                                        div().flex_none().child(t("Resolution")),
                                        div().w(px(220.)).max_w_full().child(
                                            Select::new(&self.size_select.state)
                                                .accessibility_label(t("Resolution"))
                                                .disabled(!online),
                                        ),
                                    )
                                    .flex_wrap(),
                                )
                                .child(
                                    row(
                                        div().flex_none().child(t("Refresh rate")),
                                        div().w(px(220.)).max_w_full().child(
                                            Select::new(&self.rate_select.state)
                                                .accessibility_label(t("Refresh rate"))
                                                .disabled(!online),
                                        ),
                                    )
                                    .flex_wrap(),
                                )
                                .when(turn.is_some(), |p| {
                                    p.child(
                                        row(
                                            div().flex_none().child(t("Orientation")),
                                            div().w(px(220.)).max_w_full().child(
                                                Select::new(&self.turn_select.state)
                                                    .accessibility_label(t("Orientation"))
                                                    .disabled(!online),
                                            ),
                                        )
                                        .flex_wrap(),
                                    )
                                }),
                        )
                    })
                    .when(shown_tab == Tab::General && read && has_picture, |c| {
                        c.child(
                            panel(t("Picture"), cx)
                                .child(row(
                                    div().font_weight(FontWeight::MEDIUM).child(t("Picture")),
                                    muted(t("Set in the monitor over DDC/CI"), cx),
                                ))
                                .children(self.render_sliders(idx, &PICTURE_IDS, d)),
                        )
                    })
                    .when(
                        shown_tab == Tab::Advanced && read && (ddc_colour || gpu_colour),
                        |c| {
                            c.child(
                                panel(t("Colour"), cx)
                                    .child(
                                        row(
                                            div()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(t("Colour")),
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .when(ddc_colour && gpu_colour, |r| {
                                                    r.children([
                                                        (ColourSource::Monitor, "Monitor (DDC)"),
                                                        (ColourSource::Gpu, "Graphics card"),
                                                    ]
                                                    .map(|(src, label)| {
                                                        let active = shown_source == src;
                                                        let btn = Button::new(SharedString::from(
                                                            format!("monitor-colour-{label}"),
                                                        ))
                                                        .xsmall()
                                                        .selected(active)
                                                        .accessibility_label(selected_aria(
                                                            t(label),
                                                            active,
                                                        ))
                                                        .label(t(label))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.colour_source = Some(src);
                                                                cx.notify();
                                                            },
                                                        ));
                                                        if active {
                                                            btn.primary()
                                                        } else {
                                                            btn.ghost()
                                                        }
                                                    }))
                                                })
                                                .when(shown_source == ColourSource::Gpu, |r| {
                                                    r.child(
                                                        Button::new("monitor-gpu-reset")
                                                            .xsmall()
                                                            .disabled(!online || !gpu_changed)
                                                            .accessibility_label(t("Reset"))
                                                            .label(t("Reset"))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.send(
                                                                        DeviceId::Monitor(idx),
                                                                        ControlId::GpuReset,
                                                                        ControlValue::Bool(true),
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                }),
                                        )
                                        .flex_wrap(),
                                    )
                                    .when(shown_source == ColourSource::Monitor, |p| {
                                        p.child(muted(
                                            t("Kept in the monitor over DDC/CI; profiles save these"),
                                            cx,
                                        ))
                                        .when_some(preset, |p, cur_p| {
                                            p.child(
                                                row(
                                                    div().flex_none().child(t("Colour preset")),
                                                    if self.presets_cache.len() > 1 {
                                                        div()
                                                            .w(px(200.))
                                                            .max_w_full()
                                                            .child(
                                                                Select::new(&self.preset_select.state)
                                                                    .accessibility_label(t(
                                                                        "Colour preset",
                                                                    ))
                                                                    .disabled(!online),
                                                            )
                                                            .into_any_element()
                                                    } else {
                                                        div()
                                                            .text_sm()
                                                            .child(preset_label(cur_p))
                                                            .into_any_element()
                                                    },
                                                )
                                                .flex_wrap(),
                                            )
                                        })
                                        .children(self.render_sliders(idx, &GAIN_IDS, d))
                                        .children(self.render_sliders(idx, &MORE_COLOUR_IDS, d))
                                        .when(gpu_changed, |p| {
                                            p.child(muted(
                                                t("Graphics card colour is also changed and shows on top of this"),
                                                cx,
                                            ))
                                        })
                                    })
                                    .when(shown_source == ColourSource::Gpu, |p| {
                                        p.child(muted(
                                            t("Applied by the graphics card on top of the monitor's own colour; works on any monitor. Leave colour at default in the GPU control panel, or the two will undo each other."),
                                            cx,
                                        ))
                                        .children(self.render_sliders(idx, &GPU_IDS, d))
                                    }),
                            )
                        },
                    )
                    .when(shown_tab == Tab::Advanced && read && has_more_picture, |c| {
                        c.child(
                            labeled_panel("picture-extra", t("Picture"), cx)
                                .child(row(
                                    div().font_weight(FontWeight::MEDIUM).child(t("Picture")),
                                    muted(t("Set in the monitor over DDC/CI"), cx),
                                ))
                                .children(self.render_sliders(idx, &MORE_PICTURE_IDS, d)),
                        )
                    })
                    .when(shown_tab == Tab::Advanced && read && !extras.is_empty(), |c| {
                        c.child(
                            panel(t("More controls"), cx)
                                .child(row(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(t("More controls")),
                                    muted(t("Set in the monitor over DDC/CI"), cx),
                                ))
                                .children(
                                    extras
                                        .iter()
                                        .filter_map(|ex| self.render_extra_row(idx, ex, d, online, cx)),
                                ),
                        )
                    })
                    .children(why.map(|w| {
                        error_line(
                            "monitor-error",
                            tf("Could not change this: {why}", &[("why", &w)]),
                            cx,
                        )
                    }))
                    .into_any_element()
            }
        };

        let page = div()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .w_full()
            .max_w(px(MAX_WIDTH))
            .mx_auto()
            .child(header)
            .children(picker)
            .child(body);

        self.scroll.area(t("Monitor"), page).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{parse_mode, size_label, split_name, white};

    #[test]
    fn parses_display_modes_and_names() {
        assert_eq!(parse_mode("2560x1440@165"), Some(("2560x1440", 165)));
        assert_eq!(parse_mode("invalid"), None);
        assert_eq!(size_label("2560x1440"), "2560 × 1440");
        assert_eq!(split_name("AL258Q · Display 2"), ("Display 2", "AL258Q"));
        assert_eq!(split_name("AL258Q"), ("AL258Q", ""));
    }

    #[test]
    fn computes_white_point_only_when_all_gains_are_known() {
        assert!(white([Some(100), None, Some(100)], 80).is_none());
        let w = white([Some(100), Some(50), Some(50)], 100).unwrap();
        assert!((w[0] - 1.0).abs() < 1e-4);
        assert!((w[1] - 0.5).abs() < 1e-4);
    }
}
