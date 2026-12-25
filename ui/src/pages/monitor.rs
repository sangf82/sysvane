//! Monitor control page matching `desktop/src/pages/Devices.tsx`.
//! Shows only controls declared by the core and preserves the display-mode trial/revert flow.
//! Sends no DDC code directly; every change goes through `Store::send`.

use super::{PageId, follow};
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{HeldSlider, Scroll, SliderSpec, error_line, muted, panel, row};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use sysvane_wire::{ControlId, ControlValue, Device, DeviceId, Extra, ExtraKind, Snapshot, TICK};

const MAX_WIDTH: f32 = 960.;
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

#[derive(Clone, PartialEq, Eq)]
struct Choice {
    value: String,
    label: SharedString,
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

fn shown_above_vcps() -> HashSet<u8> {
    MORE_PICTURE
        .iter()
        .map(|(c, _)| *c)
        .chain(MORE_COLOUR.iter().map(|(c, _)| *c))
        .collect()
}

fn selected_pos(items: &[Choice], value: &str) -> Option<IndexPath> {
    items
        .iter()
        .position(|c| c.value == value)
        .map(|row| IndexPath::default().row(row))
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

type ChoiceSelect = Entity<SelectState<Vec<Choice>>>;

struct MonitorPage {
    store: Entity<Store>,
    scroll: Scroll,
    selected: Option<u8>,
    tab: Tab,
    colour_source: Option<ColourSource>,
    scanning: bool,
    error: Option<String>,
    pending: Option<(u8, PendingOp, Instant)>,
    picked_profile: String,
    profile_input: Entity<InputState>,
    profile_select: ChoiceSelect,
    size_select: ChoiceSelect,
    rate_select: ChoiceSelect,
    turn_select: ChoiceSelect,
    preset_select: ChoiceSelect,
    extra_selects: HashMap<(u8, u8), (Vec<u16>, ChoiceSelect)>,
    sliders: HashMap<(u8, String), Entity<HeldSlider>>,
    profiles_cache: Vec<String>,
    sizes_cache: Vec<String>,
    rates_cache: Vec<String>,
    presets_cache: Vec<u16>,
    syncing: bool,
    active_idx: Option<u8>,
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
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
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

        let profile_select = cx.new(|cx| SelectState::new(Vec::<Choice>::new(), None, window, cx));
        cx.subscribe_in(
            &profile_select,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, _, _| {
                if this.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(v)) = event {
                    this.picked_profile = v.clone();
                }
            },
        )
        .detach();

        let size_select = cx.new(|cx| SelectState::new(Vec::<Choice>::new(), None, window, cx));
        cx.subscribe_in(
            &size_select,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, _, cx| {
                if this.syncing {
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
                    this.send(
                        DeviceId::Monitor(idx),
                        ControlId::DisplayMode,
                        ControlValue::Text(mode),
                        cx,
                    );
                }
            },
        )
        .detach();

        let rate_select = cx.new(|cx| SelectState::new(Vec::<Choice>::new(), None, window, cx));
        cx.subscribe_in(
            &rate_select,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, _, cx| {
                if this.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(mode)) = event
                    && let Some(idx) = this.active_idx
                {
                    this.send(
                        DeviceId::Monitor(idx),
                        ControlId::DisplayMode,
                        ControlValue::Text(mode.clone()),
                        cx,
                    );
                }
            },
        )
        .detach();

        let turn_items: Vec<Choice> = TURNS
            .iter()
            .enumerate()
            .map(|(i, label)| Choice {
                value: i.to_string(),
                label: SharedString::from(t(label)),
            })
            .collect();
        let turn_select = cx.new(|cx| SelectState::new(turn_items, None, window, cx));
        cx.subscribe_in(
            &turn_select,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, _, cx| {
                if this.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(v)) = event
                    && let Ok(n) = v.parse::<i64>()
                    && let Some(idx) = this.active_idx
                {
                    this.send(
                        DeviceId::Monitor(idx),
                        ControlId::Orientation,
                        ControlValue::Int(n),
                        cx,
                    );
                }
            },
        )
        .detach();

        let preset_select = cx.new(|cx| SelectState::new(Vec::<Choice>::new(), None, window, cx));
        cx.subscribe_in(
            &preset_select,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, _, cx| {
                if this.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(v)) = event
                    && let Ok(n) = v.parse::<i64>()
                    && let Some(idx) = this.active_idx
                {
                    this.send(
                        DeviceId::Monitor(idx),
                        ControlId::ColorPreset,
                        ControlValue::Int(n),
                        cx,
                    );
                }
            },
        )
        .detach();

        let mut page = Self {
            store: store.clone(),
            scroll: Scroll::new(cx),
            selected: None,
            tab: Tab::General,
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
            profiles_cache: Vec::new(),
            sizes_cache: Vec::new(),
            rates_cache: Vec::new(),
            presets_cache: Vec::new(),
            syncing: false,
            active_idx: None,
        };

        if let Some(snap) = store.read(cx).snap.clone() {
            page.sync_from_snapshot(&snap, window, cx);
        }

        let store_obs = store.clone();
        cx.observe_in(&store, window, move |this, _, window, cx| {
            let state = store_obs.read(cx);
            if !super::shown(state, PageId::Monitor) {
                return;
            }
            if let Some(snap) = state.snap.clone() {
                this.sync_from_snapshot(&snap, window, cx);
            }
            cx.notify();
        })
        .detach();

        follow(&store, PageId::Monitor, cx, |_, _, _| {});
        page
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
                    SliderSpec {
                        page: PageId::Monitor,
                        device: DeviceId::Monitor(idx),
                        control: id,
                        label,
                        min,
                        max,
                    },
                    move |s| find_monitor(s, idx).and_then(|d| dev_num(d, &read_id)),
                    window,
                    cx,
                )
            })
        });
    }

    fn sync_from_snapshot(&mut self, snap: &Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        let list = monitors(snap);
        let picked = self
            .selected
            .and_then(|idx| list.iter().find(|(i, _)| *i == idx).copied())
            .or_else(|| list.first().copied());
        let Some((idx, d)) = picked else {
            self.active_idx = None;
            return;
        };
        if self.active_idx != Some(idx) {
            self.active_idx = Some(idx);
            self.selected = Some(idx);
            self.colour_source = None;
            self.profiles_cache.clear();
            self.sizes_cache.clear();
            self.rates_cache.clear();
            self.presets_cache.clear();
        }

        // Clear profile pending once settled.
        if let Some((p_idx, _, at)) = self.pending
            && (p_idx != idx || d.error.is_some() || (!d.busy && at.elapsed() > PROFILE_SETTLE))
        {
            self.pending = None;
        }

        self.syncing = true;

        // Profiles.
        if d.profiles != self.profiles_cache {
            self.profiles_cache = d.profiles.clone();
            let items: Vec<Choice> = d
                .profiles
                .iter()
                .map(|p| Choice {
                    value: p.clone(),
                    label: SharedString::from(p.clone()),
                })
                .collect();
            self.profile_select
                .update(cx, |s, cx| s.set_items(items, window, cx));
        }
        let profile = if d.profiles.iter().any(|p| p == &self.picked_profile) {
            self.picked_profile.clone()
        } else {
            d.profiles.first().cloned().unwrap_or_default()
        };
        self.picked_profile = profile.clone();
        if !profile.is_empty() {
            self.profile_select.update(cx, |s, cx| {
                s.set_selected_value(&profile, window, cx);
            });
        }

        // Display modes.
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
        if sizes != self.sizes_cache {
            self.sizes_cache = sizes.clone();
            let items: Vec<Choice> = sizes
                .iter()
                .map(|s| Choice {
                    value: s.clone(),
                    label: SharedString::from(size_label(s)),
                })
                .collect();
            self.size_select
                .update(cx, |s, cx| s.set_items(items, window, cx));
        }
        if let Some(sz) = now_size {
            let sz_str = sz.to_string();
            self.size_select
                .update(cx, |s, cx| s.set_selected_value(&sz_str, window, cx));
        }

        let rates: Vec<String> = d
            .modes
            .iter()
            .filter(|m| parse_mode(m).is_some_and(|(s, _)| Some(s) == now_size))
            .cloned()
            .collect();
        if rates != self.rates_cache {
            self.rates_cache = rates.clone();
            let items: Vec<Choice> = rates
                .iter()
                .map(|m| {
                    let hz = parse_mode(m).map_or(0, |(_, hz)| hz);
                    Choice {
                        value: m.clone(),
                        label: SharedString::from(format!("{hz} Hz")),
                    }
                })
                .collect();
            self.rate_select
                .update(cx, |s, cx| s.set_items(items, window, cx));
        }
        if let Some(mode) = now_mode {
            let mode_str = mode.to_string();
            self.rate_select
                .update(cx, |s, cx| s.set_selected_value(&mode_str, window, cx));
        }

        // Orientation.
        if let Some(turn) = dev_num(d, &ControlId::Orientation) {
            let t_str = turn.to_string();
            self.turn_select
                .update(cx, |s, cx| s.set_selected_value(&t_str, window, cx));
        }

        // Colour preset.
        let current_preset =
            dev_num(d, &ControlId::ColorPreset).and_then(|v| u16::try_from(v).ok());
        let preset_values: Vec<u16> = (1..=13u16)
            .filter(|v| d.presets.is_empty() || d.presets.contains(v) || Some(*v) == current_preset)
            .collect();
        if preset_values != self.presets_cache {
            self.presets_cache = preset_values.clone();
            let items: Vec<Choice> = preset_values
                .iter()
                .map(|v| Choice {
                    value: v.to_string(),
                    label: SharedString::from(preset_label(*v)),
                })
                .collect();
            self.preset_select
                .update(cx, |s, cx| s.set_items(items, window, cx));
        }
        if let Some(p) = current_preset {
            let p_str = p.to_string();
            self.preset_select
                .update(cx, |s, cx| s.set_selected_value(&p_str, window, cx));
        }

        // Create HeldSliders ONLY for controls the core declared!
        for (id, label) in PICTURE {
            if dev_num(d, &id).is_some() {
                self.ensure_slider(idx, id, label, (0, 100), window, cx);
            }
        }
        for (id, label) in GAINS {
            if dev_num(d, &id).is_some() {
                self.ensure_slider(idx, id, label, (0, 100), window, cx);
            }
        }
        for (id, label, _) in GPU {
            if dev_num(d, &id).is_some() {
                self.ensure_slider(idx, id, label, (0, 100), window, cx);
            }
        }
        for (code, label) in MORE_PICTURE.into_iter().chain(MORE_COLOUR) {
            let id = ControlId::Vcp(code);
            if dev_num(d, &id).is_some() {
                self.ensure_slider(idx, id, label, (0, 100), window, cx);
            }
        }

        let skip = shown_above_vcps();
        for ex in &d.extras {
            if skip.contains(&ex.code) {
                continue;
            }
            let id = ControlId::Vcp(ex.code);
            let Some(cur) = dev_num(d, &id) else {
                continue;
            };
            match ex.kind {
                ExtraKind::Range => {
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
                    let key = (idx, ex.code);
                    let code = ex.code;
                    if let Some((cached, sel)) = self.extra_selects.get_mut(&key) {
                        if *cached != values {
                            *cached = values.clone();
                            sel.update(cx, |s, cx| s.set_items(items, window, cx));
                        }
                        let cur_s = cur.to_string();
                        sel.update(cx, |s, cx| s.set_selected_value(&cur_s, window, cx));
                    } else {
                        let cur_s = cur.to_string();
                        let pos = selected_pos(&items, &cur_s);
                        let sel = cx.new(|cx| SelectState::new(items, pos, window, cx));
                        cx.subscribe_in(
                            &sel,
                            window,
                            move |this, _, event: &SelectEvent<Vec<Choice>>, _, cx| {
                                if this.syncing {
                                    return;
                                }
                                if let SelectEvent::Confirm(Some(v)) = event
                                    && let Ok(n) = v.parse::<i64>()
                                {
                                    this.send(
                                        DeviceId::Monitor(idx),
                                        ControlId::Vcp(code),
                                        ControlValue::Int(n),
                                        cx,
                                    );
                                }
                            },
                        )
                        .detach();
                        self.extra_selects.insert(key, (values, sel));
                    }
                }
                ExtraKind::Toggle => {}
            }
        }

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
            ExtraKind::Range => self
                .sliders
                .get(&slider_key(idx, &id))
                .cloned()
                .map(|s| s.into_any_element()),
            ExtraKind::List => {
                let (_, sel) = self.extra_selects.get(&(idx, ex.code))?;
                let label = extra_label(&ex.label);
                Some(
                    row(
                        div().flex_none().child(label.clone()),
                        div().w(px(220.)).max_w_full().child(
                            Select::new(sel)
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
                    let model_owned = model.to_string();
                    let sub = match dev_text(d, &ControlId::DisplayMode).and_then(parse_mode) {
                        Some((sz, hz)) => format!("{} · {hz} Hz", size_label(sz)),
                        None => model_owned,
                    };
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
                            div()
                                .id(SharedString::from(format!("monitor-pick-{idx}")))
                                .role(Role::Button)
                                .aria_label(short_owned.clone())
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_2()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.selected = Some(idx);
                                    if let Some(s) = this.store.read(cx).snap.clone() {
                                        this.sync_from_snapshot(&s, window, cx);
                                    }
                                    cx.notify();
                                }))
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
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(div().size_2().rounded_full().bg(if ok {
                                                    cx.theme().primary
                                                } else {
                                                    cx.theme().muted_foreground
                                                }))
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .child(short_owned.clone()),
                                                ),
                                        )
                                        .when(!sub.is_empty(), |d| d.child(muted(sub, cx))),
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
                let skip = shown_above_vcps();
                let extras: Vec<&Extra> = d
                    .extras
                    .iter()
                    .filter(|x| !skip.contains(&x.code) && dev_num(d, &ControlId::Vcp(x.code)).is_some())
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
                        .p_4()
                        .rounded(cx.theme().radius_lg)
                        .border_2()
                        .border_color(cx.theme().warning)
                        .bg(cx.theme().sidebar)
                        .flex()
                        .flex_col()
                        .gap_3()
                        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                            if e.keystroke.key == "escape" {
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
                                    Select::new(&self.profile_select)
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
                                        Input::new(&self.profile_input).disabled(!online),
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
                        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                            if e.keystroke.key == "left" || e.keystroke.key == "right" {
                                this.tab = match this.tab {
                                    Tab::General => Tab::Advanced,
                                    Tab::Advanced => Tab::General,
                                };
                                cx.notify();
                                cx.stop_propagation();
                            }
                        }))
                        .children([(Tab::General, "General"), (Tab::Advanced, "Advanced")].map(
                            |(tab_id, label)| {
                                let btn = Button::new(SharedString::from(format!(
                                    "monitor-tab-{label}"
                                )))
                                .small()
                                .accessibility_label(t(label))
                                .label(t(label))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.tab = tab_id;
                                    cx.notify();
                                }));
                                if shown_tab == tab_id {
                                    btn.primary()
                                } else {
                                    btn.ghost()
                                }
                            },
                        ))
                });

                let picture_ids: Vec<ControlId> = PICTURE.into_iter().map(|(id, _)| id).collect();
                let gain_ids: Vec<ControlId> = GAINS.into_iter().map(|(id, _)| id).collect();
                let more_colour_ids: Vec<ControlId> =
                    MORE_COLOUR.into_iter().map(|(c, _)| ControlId::Vcp(c)).collect();
                let gpu_ids: Vec<ControlId> = GPU.into_iter().map(|(id, _, _)| id).collect();
                let more_pic_ids: Vec<ControlId> = MORE_PICTURE
                    .into_iter()
                    .map(|(c, _)| ControlId::Vcp(c))
                    .collect();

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
                                            Select::new(&self.size_select)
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
                                            Select::new(&self.rate_select)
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
                                                Select::new(&self.turn_select)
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
                                .children(self.render_sliders(idx, &picture_ids, d)),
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
                                                        let btn = Button::new(SharedString::from(
                                                            format!("monitor-colour-{label}"),
                                                        ))
                                                        .xsmall()
                                                        .accessibility_label(t(label))
                                                        .label(t(label))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.colour_source = Some(src);
                                                                cx.notify();
                                                            },
                                                        ));
                                                        if shown_source == src {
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
                                                                Select::new(&self.preset_select)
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
                                        .children(self.render_sliders(idx, &gain_ids, d))
                                        .children(self.render_sliders(idx, &more_colour_ids, d))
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
                                        .children(self.render_sliders(idx, &gpu_ids, d))
                                    }),
                            )
                        },
                    )
                    .when(shown_tab == Tab::Advanced && read && has_more_picture, |c| {
                        c.child(
                            panel("Picture extra", cx)
                                .child(row(
                                    div().font_weight(FontWeight::MEDIUM).child(t("Picture")),
                                    muted(t("Set in the monitor over DDC/CI"), cx),
                                ))
                                .children(self.render_sliders(idx, &more_pic_ids, d)),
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
