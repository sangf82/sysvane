//! Same content as `desktop/src/components/Rgb.tsx`.

use super::PageId;
use crate::i18n::{Lang, t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{
    Choice, HeldSelect, HeldToggle, Scroll, control, error_line, labeled_panel, muted, panel, row,
    selected_aria,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use sysvane_wire::{ControlId, ControlValue, Device, DeviceId, RgbDevice, Snapshot};

const MAX_WIDTH: f32 = 960.;
const PRESETS: [&str; 6] = ["3ECF8E", "FFFFFF", "FFB347", "38BDF8", "EF4444", "A855F7"];
const FALLBACK_MODES: [&str; 4] = ["Static", "Off", "Breathing", "Direct"];
const MODES: [(&str, &str); 6] = [
    ("static", "Static"),
    ("off", "Off"),
    ("breathing", "Breathing"),
    ("rainbow", "Rainbow"),
    ("direct", "Direct"),
    ("spectrum cycle", "Spectrum Cycle"),
];
// Modes where OpenRGB ignores `--color` (keep in sync with `is_colorless_mode` in core/src/modules/rgb/backend.rs).
const COLORLESS_MODES: [&str; 14] = [
    "off",
    "autonomous",
    "rainbow",
    "rainbow wave",
    "spectrum cycle",
    "spectrum cycle breathing",
    "spectrum cycle chase fade",
    "spectrum cycle chase",
    "spectrum cycle wave",
    "chase rainbow pulse",
    "random flicker",
    "gentle transition",
    "wave propagation",
    "color cycle",
];
const BUSY_FALLBACK: Duration = Duration::from_millis(2200);
const NOTICE_TTL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scope {
    All,
    PerDevice,
    Profile,
}

impl Scope {
    fn from_str(s: &str) -> Self {
        match s {
            "per_device" => Self::PerDevice,
            "profile" => Self::Profile,
            _ => Self::All,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::PerDevice => "per_device",
            Self::Profile => "profile",
        }
    }

    const ALL: [Self; 3] = [Self::All, Self::PerDevice, Self::Profile];

    fn label(self) -> &'static str {
        match self {
            Self::All => t("All devices"),
            Self::PerDevice => t("Per device"),
            Self::Profile => t("Profile"),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Target {
    All,
    Scan,
    Device(u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NoticeKind {
    Done,
    Saved,
    Error,
}

struct Notice {
    target: Target,
    kind: NoticeKind,
    seq: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Draft {
    mode: String,
    hex: String,
    brightness: i64,
}

impl Draft {
    fn from_device(dev: &RgbDevice) -> Self {
        Self {
            mode: dev.mode.clone(),
            hex: to_hex(&dev.color),
            brightness: clamp_pct(i64::from(dev.brightness)),
        }
    }
}

fn to_hex(s: &str) -> String {
    s.trim_start_matches('#').to_ascii_uppercase()
}

fn sanitize_hex(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(6)
        .collect::<String>()
        .to_ascii_uppercase()
}

fn parse_rgb_u32(hex: &str) -> Option<u32> {
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        None
    }
}

fn clamp_pct(n: i64) -> i64 {
    n.clamp(0, 100)
}

fn is_off(mode: &str) -> bool {
    mode.eq_ignore_ascii_case("off")
}

fn is_colorless(mode: &str) -> bool {
    let lower = mode.to_ascii_lowercase();
    COLORLESS_MODES.iter().any(|m| *m == lower)
}

const SCOPE_PATIENCE: Duration = Duration::from_secs(3);

/// The core's `"mode,RRGGBB,brightness"`; a missing part falls back to static, the accent green, 100.
fn parse_all(s: &str) -> Draft {
    let mut parts = s.split(',');
    let mode = parts
        .next()
        .filter(|m| !m.is_empty())
        .unwrap_or("static")
        .to_ascii_lowercase();
    let hex = parts
        .next()
        .map(to_hex)
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "3ECF8E".into());
    let brightness = parts
        .next()
        .and_then(|b| b.parse::<i64>().ok())
        .map_or(100, clamp_pct);
    Draft {
        mode,
        hex,
        brightness,
    }
}

pub(super) fn rgb_device(snap: &Snapshot) -> Option<&Device> {
    snap.devices.iter().find(|d| d.id == DeviceId::Rgb)
}

/// What the lights are set to, for the home page.
#[derive(Debug, PartialEq)]
pub(super) struct Lights {
    pub mode: String,
    /// `RRGGBB` of every colour in use, each once.
    pub colors: Vec<String>,
}

/// `None` without a lighting driver, or while it has no controller, no profile and is off.
pub(super) fn summary(snap: &Snapshot) -> Option<Lights> {
    let dev = rgb_device(snap)?;
    let on = rgb_on(snap);
    if !on && dev.rgb_devices.is_empty() && dev.profiles.is_empty() {
        return None;
    }
    let mode_label = |mode: &str| {
        MODES
            .iter()
            .find(|(value, _)| value.eq_ignore_ascii_case(mode))
            .map_or_else(|| mode.to_string(), |(_, label)| t(label).to_string())
    };
    let just = |mode: String| Lights {
        mode,
        colors: vec![],
    };
    if !on {
        return Some(just(t("Off").into()));
    }
    let scope = rgb_text(snap, &ControlId::RgbScope).map_or(Scope::All, Scope::from_str);
    if scope == Scope::Profile {
        let name = rgb_text(snap, &ControlId::Profile).unwrap_or_default();
        let name = name.strip_suffix(".orp").unwrap_or(name);
        return Some(just(format!("{}: {name}", t("Profile"))));
    }
    // One setting for all, or what each controller has.
    let set: Vec<(String, String)> = match rgb_text(snap, &ControlId::RgbAll) {
        Some(all) if scope == Scope::All => {
            let draft = parse_all(all);
            vec![(draft.mode, draft.hex)]
        }
        _ => dev
            .rgb_devices
            .iter()
            .map(|d| (d.mode.clone(), to_hex(&d.color)))
            .collect(),
    };
    let mut modes: Vec<String> = Vec::new();
    let mut colors: Vec<String> = Vec::new();
    for (mode, hex) in set {
        let label = mode_label(&mode);
        if !modes.contains(&label) {
            modes.push(label);
        }
        if !is_colorless(&mode) && parse_rgb_u32(&hex).is_some() && !colors.contains(&hex) {
            colors.push(hex);
        }
    }
    (!modes.is_empty()).then(|| Lights {
        mode: modes.join(", "),
        colors,
    })
}

fn rgb_text<'a>(snap: &'a Snapshot, id: &ControlId) -> Option<&'a str> {
    match control(snap, &DeviceId::Rgb, id)? {
        ControlValue::Text(s) => Some(s.as_str()),
        _ => None,
    }
}

fn rgb_on(snap: &Snapshot) -> bool {
    matches!(
        control(snap, &DeviceId::Rgb, &ControlId::Enable),
        Some(ControlValue::Bool(true))
    )
}

struct DraftControls {
    mode: HeldSelect,
    hex: Entity<InputState>,
    brightness: Entity<SliderState>,
    /// True while the user is typing in `hex`, so snapshot ticks do not jump the cursor.
    typing_hex: bool,
}

struct RgbPage {
    store: Entity<Store>,
    scroll: Scroll,
    enable: Entity<HeldToggle>,
    scope: Scope,
    core_scope: Scope,
    scope_pending: Option<(Scope, Instant)>,
    tab_focus: [FocusHandle; 3],
    error: Option<String>,
    pending: Option<(Target, u64)>,
    pending_gen: u64,
    saw_busy: bool,
    notice: Option<Notice>,
    notice_gen: u64,
    all_raw: String,
    all_draft: Draft,
    all_controls: DraftControls,
    profile_select: HeldSelect,
    profiles_cache: Vec<String>,
    dev_drafts: HashMap<u8, Draft>,
    dev_controls: HashMap<u8, (Vec<String>, DraftControls)>,
    syncing: bool,
    visible: bool,
    last_lang: Lang,
}

pub fn build(store: Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| RgbPage::new(store, window, cx)).into()
}

fn mode_choices() -> Vec<Choice> {
    MODES
        .iter()
        .map(|(value, label)| Choice {
            value: (*value).to_string(),
            label: SharedString::from(t(label)),
        })
        .collect()
}

fn dev_mode_choices(dev: &RgbDevice) -> Vec<Choice> {
    if dev.modes.is_empty() {
        FALLBACK_MODES
            .iter()
            .map(|m| Choice {
                value: (*m).to_string(),
                label: SharedString::from(*m),
            })
            .collect()
    } else {
        dev.modes
            .iter()
            .map(|m| Choice {
                value: m.clone(),
                label: SharedString::from(m.clone()),
            })
            .collect()
    }
}

fn profile_choices(profiles: &[String]) -> Vec<Choice> {
    profiles
        .iter()
        .map(|p| Choice {
            value: p.clone(),
            label: SharedString::from(p.clone()),
        })
        .collect()
}

impl RgbPage {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let enable = cx.new(|cx| {
            HeldToggle::new(
                store.clone(),
                PageId::Rgb,
                (DeviceId::Rgb, ControlId::Enable),
                "Turn on the lighting profile",
                cx,
            )
        });

        let snap = store.read(cx).snap.clone();
        let core_scope = snap
            .as_deref()
            .and_then(|s| rgb_text(s, &ControlId::RgbScope))
            .map_or(Scope::All, Scope::from_str);
        let all_raw = snap
            .as_deref()
            .and_then(|s| rgb_text(s, &ControlId::RgbAll))
            .unwrap_or("")
            .to_string();
        let all_draft = parse_all(&all_raw);

        let all_controls = Self::make_controls(None, mode_choices(), &all_draft, window, cx);

        let profiles_cache = snap
            .as_deref()
            .and_then(rgb_device)
            .map(|d| d.profiles.clone())
            .unwrap_or_default();
        let saved_profile = snap
            .as_deref()
            .and_then(|s| rgb_text(s, &ControlId::Profile))
            .filter(|p| profiles_cache.iter().any(|x| x == p))
            .map(str::to_string)
            .or_else(|| profiles_cache.first().cloned())
            .unwrap_or_default();
        let p_items = profile_choices(&profiles_cache);
        let profile_select = HeldSelect::new(
            p_items,
            (!saved_profile.is_empty()).then_some(saved_profile.as_str()),
            window,
            cx,
        );
        cx.subscribe_in(
            &profile_select.state,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                if this.syncing || this.profile_select.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(value)) = event {
                    let err_at_send = this
                        .store
                        .read(cx)
                        .snap
                        .as_deref()
                        .and_then(rgb_device)
                        .and_then(|d| d.error.as_deref());
                    let ticket = this.profile_select.pick(value.clone(), err_at_send);
                    let val = value.clone();
                    this.error = None;
                    let reply = this.store.read(cx).send(
                        DeviceId::Rgb,
                        ControlId::Profile,
                        ControlValue::Text(val),
                    );
                    cx.spawn_in(window, async move |this, cx| {
                        let ok = reply.await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.profile_select.answered(ticket, ok.is_ok(), window, cx);
                            if let Err(e) = ok {
                                this.error = Some(e);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                }
            },
        )
        .detach();

        let last_lang = store.read(cx).lang;
        let tab_focus = [
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
        ];

        let mut page = Self {
            store: store.clone(),
            scroll: Scroll::new(cx),
            enable,
            scope: core_scope,
            core_scope,
            scope_pending: None,
            tab_focus,
            error: None,
            pending: None,
            pending_gen: 0,
            saw_busy: false,
            notice: None,
            notice_gen: 0,
            all_raw,
            all_draft,
            all_controls,
            profile_select,
            profiles_cache,
            dev_drafts: HashMap::new(),
            dev_controls: HashMap::new(),
            syncing: false,
            visible: true,
            last_lang,
        };

        if let Some(s) = snap.as_deref() {
            let online = store.read(cx).online();
            page.sync_from_snapshot(s, online, window, cx);
        }

        // Single observer combining visibility tracking and snapshot sync.
        let store_for_obs = store.clone();
        cx.observe_in(&store, window, move |this, _, window, cx| {
            let state = store_for_obs.read(cx);
            let now_visible = super::shown(state, PageId::Rgb);
            if now_visible != this.visible {
                this.visible = now_visible;
                if !now_visible {
                    this.pending = None;
                    this.saw_busy = false;
                }
            }
            if !now_visible {
                return;
            }
            let lang = state.lang;
            let online = state.online();
            let Some(snap) = state.snap.clone() else {
                return;
            };
            if lang != this.last_lang {
                this.last_lang = lang;
                let dev_err = rgb_device(&snap).and_then(|d| d.error.as_deref());
                this.all_controls.mode.sync(
                    mode_choices(),
                    Some(&this.all_draft.mode),
                    dev_err,
                    online,
                    window,
                    cx,
                );
            }
            this.sync_from_snapshot(&snap, online, window, cx);
            cx.notify();
        })
        .detach();

        page
    }

    fn make_controls(
        dev_index: Option<u8>,
        modes: Vec<Choice>,
        draft: &Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DraftControls {
        let mode = HeldSelect::new(modes, Some(&draft.mode), window, cx);
        cx.subscribe_in(
            &mode.state,
            window,
            move |this, _, event: &SelectEvent<Vec<Choice>>, _, cx| {
                if this.syncing {
                    return;
                }
                let is_syncing = this.controls_mut(dev_index).is_some_and(|c| c.mode.syncing);
                if is_syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(value)) = event {
                    let v = value.clone();
                    if let Some(ctrl) = this.controls_mut(dev_index) {
                        ctrl.mode.pick_draft(v.clone());
                    }
                    this.update_draft(dev_index, |d| d.mode = v, cx);
                }
            },
        )
        .detach();

        let initial_hex = draft.hex.clone();
        let hex = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("3ECF8E")
                .default_value(initial_hex)
        });
        cx.subscribe_in(
            &hex,
            window,
            move |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Focus => {
                    if let Some(ctrl) = this.controls_mut(dev_index) {
                        ctrl.typing_hex = true;
                    }
                }
                InputEvent::Blur => {
                    if let Some(ctrl) = this.controls_mut(dev_index) {
                        ctrl.typing_hex = false;
                    }
                    let clean = sanitize_hex(&state.read(cx).value());
                    if clean.len() == 6 {
                        this.update_draft(dev_index, |d| d.hex = clean.clone(), cx);
                        state.update(cx, |s, cx| s.set_value(clean, window, cx));
                    } else {
                        // Restore previous valid hex on invalid input.
                        let fallback = match dev_index {
                            None => Some(this.all_draft.hex.clone()),
                            Some(i) => {
                                this.dev_drafts.get(&i).map(|d| d.hex.clone()).or_else(|| {
                                    this.store
                                        .read(cx)
                                        .snap
                                        .as_deref()
                                        .and_then(rgb_device)
                                        .and_then(|d| d.rgb_devices.iter().find(|r| r.index == i))
                                        .map(|r| to_hex(&r.color))
                                })
                            }
                        };
                        if let Some(prev) = fallback {
                            state.update(cx, |s, cx| s.set_value(prev, window, cx));
                        }
                    }
                }
                InputEvent::Change => {
                    if this.syncing {
                        return;
                    }
                    let clean = sanitize_hex(&state.read(cx).value());
                    if clean.len() == 6 {
                        this.update_draft(dev_index, |d| d.hex = clean, cx);
                    }
                }
                InputEvent::PressEnter { .. } => {}
            },
        )
        .detach();

        let b = draft.brightness as f32;
        let brightness = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(1.)
                .default_value(b)
        });
        cx.subscribe_in(
            &brightness,
            window,
            move |this, _, event: &SliderEvent, _, cx| {
                if this.syncing {
                    return;
                }
                let value = match event {
                    SliderEvent::Change(v) | SliderEvent::Release(v) => v.end().round() as i64,
                };
                this.update_draft(dev_index, |d| d.brightness = clamp_pct(value), cx);
            },
        )
        .detach();

        DraftControls {
            mode,
            hex,
            brightness,
            typing_hex: false,
        }
    }

    fn controls_mut(&mut self, dev_index: Option<u8>) -> Option<&mut DraftControls> {
        match dev_index {
            None => Some(&mut self.all_controls),
            Some(i) => self.dev_controls.get_mut(&i).map(|(_, c)| c),
        }
    }

    fn update_draft(
        &mut self,
        dev_index: Option<u8>,
        edit: impl FnOnce(&mut Draft),
        cx: &mut Context<Self>,
    ) {
        match dev_index {
            None => edit(&mut self.all_draft),
            Some(i) => {
                if let Some(snap) = self.store.read(cx).snap.clone()
                    && let Some(d) = rgb_device(&snap)
                    && let Some(dev) = d.rgb_devices.iter().find(|x| x.index == i)
                {
                    let entry = self
                        .dev_drafts
                        .entry(i)
                        .or_insert_with(|| Draft::from_device(dev));
                    edit(entry);
                }
            }
        }
        cx.notify();
    }

    fn set_hex_preset(
        &mut self,
        dev_index: Option<u8>,
        preset: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_draft(dev_index, |d| d.hex = preset.to_string(), cx);
        self.syncing = true;
        if let Some(ctrl) = self.controls_mut(dev_index) {
            ctrl.hex.update(cx, |state, cx| {
                state.set_value(preset, window, cx);
            });
        }
        self.syncing = false;
    }

    fn sync_from_snapshot(
        &mut self,
        snap: &Snapshot,
        online: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.syncing = true;
        let dev_err = rgb_device(snap).and_then(|d| d.error.as_deref());

        // Scope follows the core when changed elsewhere, offline, or when a pending change timed out.
        let core_scope = rgb_text(snap, &ControlId::RgbScope).map_or(Scope::All, Scope::from_str);
        if core_scope != self.core_scope || !online {
            self.core_scope = core_scope;
            self.scope = core_scope;
            self.scope_pending = None;
        } else if let Some((wanted, at)) = self.scope_pending
            && (wanted == core_scope || at.elapsed() >= SCOPE_PATIENCE)
        {
            self.scope = core_scope;
            self.scope_pending = None;
        }

        // All-devices draft re-reads only when the core's string changes.
        let all_raw = rgb_text(snap, &ControlId::RgbAll).unwrap_or("");
        if all_raw != self.all_raw {
            self.all_raw = all_raw.to_string();
            let draft = parse_all(all_raw);
            self.all_draft = draft.clone();
            self.all_controls.mode.sync(
                mode_choices(),
                Some(&draft.mode),
                dev_err,
                online,
                window,
                cx,
            );
            if !self.all_controls.typing_hex {
                self.all_controls.hex.update(cx, |s, cx| {
                    s.set_value(draft.hex.clone(), window, cx);
                });
            }
            self.all_controls.brightness.update(cx, |s, cx| {
                s.set_value(draft.brightness as f32, window, cx);
            });
        }

        if let Some(dev) = rgb_device(snap) {
            // Profiles dropdown via shared HeldSelect (never resets open menu every second).
            self.profiles_cache = dev.profiles.clone();
            let items = profile_choices(&dev.profiles);
            let saved_profile = rgb_text(snap, &ControlId::Profile)
                .filter(|p| dev.profiles.iter().any(|x| x.eq_ignore_ascii_case(p)))
                .or_else(|| dev.profiles.first().map(String::as_str));
            self.profile_select
                .sync(items, saved_profile, dev_err, online, window, cx);

            // Per-device drafts: drop entries once the core matches them.
            self.dev_drafts.retain(|idx, draft| {
                dev.rgb_devices
                    .iter()
                    .find(|x| x.index == *idx)
                    .is_some_and(|rd| {
                        !(rd.mode.eq_ignore_ascii_case(&draft.mode)
                            && to_hex(&rd.color) == draft.hex
                            && i64::from(rd.brightness) == draft.brightness)
                    })
            });

            let alive: Vec<u8> = dev.rgb_devices.iter().map(|x| x.index).collect();
            self.dev_controls.retain(|idx, _| alive.contains(idx));

            for rd in &dev.rgb_devices {
                let draft = self
                    .dev_drafts
                    .get(&rd.index)
                    .cloned()
                    .unwrap_or_else(|| Draft::from_device(rd));
                let has_draft = self.dev_drafts.contains_key(&rd.index);
                if let Some((modes_cache, ctrl)) = self.dev_controls.get_mut(&rd.index) {
                    let modes_changed = *modes_cache != rd.modes;
                    if modes_changed {
                        *modes_cache = rd.modes.clone();
                    }
                    if !has_draft {
                        ctrl.mode.sync(
                            dev_mode_choices(rd),
                            Some(&draft.mode),
                            dev_err,
                            online,
                            window,
                            cx,
                        );
                        if !ctrl.typing_hex {
                            ctrl.hex.update(cx, |s, cx| {
                                s.set_value(draft.hex.clone(), window, cx);
                            });
                        }
                        ctrl.brightness.update(cx, |s, cx| {
                            s.set_value(draft.brightness as f32, window, cx);
                        });
                    } else if modes_changed {
                        ctrl.mode.sync(
                            dev_mode_choices(rd),
                            Some(&draft.mode),
                            dev_err,
                            online,
                            window,
                            cx,
                        );
                    }
                } else {
                    let ctrl = Self::make_controls(
                        Some(rd.index),
                        dev_mode_choices(rd),
                        &draft,
                        window,
                        cx,
                    );
                    self.dev_controls.insert(rd.index, (rd.modes.clone(), ctrl));
                }
            }

            // Track OpenRGB's background run via `dev.busy`.
            if let Some((target, _)) = self.pending.clone() {
                if dev.busy {
                    self.saw_busy = true;
                } else if self.saw_busy {
                    let kind = if dev.error.is_some() || self.error.is_some() {
                        NoticeKind::Error
                    } else {
                        NoticeKind::Done
                    };
                    self.pending = None;
                    self.saw_busy = false;
                    self.set_notice(target, kind, cx);
                }
            }
        }

        self.syncing = false;
    }

    fn set_notice(&mut self, target: Target, kind: NoticeKind, cx: &mut Context<Self>) {
        self.notice_gen += 1;
        let seq = self.notice_gen;
        self.notice = Some(Notice { target, kind, seq });
        if kind != NoticeKind::Error {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOTICE_TTL).await;
                let _ = this.update(cx, |this, cx| {
                    if this.notice.as_ref().is_some_and(|n| n.seq == seq) {
                        this.notice = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn send(
        &mut self,
        control_id: ControlId,
        value: ControlValue,
        target: Option<Target>,
        cx: &mut Context<Self>,
    ) {
        let on = self.store.read(cx).snap.as_deref().is_some_and(rgb_on);
        self.error = None;
        let ticket = target.clone().map(|t| {
            self.notice = None;
            self.saw_busy = false;
            self.pending_gen += 1;
            let seq = self.pending_gen;
            self.pending = Some((t.clone(), seq));
            let t_bg = t.clone();
            // Fallback if OpenRGB finished between two 1 s snapshot ticks before `busy` was observed.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BUSY_FALLBACK).await;
                let _ = this.update(cx, |this, cx| {
                    if this.pending.as_ref().is_some_and(|(_, g)| *g == seq) && !this.saw_busy {
                        let failed = this.error.is_some()
                            || this
                                .store
                                .read(cx)
                                .snap
                                .as_deref()
                                .and_then(rgb_device)
                                .is_some_and(|d| d.error.is_some());
                        this.pending = None;
                        this.set_notice(
                            t_bg,
                            if failed {
                                NoticeKind::Error
                            } else {
                                NoticeKind::Done
                            },
                            cx,
                        );
                    }
                });
            })
            .detach();
            (t, seq)
        });

        let reply = self.store.read(cx).send(DeviceId::Rgb, control_id, value);
        let is_scan = ticket.as_ref().is_some_and(|(t, _)| *t == Target::Scan);
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    // When Lighting is off, Apply saves immediately without launching OpenRGB.
                    if let Some((t, seq)) = ticket
                        && !is_scan
                        && !on
                        && this.pending.as_ref().is_some_and(|(_, g)| *g == seq)
                    {
                        this.pending = None;
                        this.set_notice(t, NoticeKind::Saved, cx);
                    }
                }
                Err(e) => {
                    this.error = Some(e);
                    if let Some((t, seq)) = ticket
                        && this.pending.as_ref().is_some_and(|(_, g)| *g == seq)
                    {
                        this.pending = None;
                        this.set_notice(t, NoticeKind::Error, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn pick_scope(&mut self, next: Scope, cx: &mut Context<Self>) {
        if !self.store.read(cx).online() {
            return;
        }
        self.scope = next;
        self.scope_pending = Some((next, Instant::now()));
        self.error = None;
        let reply = self.store.read(cx).send(
            DeviceId::Rgb,
            ControlId::RgbScope,
            ControlValue::Text(next.as_str().to_string()),
        );
        cx.spawn(async move |this, cx| {
            if let Err(e) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(e);
                    this.scope = this.core_scope;
                    this.scope_pending = None;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn confirm_take_control(
        &mut self,
        active: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let weak = weak.clone();
            let names = active.clone();
            dialog
                .title(t("Stop the other lighting software?"))
                .description(div().flex().flex_col().gap_2().child(t(
                    "Only these are stopped or turned off, and only for this session. Nothing is uninstalled, and Restore brings them back at any time.",
                )).children(names.iter().map(|n| div().text_xs().text_color(cx.theme().muted_foreground).child(format!("• {n}")))))
                .ok_text(t("Take control"))
                .cancel_text(t("Cancel"))
                .on_ok(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.send(
                            ControlId::TakeControl,
                            ControlValue::Bool(true),
                            None,
                            cx,
                        );
                    });
                    true
                })
        });
    }

    fn render_badge(&self, target: &Target, cx: &App) -> Option<AnyElement> {
        let notice = self.notice.as_ref()?;
        if &notice.target != target {
            return None;
        }
        let (label, color) = match notice.kind {
            NoticeKind::Done => (
                if *target == Target::Scan {
                    t("Done")
                } else {
                    t("Applied")
                },
                cx.theme().primary,
            ),
            NoticeKind::Saved => (t("Saved"), cx.theme().muted_foreground),
            NoticeKind::Error => (t("Failed"), cx.theme().danger),
        };
        Some(
            div()
                .id(SharedString::from(format!("rgb-badge-{target:?}")))
                .role(Role::Status)
                .aria_label(label)
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(color)
                .child(div().size_2().rounded_full().bg(color))
                .child(label)
                .into_any_element(),
        )
    }

    fn render_color_field(
        &self,
        dev_index: Option<u8>,
        hex: &str,
        controls: &DraftControls,
        online: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let swatch_color = parse_rgb_u32(hex).map_or(cx.theme().muted, |v| rgb(v).into());
        let id_prefix = match dev_index {
            None => "rgb-all".to_string(),
            Some(i) => format!("rgb-dev-{i}"),
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .size_6()
                    .flex_none()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(strong_border(cx))
                    .bg(swatch_color),
            )
            .child(
                div().w(px(108.)).child(
                    Input::new(&controls.hex)
                        .aria_label(t("Color"))
                        .disabled(!online),
                ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id_prefix}-presets")))
                    .role(Role::Group)
                    .aria_label(t("Preset colors"))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(PRESETS.into_iter().map(|preset| {
                        let active = hex.eq_ignore_ascii_case(preset);
                        let color: Hsla = rgb(parse_rgb_u32(preset).unwrap_or(0)).into();
                        let label = selected_aria(&format!("#{preset}"), active);
                        Button::new(SharedString::from(format!("{id_prefix}-swatch-{preset}")))
                            .ghost()
                            .xsmall()
                            .disabled(!online)
                            .selected(active)
                            .accessibility_label(label)
                            .child(
                                div()
                                    .size_5()
                                    .rounded(cx.theme().radius)
                                    .bg(color)
                                    .border_2()
                                    .border_color(if active {
                                        cx.theme().foreground
                                    } else {
                                        cx.theme().border
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_hex_preset(dev_index, preset, window, cx);
                            }))
                    })),
            )
    }

    fn render_controls(
        &self,
        dev_index: Option<u8>,
        draft: &Draft,
        controls: &DraftControls,
        online: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let id_prefix = match dev_index {
            None => "rgb-all".to_string(),
            Some(i) => format!("rgb-dev-{i}"),
        };
        let off = is_off(&draft.mode);
        let colorless = is_colorless(&draft.mode);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                row(
                    div().flex_none().child(t("Mode")),
                    div().w(px(220.)).max_w_full().child(
                        Select::new(&controls.mode.state)
                            .accessibility_label(t("Mode"))
                            .disabled(!online),
                    ),
                )
                .flex_wrap(),
            )
            .when(!off && !colorless, |d| {
                d.child(
                    row(
                        div().flex_none().child(t("Color")),
                        self.render_color_field(dev_index, &draft.hex, controls, online, cx),
                    )
                    .flex_wrap(),
                )
            })
            .when(!off, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-brightness")))
                        .role(Role::Group)
                        .aria_label(format!("{}: {}", t("Brightness"), draft.brightness))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(row(t("Brightness"), format!("{}", draft.brightness)).text_xs())
                        .child(
                            Slider::new(&controls.brightness)
                                .accessibility_label(t("Brightness"))
                                .disabled(!online),
                        ),
                )
            })
    }

    fn render_tabs(&self, online: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let current = self.scope;
        div()
            .id("rgb-scope-tabs")
            .role(Role::TabList)
            .aria_label(t("Lighting scope"))
            .flex()
            .flex_wrap()
            .gap_1()
            .p_1()
            .rounded(cx.theme().radius)
            .bg(cx.theme().muted)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !this.store.read(cx).online() {
                    return;
                }
                let dir: isize = match event.keystroke.key.as_str() {
                    "right" => 1,
                    "left" => -1,
                    _ => return,
                };
                let len = Scope::ALL.len() as isize;
                let idx = Scope::ALL
                    .iter()
                    .position(|s| *s == this.scope)
                    .unwrap_or(0) as isize;
                let next_i = ((idx + dir + len) % len) as usize;
                let next = Scope::ALL[next_i];
                window.focus(&this.tab_focus[next_i], cx);
                this.pick_scope(next, cx);
                cx.stop_propagation();
            }))
            .children(Scope::ALL.into_iter().enumerate().map(|(i, scope)| {
                let active = scope == current;
                let focus = self.tab_focus[i].clone();
                let btn = Button::new(SharedString::from(format!("rgb-tab-{}", scope.as_str())))
                    .small()
                    .role(Role::Tab)
                    .track_focus(&self.tab_focus[i])
                    .tab_stop(active && online)
                    .disabled(!online)
                    .selected(active)
                    .accessibility_label(selected_aria(scope.label(), active))
                    .label(scope.label())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&focus, cx);
                        this.pick_scope(scope, cx);
                    }));
                if active { btn.primary() } else { btn.ghost() }
            }))
    }
}

impl Render for RgbPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let online = store.online();
        let Some(snap) = store.snap.clone() else {
            return div().into_any_element();
        };
        let Some(dev) = rgb_device(&snap) else {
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
                        .id("title")
                        .role(Role::Heading)
                        .aria_label(t("RGB lighting"))
                        .text_2xl()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("RGB lighting")),
                )
                .child(
                    panel(t("Lighting"), cx)
                        .child(muted(t("No lighting device reported yet."), cx)),
                );
            return self.scroll.area(t("RGB lighting"), page).into_any_element();
        };
        let dev = Some(dev);
        let admin = snap.host.admin;
        let on = rgb_on(&snap);
        let busy = dev.is_some_and(|d| d.busy);
        let working = busy || self.pending.is_some();
        let refused = dev
            .and_then(|d| d.error.as_deref())
            .is_some_and(|e| e.starts_with("refused"));
        let active: Vec<String> = dev.map(|d| d.modes.clone()).unwrap_or_default();
        let held: Vec<String> = rgb_text(&snap, &ControlId::TakeControl)
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let why = self
            .error
            .clone()
            .or_else(|| dev.and_then(|d| d.error.clone()));
        let error_is_command = self.error.is_some();
        let pending_target = self.pending.as_ref().map(|(t, _)| t.clone());

        let head = row(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .id("title")
                        .role(Role::Heading)
                        .aria_label(t("RGB lighting"))
                        .text_2xl()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("RGB lighting")),
                )
                .child(muted(t("Runs the OpenRGB profile you copied in"), cx)),
            div().flex_none().w(px(240.)).child(self.enable.clone()),
        )
        .flex_wrap();

        let body: AnyElement = match self.scope {
            Scope::All => {
                let draft = self.all_draft.clone();
                let applying = pending_target == Some(Target::All);
                let apply_btn = Button::new("rgb-apply-all")
                    .primary()
                    .disabled(!online || working)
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
                            .when(applying, |d| d.child(Spinner::new().xsmall()))
                            .child(if applying {
                                t("Applying…")
                            } else {
                                t("Apply")
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let payload = format!("{},{},{}", draft.mode, draft.hex, draft.brightness);
                        this.send(
                            ControlId::RgbAll,
                            ControlValue::Text(payload),
                            Some(Target::All),
                            cx,
                        );
                    }));
                div()
                    .id("rgb-panel-all")
                    .role(Role::Group)
                    .aria_label(t("All devices"))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.render_controls(
                        None,
                        &self.all_draft,
                        &self.all_controls,
                        online,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(apply_btn)
                            .children(self.render_badge(&Target::All, cx))
                            .when(!on, |d| {
                                d.child(muted(
                                    t("Changes are saved and apply once Lighting is turned on."),
                                    cx,
                                ))
                            }),
                    )
                    .into_any_element()
            }
            Scope::PerDevice => {
                let scanning = pending_target == Some(Target::Scan);
                let scan_btn = Button::new("rgb-scan-devices")
                    .disabled(!online || working)
                    .accessibility_label(if scanning {
                        t("Scanning…")
                    } else {
                        t("Scan devices")
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(scanning, |d| d.child(Spinner::new().xsmall()))
                            .child(if scanning {
                                t("Scanning…")
                            } else {
                                t("Scan devices")
                            }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.send(
                            ControlId::Scan,
                            ControlValue::Bool(true),
                            Some(Target::Scan),
                            cx,
                        );
                    }));
                let devices = dev.map(|d| d.rgb_devices.as_slice()).unwrap_or(&[]);
                let mut cards = Vec::new();
                for rd in devices {
                    let draft = self
                        .dev_drafts
                        .get(&rd.index)
                        .cloned()
                        .unwrap_or_else(|| Draft::from_device(rd));
                    let Some((_, ctrl)) = self.dev_controls.get(&rd.index) else {
                        continue;
                    };
                    let idx = rd.index;
                    let target = Target::Device(idx);
                    let applying = pending_target.as_ref() == Some(&target);
                    let draft_send = draft.clone();
                    let apply_btn = Button::new(SharedString::from(format!("rgb-apply-{idx}")))
                        .primary()
                        .disabled(!online || working)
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
                                .when(applying, |d| d.child(Spinner::new().xsmall()))
                                .child(if applying {
                                    t("Applying…")
                                } else {
                                    t("Apply")
                                }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let payload = format!(
                                "{idx},{},{},{}",
                                draft_send.mode, draft_send.hex, draft_send.brightness
                            );
                            this.send(
                                ControlId::RgbDevice,
                                ControlValue::Text(payload),
                                Some(Target::Device(idx)),
                                cx,
                            );
                        }));
                    cards.push(
                        labeled_panel(
                            SharedString::from(format!("rgb-dev-{idx}")),
                            rd.name.clone(),
                            cx,
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(muted(format!("#{idx}"), cx))
                                .child(
                                    div().font_weight(FontWeight::MEDIUM).child(rd.name.clone()),
                                ),
                        )
                        .child(self.render_controls(Some(idx), &draft, ctrl, online, cx))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(apply_btn)
                                .children(self.render_badge(&target, cx)),
                        ),
                    );
                }
                div()
                    .id("rgb-panel-per-device")
                    .role(Role::Group)
                    .aria_label(t("Per device"))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(scan_btn)
                            .children(self.render_badge(&Target::Scan, cx))
                            .when(!on, |d| {
                                d.child(muted(
                                    t("Changes are saved and apply once Lighting is turned on."),
                                    cx,
                                ))
                            }),
                    )
                    .when(!active.is_empty(), |d| {
                        d.child(muted(t("Take control above before scanning devices."), cx))
                    })
                    .when(devices.is_empty(), |d| {
                        d.child(muted(
                            t("Install OpenRGB 1.0 or later to C:\\Program Files\\OpenRGB\\, then press Scan devices."),
                            cx,
                        ))
                    })
                    .children(cards)
                    .into_any_element()
            }
            Scope::Profile => {
                let has_profiles = !self.profiles_cache.is_empty();
                let scanning = pending_target == Some(Target::Scan);
                let scan_btn = Button::new("rgb-scan-profiles")
                    .disabled(!online || working)
                    .accessibility_label(if scanning {
                        t("Scanning…")
                    } else {
                        t("Scan")
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(scanning, |d| d.child(Spinner::new().xsmall()))
                            .child(if scanning {
                                t("Scanning…")
                            } else {
                                t("Scan")
                            }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.send(
                            ControlId::Scan,
                            ControlValue::Bool(true),
                            Some(Target::Scan),
                            cx,
                        );
                    }));
                div()
                    .id("rgb-panel-profile")
                    .role(Role::Group)
                    .aria_label(t("Profile"))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(has_profiles, |d| {
                        d.child(
                            row(
                                div().flex_none().child(t("Profile")),
                                div().w(px(260.)).max_w_full().child(
                                    Select::new(&self.profile_select.state)
                                        .accessibility_label(t("Profile"))
                                        .disabled(!online),
                                ),
                            )
                            .flex_wrap(),
                        )
                    })
                    .when(!has_profiles, |d| {
                        d.child(muted(
                            t("No lighting profiles yet. Copy an .orp file exported from OpenRGB into %ProgramData%\\SysVane\\rgb\\profiles\\, then press Scan."),
                            cx,
                        ))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(muted(t("After copying a profile in, scan to list it"), cx))
                            .child(scan_btn)
                            .children(self.render_badge(&Target::Scan, cx)),
                    )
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
            .child(head)
            .child(
                panel(t("Lighting"), cx)
                    .when(refused, |p| {
                        p.child(muted(
                            t("Other lighting software or Windows Dynamic Lighting holds the lights. Stop it or turn Dynamic Lighting off, then turn the profile off and on again."),
                            cx,
                        ))
                    })
                    .when(!active.is_empty(), |p| {
                        let active_for_dialog = active.clone();
                        p.child(
                            row(
                                div().flex_none().child(t("Holding the lights")),
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(muted(active.join(", "), cx))
                                    .child(
                                        Button::new("rgb-take-control")
                                            .small()
                                            .disabled(!online || !admin || working)
                                            .accessibility_label(t("Take control"))
                                            .label(t("Take control"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.confirm_take_control(
                                                    active_for_dialog.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .when(!admin, |d| {
                                        d.child(muted(t("Needs administrator rights."), cx))
                                    }),
                            )
                            .flex_wrap(),
                        )
                    })
                    .when(!held.is_empty(), |p| {
                        p.child(
                            row(
                                div().flex_none().child(t("Stopped by SysVane")),
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(muted(held.join(", "), cx))
                                    .child(
                                        Button::new("rgb-restore")
                                            .small()
                                            .disabled(!online || !admin || working)
                                            .accessibility_label(t("Restore"))
                                            .label(t("Restore"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.send(
                                                    ControlId::TakeControl,
                                                    ControlValue::Bool(false),
                                                    None,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .when(!admin, |d| {
                                        d.child(muted(t("Needs administrator rights."), cx))
                                    }),
                            )
                            .flex_wrap(),
                        )
                    })
                    .child(self.render_tabs(online, cx))
                    .child(body)
                    .children(why.map(|w| {
                        let msg = if error_is_command {
                            tf("Could not change this: {why}", &[("why", &w)])
                        } else {
                            tf("Lighting did not run: {why}", &[("why", &w)])
                        };
                        error_line("rgb-error", msg, cx)
                    })),
            );

        self.scroll.area(t("RGB lighting"), page).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{is_colorless, is_off, parse_all, parse_rgb_u32, sanitize_hex, summary};
    use sysvane_wire::{Control, ControlId, ControlValue, DeviceId, RgbDevice, sample};

    #[test]
    fn the_summary_names_only_colours_that_are_lit() {
        let mut s = sample();
        let control = |id, value| Control { id, value };
        let text = |v: &str| ControlValue::Text(v.into());
        let one = s
            .devices
            .iter()
            .flat_map(|d| &d.rgb_devices)
            .next()
            .unwrap()
            .clone();
        let device = |mode: &str, color: &str| RgbDevice {
            mode: mode.into(),
            color: color.into(),
            ..one.clone()
        };
        let mut dev = s.devices[0].clone();
        dev.id = DeviceId::Rgb;
        dev.profiles = vec![];
        dev.rgb_devices = vec![];
        dev.controls = vec![control(ControlId::Enable, ControlValue::Bool(false))];
        s.devices = vec![dev];
        assert_eq!(summary(&s), None);

        let set = |s: &mut sysvane_wire::Snapshot, scope: &str| {
            s.devices[0].controls = vec![
                control(ControlId::Enable, ControlValue::Bool(true)),
                control(ControlId::RgbScope, text(scope)),
                control(ControlId::RgbAll, text("static,ff0000,80")),
                control(ControlId::Profile, text("Night.orp")),
            ];
        };
        let colors = |s: &sysvane_wire::Snapshot| summary(s).unwrap().colors;
        set(&mut s, "all");
        assert_eq!(colors(&s), ["FF0000"]);
        set(&mut s, "profile");
        assert_eq!(summary(&s).unwrap().mode, "Profile: Night");
        assert!(colors(&s).is_empty());
        set(&mut s, "per_device");
        assert_eq!(summary(&s), None);
        s.devices[0].rgb_devices = vec![
            device("Static", "00ff00"),
            device("Rainbow", "123456"),
            device("Static", "00FF00"),
        ];
        assert_eq!(colors(&s), ["00FF00"]);
        assert_eq!(summary(&s).unwrap().mode, "Static, Rainbow");
    }

    #[test]
    fn parses_all_devices_payload_with_defaults() {
        let d = parse_all("breathing,ff00aa,75");
        assert_eq!(d.mode, "breathing");
        assert_eq!(d.hex, "FF00AA");
        assert_eq!(d.brightness, 75);

        let fallback = parse_all("");
        assert_eq!(fallback.mode, "static");
        assert_eq!(fallback.hex, "3ECF8E");
        assert_eq!(fallback.brightness, 100);

        assert_eq!(parse_all("static,#38bdf8,150").brightness, 100);
        assert_eq!(parse_all("static,38bdf8,-5").brightness, 0);
    }

    #[test]
    fn recognizes_off_and_colorless_modes() {
        assert!(is_off("Off"));
        assert!(!is_off("Static"));
        assert!(is_colorless("Spectrum Cycle"));
        assert!(is_colorless("rainbow"));
        assert!(!is_colorless("Static"));
        assert!(!is_colorless("Breathing"));
    }

    #[test]
    fn sanitizes_and_parses_hex_colors() {
        assert_eq!(sanitize_hex("#3ecf8e!!"), "3ECF8E");
        assert_eq!(parse_rgb_u32("3ECF8E"), Some(0x3ECF8E));
        assert_eq!(parse_rgb_u32("3ECF"), None);
    }
}
