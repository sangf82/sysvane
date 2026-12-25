//! Cooler LCD page matching `desktop/src/components/Lcd.tsx` and `BgEditor.tsx`.
//! Uses only existing `wire/` commands; previews `data_dir(admin)/lcd/preview.jpg` under the
//! core's 10 s preview lease (renewed every 4 s, ended on leave).

use super::{PageId, follow};
use crate::host;
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{
    HeldSlider, HeldToggle, Scroll, SliderSpec, control, error_line, muted, panel, row,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use sysvane_wire::{ControlId, ControlValue, Device, DeviceId, DeviceStatus, LcdCard, Snapshot};

// The panel is 1600×720; the core's preview stacks two 800×360 pictures (shown on top, bare below).
const PANEL_W: f32 = 1600.;
const PANEL_H: f32 = 720.;
const MAX_WIDTH: f32 = 960.;
const MAX_PREVIEW_BYTES: u64 = 512 * 1024;
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const MIN_SIZE: i64 = 8;
const MAX_SIZE: i64 = 400;
const MAX_CAROUSEL: usize = 16;
const LEASE_RENEW: Duration = Duration::from_secs(4);
const PREVIEW_POLL: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Theme,
    Layout,
    Playback,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Theme, Self::Layout, Self::Playback];

    fn label(self) -> &'static str {
        match self {
            Self::Theme => t("Theme"),
            Self::Layout => t("Layout"),
            Self::Playback => t("Playback"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct CardOver {
    card: usize,
    x: i32,
    y: i32,
    size: u32,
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

struct BgFit {
    path: PathBuf,
    zoom: f32,
    offset_x: f32,
    offset_y: f32,
    cover: bool,
    slider: Entity<SliderState>,
    dragging: Option<Point<Pixels>>,
}

fn lcd_device(snap: &Snapshot) -> Option<&Device> {
    snap.devices.iter().find(|d| d.id == DeviceId::Lcd)
}

fn lcd_on(snap: &Snapshot) -> bool {
    matches!(
        control(snap, &DeviceId::Lcd, &ControlId::Enable),
        Some(ControlValue::Bool(true))
    )
}

fn lcd_text<'a>(snap: &'a Snapshot, id: &ControlId) -> Option<&'a str> {
    match control(snap, &DeviceId::Lcd, id)? {
        ControlValue::Text(s) => Some(s.as_str()),
        _ => None,
    }
}

fn lcd_int(snap: &Snapshot, id: &ControlId) -> Option<i64> {
    match control(snap, &DeviceId::Lcd, id)? {
        ControlValue::Int(n) => Some(*n),
        _ => None,
    }
}

fn drawn_size(card: &LcdCard, size: u32) -> (f32, f32) {
    let base = card.size.max(1) as f32;
    let k = size as f32 / base;
    let w = if card.w > 0 { card.w as f32 } else { base * 3. } * k;
    let h = if card.h > 0 { card.h as f32 } else { base } * k;
    (w, h)
}

fn clamp_card_move(card: &LcdCard, x: f32, y: f32, size: f32) -> (i32, i32, u32) {
    let size = (size.round() as i64).clamp(MIN_SIZE, MAX_SIZE) as u32;
    let (w, h) = drawn_size(card, size);
    let max_x = (PANEL_W - w).max(0.);
    let max_y = (PANEL_H - h).max(0.);
    (
        x.clamp(0., max_x).round() as i32,
        y.clamp(0., max_y).round() as i32,
        size,
    )
}

fn clamp_carousel_secs(n: i64) -> i64 {
    if n <= 0 { 0 } else { n.clamp(5, 3600) }
}

fn read_preview_jpeg(admin: bool) -> Option<Vec<u8>> {
    let path = sysvane_wire::data_dir(admin)
        .join("lcd")
        .join("preview.jpg");
    let len = std::fs::metadata(&path).ok()?.len();
    if len == 0 || len > MAX_PREVIEW_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    bytes.starts_with(&[0xff, 0xd8]).then_some(bytes)
}

fn is_gif(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
}

fn preview_height(width: f32) -> f32 {
    (width.max(240.) * (PANEL_H / PANEL_W)).clamp(108., 380.)
}

struct LcdPage {
    store: Entity<Store>,
    scroll: Scroll,
    enable: Entity<HeldToggle>,
    brightness: Option<Entity<HeldSlider>>,
    theme_select: Entity<SelectState<Vec<Choice>>>,
    themes_cache: Vec<String>,
    last_theme: String,
    save_name_input: Entity<InputState>,
    secs_input: Entity<InputState>,
    size_input: Entity<InputState>,
    editing_secs: bool,
    editing_size: bool,
    tab: Tab,
    selected_card: usize,
    drafts: HashMap<usize, CardOver>,
    dragging_card: Option<(usize, f32, f32)>,
    resizing_card: Option<(usize, i32, i32, u32, f32)>,
    preview_focus: FocusHandle,
    preview_bytes: Vec<u8>,
    preview_image: Option<Arc<Image>>,
    preview_width: f32,
    fitting: Option<BgFit>,
    error: Option<String>,
    visible: bool,
    syncing: bool,
    lease_seq: u64,
    poll_seq: u64,
}

pub fn build(store: Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| LcdPage::new(store, window, cx)).into()
}

impl LcdPage {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let enable = cx.new(|cx| {
            HeldToggle::new(
                store.clone(),
                PageId::Lcd,
                (DeviceId::Lcd, ControlId::Enable),
                "Show on the LCD",
                cx,
            )
        });

        let theme_select = cx.new(|cx| SelectState::new(Vec::<Choice>::new(), None, window, cx));
        cx.subscribe_in(
            &theme_select,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, _, cx| {
                if this.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(v)) = event {
                    this.send(ControlId::Profile, ControlValue::Text(v.clone()), cx);
                }
            },
        )
        .detach();

        let save_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("Name for the shown theme")));
        cx.subscribe_in(
            &save_name_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_theme(window, cx);
                }
            },
        )
        .detach();

        let secs_input = cx.new(|cx| InputState::new(window, cx).default_value("0"));
        cx.subscribe_in(
            &secs_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Focus => this.editing_secs = true,
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    this.commit_secs(window, cx);
                }
                InputEvent::Change => {}
            },
        )
        .detach();

        let size_input = cx.new(|cx| InputState::new(window, cx).default_value(""));
        cx.subscribe_in(
            &size_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Focus => this.editing_size = true,
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    this.commit_size(window, cx);
                }
                InputEvent::Change => {}
            },
        )
        .detach();

        let mut page = Self {
            store: store.clone(),
            scroll: Scroll::new(cx),
            enable,
            brightness: None,
            theme_select,
            themes_cache: Vec::new(),
            last_theme: String::new(),
            save_name_input,
            secs_input,
            size_input,
            editing_secs: false,
            editing_size: false,
            tab: Tab::Theme,
            selected_card: 0,
            drafts: HashMap::new(),
            dragging_card: None,
            resizing_card: None,
            preview_focus: cx.focus_handle().tab_stop(true),
            preview_bytes: Vec::new(),
            preview_image: None,
            preview_width: 640.,
            fitting: None,
            error: None,
            visible: true,
            syncing: false,
            lease_seq: 0,
            poll_seq: 0,
        };

        if let Some(snap) = store.read(cx).snap.clone() {
            page.sync_from_snapshot(&snap, window, cx);
        }

        let store_obs = store.clone();
        cx.observe_in(&store, window, move |this, _, window, cx| {
            let state = store_obs.read(cx);
            if !super::shown(state, PageId::Lcd) {
                return;
            }
            if let Some(snap) = state.snap.clone() {
                this.sync_from_snapshot(&snap, window, cx);
            }
            cx.notify();
        })
        .detach();

        page.start_preview(cx);

        follow(&store, PageId::Lcd, cx, |this, visible, cx| {
            this.visible = visible;
            if visible {
                this.start_preview(cx);
            } else {
                this.stop_preview(cx);
                this.dragging_card = None;
                this.resizing_card = None;
            }
        });

        page
    }

    fn start_preview(&mut self, cx: &mut Context<Self>) {
        self.lease_seq += 1;
        let lease = self.lease_seq;
        self.poll_seq += 1;
        let poll = self.poll_seq;

        // Immediately request the lease if online, then renew every 4 s.
        if self.store.read(cx).online() {
            drop(self.store.read(cx).send(
                DeviceId::Lcd,
                ControlId::Preview,
                ControlValue::Bool(true),
            ));
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LEASE_RENEW).await;
                let keep = this
                    .update(cx, |this, cx| {
                        if !this.visible || this.lease_seq != lease {
                            return false;
                        }
                        if this.store.read(cx).online() {
                            drop(this.store.read(cx).send(
                                DeviceId::Lcd,
                                ControlId::Preview,
                                ControlValue::Bool(true),
                            ));
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();

        // Poll preview.jpg on a background executor so the UI thread never blocks on disk I/O.
        cx.spawn(async move |this, cx| {
            loop {
                let admin = this
                    .update(cx, |this, cx| {
                        if !this.visible || this.poll_seq != poll {
                            return None;
                        }
                        Some(
                            this.store
                                .read(cx)
                                .snap
                                .as_deref()
                                .is_some_and(|s| s.host.admin),
                        )
                    })
                    .ok()
                    .flatten();
                let Some(admin) = admin else {
                    break;
                };
                let bytes = cx
                    .background_executor()
                    .spawn(async move { read_preview_jpeg(admin) })
                    .await;
                if let Some(bytes) = bytes {
                    let _ = this.update(cx, |this, cx| {
                        if this.visible && this.poll_seq == poll && bytes != this.preview_bytes {
                            this.preview_image = Some(Arc::new(Image::from_bytes(
                                ImageFormat::Jpeg,
                                bytes.clone(),
                            )));
                            this.preview_bytes = bytes;
                            cx.notify();
                        }
                    });
                }
                cx.background_executor().timer(PREVIEW_POLL).await;
            }
        })
        .detach();
    }

    fn stop_preview(&mut self, cx: &mut Context<Self>) {
        self.lease_seq += 1;
        self.poll_seq += 1;
        if self.store.read(cx).online() {
            drop(self.store.read(cx).send(
                DeviceId::Lcd,
                ControlId::Preview,
                ControlValue::Bool(false),
            ));
        }
    }

    fn sync_from_snapshot(&mut self, snap: &Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = lcd_device(snap) else {
            return;
        };
        self.syncing = true;

        // Brightness slider (only created when core exposes `brightness`).
        if lcd_int(snap, &ControlId::Brightness).is_some() && self.brightness.is_none() {
            let store = self.store.clone();
            self.brightness = Some(cx.new(|cx| {
                HeldSlider::new(
                    store,
                    SliderSpec {
                        page: PageId::Lcd,
                        device: DeviceId::Lcd,
                        control: ControlId::Brightness,
                        label: "LCD brightness",
                        min: 0,
                        max: 100,
                    },
                    |s| lcd_int(s, &ControlId::Brightness),
                    window,
                    cx,
                )
            }));
        }

        // Theme list and active theme.
        if d.profiles != self.themes_cache {
            self.themes_cache = d.profiles.clone();
            let items: Vec<Choice> = d
                .profiles
                .iter()
                .map(|p| Choice {
                    value: p.clone(),
                    label: SharedString::from(p.clone()),
                })
                .collect();
            self.theme_select
                .update(cx, |s, cx| s.set_items(items, window, cx));
        }
        let current_theme = lcd_text(snap, &ControlId::Profile)
            .filter(|t| d.profiles.iter().any(|p| p == t))
            .or_else(|| d.profiles.first().map(String::as_str))
            .unwrap_or("")
            .to_string();
        if current_theme != self.last_theme {
            self.last_theme = current_theme.clone();
            self.drafts.clear();
            self.selected_card = 0;
        }
        if !current_theme.is_empty() {
            self.theme_select
                .update(cx, |s, cx| s.set_selected_value(&current_theme, window, cx));
        }

        // Drop card drafts once core reports matching coordinates.
        self.drafts.retain(|&idx, draft| {
            d.cards
                .get(idx)
                .is_some_and(|c| !(c.x == draft.x && c.y == draft.y && c.size == draft.size))
        });
        if !d.cards.is_empty() && self.selected_card >= d.cards.len() {
            self.selected_card = d.cards.len() - 1;
        }

        // Sync numeric inputs when not focused.
        if !self.editing_secs {
            let secs = lcd_int(snap, &ControlId::Carousel).unwrap_or(0).to_string();
            if self.secs_input.read(cx).value().as_ref() != secs {
                self.secs_input
                    .update(cx, |s, cx| s.set_value(secs, window, cx));
            }
        }
        if !self.editing_size {
            let size_text = self
                .card_at(d, self.selected_card)
                .map_or_else(String::new, |(_, _, s)| s.to_string());
            if self.size_input.read(cx).value().as_ref() != size_text {
                self.size_input
                    .update(cx, |s, cx| s.set_value(size_text, window, cx));
            }
        }

        self.syncing = false;
    }

    fn card_at(&self, d: &Device, idx: usize) -> Option<(i32, i32, u32)> {
        if let Some(o) = self.drafts.get(&idx) {
            return Some((o.x, o.y, o.size));
        }
        let c = d.cards.get(idx)?;
        Some((c.x, c.y, c.size))
    }

    fn move_card(&mut self, d: &Device, idx: usize, x: f32, y: f32, size: f32) {
        let Some(card) = d.cards.get(idx) else {
            return;
        };
        let (x, y, size) = clamp_card_move(card, x, y, size);
        self.drafts.insert(
            idx,
            CardOver {
                card: idx,
                x,
                y,
                size,
            },
        );
    }

    fn send(&mut self, id: ControlId, value: ControlValue, cx: &mut Context<Self>) {
        self.error = None;
        let reply = self.store.read(cx).send(DeviceId::Lcd, id, value);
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

    fn apply_cards(&mut self, cx: &mut Context<Self>) {
        let mut edits: Vec<CardOver> = self.drafts.values().copied().collect();
        edits.sort_by_key(|e| e.card);
        if edits.is_empty() {
            return;
        }
        self.error = None;
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            for e in edits {
                let reply = store.read_with(cx, |s, _| {
                    s.send(
                        DeviceId::Lcd,
                        ControlId::MoveCard,
                        ControlValue::Text(format!("{},{},{},{}", e.card, e.x, e.y, e.size)),
                    )
                });
                let result = reply.await;
                if let Err(err) = result {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some(err);
                        cx.notify();
                    });
                    return;
                }
            }
        })
        .detach();
    }

    fn save_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.save_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.send(ControlId::SaveProfile, ControlValue::Text(name), cx);
        self.save_name_input
            .update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn commit_secs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_secs = false;
        let raw = self.secs_input.read(cx).value().trim().to_string();
        let Ok(n) = raw.parse::<i64>() else {
            return;
        };
        let clamped = clamp_carousel_secs(n);
        self.secs_input
            .update(cx, |s, cx| s.set_value(clamped.to_string(), window, cx));
        self.send(ControlId::Carousel, ControlValue::Int(clamped), cx);
    }

    fn commit_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_size = false;
        let raw = self.size_input.read(cx).value().trim().to_string();
        let Ok(n) = raw.parse::<f32>() else {
            return;
        };
        if let Some(snap) = self.store.read(cx).snap.clone()
            && let Some(d) = lcd_device(&snap)
            && let Some((x, y, _)) = self.card_at(d, self.selected_card)
        {
            self.move_card(d, self.selected_card, x as f32, y as f32, n);
            self.size_input.update(cx, |s, cx| {
                s.set_value(
                    (n.round() as i64).clamp(MIN_SIZE, MAX_SIZE).to_string(),
                    window,
                    cx,
                )
            });
            cx.notify();
        }
    }

    fn pick_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = host::pick_image(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = task.await else {
                return;
            };
            let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if len > MAX_IMAGE_BYTES {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some("Image is larger than 8 MB.".into());
                    cx.notify();
                });
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if is_gif(&path) {
                    this.send(
                        ControlId::ImportBackground,
                        ControlValue::Text(path.to_string_lossy().into_owned()),
                        cx,
                    );
                } else {
                    let slider = cx.new(|_| {
                        SliderState::new()
                            .min(0.5)
                            .max(3.0)
                            .step(0.05)
                            .default_value(1.0)
                    });
                    cx.subscribe_in(&slider, window, |this, _, event: &SliderEvent, _, cx| {
                        if let Some(fit) = &mut this.fitting {
                            let v = match event {
                                SliderEvent::Change(r) | SliderEvent::Release(r) => r.end(),
                            };
                            fit.zoom = v;
                            cx.notify();
                        }
                    })
                    .detach();
                    this.fitting = Some(BgFit {
                        path,
                        zoom: 1.0,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        cover: true,
                        slider,
                        dragging: None,
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn render_bg_editor(&self, fit: &BgFit, online: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let w = self.preview_width.clamp(240., 680.);
        let h = preview_height(w);
        let zoom = fit.zoom;
        let ox = fit.offset_x;
        let oy = fit.offset_y;
        let object_fit = if fit.cover {
            ObjectFit::Cover
        } else {
            ObjectFit::Contain
        };
        let path_for_send = fit.path.clone();

        div()
            .id("lcd-bg-editor")
            .role(Role::Group)
            .aria_label(t("Drag the picture to position it"))
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(strong_border(cx))
            .bg(cx.theme().sidebar)
            .child(
                div()
                    .id("lcd-bg-canvas")
                    .relative()
                    .w(px(w))
                    .max_w_full()
                    .h(px(h))
                    .overflow_hidden()
                    .rounded(cx.theme().radius)
                    .bg(rgb(0x000000))
                    .border_1()
                    .border_color(strong_border(cx))
                    .cursor_move()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, _| {
                            if let Some(fit) = &mut this.fitting {
                                fit.dragging = Some(e.position);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                        if let Some(fit) = &mut this.fitting
                            && let Some(prev) = fit.dragging
                        {
                            fit.offset_x += f32::from(e.position.x - prev.x);
                            fit.offset_y += f32::from(e.position.y - prev.y);
                            fit.dragging = Some(e.position);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, _| {
                            if let Some(fit) = &mut this.fitting {
                                fit.dragging = None;
                            }
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(ox - (w * (zoom - 1.)) / 2.))
                            .top(px(oy - (h * (zoom - 1.)) / 2.))
                            .w(px(w * zoom))
                            .h(px(h * zoom))
                            .child(
                                img(fit.path.clone())
                                    .size_full()
                                    .object_fit(object_fit),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(muted(t("Zoom"), cx))
                    .child(div().w(px(180.)).child(Slider::new(&fit.slider).accessibility_label(t("Zoom")).disabled(!online)))
                    .child(
                        Button::new("lcd-bg-fill")
                            .xsmall()
                            .accessibility_label(t("Fill"))
                            .label(t("Fill"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(fit) = &mut this.fitting {
                                    fit.cover = true;
                                    fit.zoom = 1.0;
                                    fit.offset_x = 0.0;
                                    fit.offset_y = 0.0;
                                    fit.slider.update(cx, |s, cx| s.set_value(1.0, window, cx));
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("lcd-bg-fit")
                            .xsmall()
                            .accessibility_label(t("Fit"))
                            .label(t("Fit"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(fit) = &mut this.fitting {
                                    fit.cover = false;
                                    fit.zoom = 1.0;
                                    fit.offset_x = 0.0;
                                    fit.offset_y = 0.0;
                                    fit.slider.update(cx, |s, cx| s.set_value(1.0, window, cx));
                                    cx.notify();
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
                        Button::new("lcd-bg-use")
                            .primary()
                            .small()
                            .disabled(!online)
                            .accessibility_label(t("Use this image"))
                            .label(t("Use this image"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let p = path_for_send.to_string_lossy().into_owned();
                                this.fitting = None;
                                this.send(
                                    ControlId::ImportBackground,
                                    ControlValue::Text(p),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("lcd-bg-cancel")
                            .small()
                            .accessibility_label(t("Cancel"))
                            .label(t("Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fitting = None;
                                cx.notify();
                            })),
                    )
                    .child(muted(
                        t("Drag the picture to position it, slide to zoom. The panel shows what is inside the frame."),
                        cx,
                    )),
            )
    }

    fn render_preview(
        &self,
        d: &Device,
        active: bool,
        online: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let handles = self.tab == Tab::Layout && active && !d.cards.is_empty();
        let w = self.preview_width;
        let h = preview_height(w);
        let dirty = !self.drafts.is_empty();
        let sel = self.selected_card.min(d.cards.len().saturating_sub(1));

        let image_layer: AnyElement = match self.preview_image.clone() {
            Some(image) => div()
                .absolute()
                .left_0()
                .top(if handles { px(-h) } else { px(0.) })
                .w(px(w))
                .h(px(h * 2.))
                .child(img(ImageSource::Image(image)).size_full())
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().muted)
                .child(muted(t("Waiting for the preview…"), cx))
                .into_any_element(),
        };

        let mut overlay_handles = Vec::new();
        if handles {
            for (i, card) in d.cards.iter().enumerate() {
                let Some((cx_i, cy_i, size)) = self.card_at(d, i) else {
                    continue;
                };
                let (cw, ch) = drawn_size(card, size);
                let left = (cx_i as f32 / PANEL_W) * w;
                let top = (cy_i as f32 / PANEL_H) * h;
                let bw = (cw / PANEL_W) * w;
                let bh = (ch / PANEL_H) * h;
                let is_sel = i == sel;
                let label = if card.label.is_empty() {
                    card.kind.clone()
                } else {
                    card.label.clone()
                };
                overlay_handles.push(
                    div()
                        .id(SharedString::from(format!("lcd-card-{i}")))
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(bw.max(18.)))
                        .h(px(bh.max(14.)))
                        .border_1()
                        .border_color(if is_sel {
                            cx.theme().primary
                        } else {
                            strong_border(cx)
                        })
                        .bg(if is_sel {
                            cx.theme().primary.opacity(0.22)
                        } else {
                            cx.theme().background.opacity(0.35)
                        })
                        .rounded(px(3.))
                        .overflow_hidden()
                        .cursor_move()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                this.selected_card = i;
                                window.focus(&this.preview_focus, cx);
                                if let Some(snap) = this.store.read(cx).snap.clone()
                                    && let Some(d) = lcd_device(&snap)
                                    && let Some((x, y, _)) = this.card_at(d, i)
                                {
                                    let px_x = f32::from(e.position.x);
                                    let px_y = f32::from(e.position.y);
                                    this.dragging_card = Some((
                                        i,
                                        px_x - (x as f32 / PANEL_W) * w,
                                        px_y - (y as f32 / PANEL_H) * h,
                                    ));
                                }
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .px_1()
                                .text_xs()
                                .truncate()
                                .text_color(cx.theme().foreground)
                                .child(label),
                        )
                        .when(is_sel, |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!("lcd-card-grip-{i}")))
                                    .absolute()
                                    .right_0()
                                    .bottom_0()
                                    .size_3()
                                    .bg(cx.theme().primary)
                                    .cursor_nwse_resize()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(snap) = this.store.read(cx).snap.clone()
                                                && let Some(d) = lcd_device(&snap)
                                                && let Some((x, y, sz)) = this.card_at(d, i)
                                            {
                                                let (dw, _) = drawn_size(&d.cards[i], sz);
                                                let origin_x =
                                                    f32::from(e.position.x) - (dw / PANEL_W) * w;
                                                this.resizing_card = Some((i, x, y, sz, origin_x));
                                            }
                                        }),
                                    ),
                            )
                        }),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .id("lcd-preview-box")
                    .role(Role::Group)
                    .aria_label(t("LCD preview"))
                    .track_focus(&self.preview_focus)
                    .relative()
                    .w(px(w))
                    .max_w_full()
                    .h(px(h))
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(strong_border(cx))
                    .overflow_hidden()
                    .when(handles, |el| {
                        el.on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                            let step = if e.keystroke.modifiers.shift { 10. } else { 1. };
                            let (dx, dy, ds) = match e.keystroke.key.as_str() {
                                "w" => (0., -step, 0.),
                                "s" => (0., step, 0.),
                                "a" => (-step, 0., 0.),
                                "d" => (step, 0., 0.),
                                "-" => (0., 0., -step),
                                "=" | "+" => (0., 0., step),
                                _ => return,
                            };
                            if let Some(snap) = this.store.read(cx).snap.clone()
                                && let Some(d) = lcd_device(&snap)
                                && let Some((x, y, sz)) = this.card_at(d, sel)
                            {
                                this.move_card(
                                    d,
                                    sel,
                                    x as f32 + dx,
                                    y as f32 + dy,
                                    sz as f32 + ds,
                                );
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                            if let Some((i, ox, oy)) = this.dragging_card {
                                let x = ((f32::from(e.position.x) - ox) / w) * PANEL_W;
                                let y = ((f32::from(e.position.y) - oy) / h) * PANEL_H;
                                if let Some(snap) = this.store.read(cx).snap.clone()
                                    && let Some(d) = lcd_device(&snap)
                                    && let Some((_, _, sz)) = this.card_at(d, i)
                                {
                                    this.move_card(d, i, x, y, sz as f32);
                                    cx.notify();
                                }
                            } else if let Some((i, x, y, sz, origin_x)) = this.resizing_card {
                                let new_w = ((f32::from(e.position.x) - origin_x) / w) * PANEL_W;
                                if let Some(snap) = this.store.read(cx).snap.clone()
                                    && let Some(d) = lcd_device(&snap)
                                    && let Some(card) = d.cards.get(i)
                                {
                                    let (old_w, _) = drawn_size(card, sz);
                                    let new_sz =
                                        (sz as f32 * (new_w / old_w.max(1.))).max(MIN_SIZE as f32);
                                    this.move_card(d, i, x as f32, y as f32, new_sz);
                                    cx.notify();
                                }
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseUpEvent, _, _| {
                                this.dragging_card = None;
                                this.resizing_card = None;
                            }),
                        )
                    })
                    .child(image_layer)
                    .children(overlay_handles),
            )
            .when(handles, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("lcd-apply-cards")
                                .primary()
                                .small()
                                .disabled(!online || !dirty)
                                .accessibility_label(t("Apply"))
                                .label(t("Apply"))
                                .on_click(cx.listener(|this, _, _, cx| this.apply_cards(cx))),
                        )
                        .child(
                            Button::new("lcd-reset-cards")
                                .small()
                                .disabled(!dirty)
                                .accessibility_label(t("Reset"))
                                .label(t("Reset"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.drafts.clear();
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("lcd-done-cards")
                                .small()
                                .accessibility_label(t("Done"))
                                .label(t("Done"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.drafts.clear();
                                    this.tab = Tab::Theme;
                                    cx.notify();
                                })),
                        )
                        .child(muted(
                            t("Edits show on the LCD after Apply. Done drops edits not applied."),
                            cx,
                        )),
                )
            })
    }
}

impl Drop for LcdPage {
    fn drop(&mut self) {
        // Best-effort release handled by `pages::follow` on navigation; the 10 s core lease expires otherwise.
    }
}

impl Render for LcdPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let online = store.online();
        let Some(snap) = store.snap.clone() else {
            return div().into_any_element();
        };
        let admin = snap.host.admin;
        let viewport_w = f32::from(window.viewport_size().width);
        // Leave room for sidebar (188) + padding (48) + panel padding (32).
        self.preview_width = (viewport_w - 188. - 48. - 32.).clamp(280., 800.);

        let Some(d) = lcd_device(&snap) else {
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
                        .aria_label(t("Cooler LCD"))
                        .text_2xl()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("Cooler LCD")),
                )
                .child(
                    panel(t("Cooler LCD"), cx).child(muted(t("No cooler LCD reported yet."), cx)),
                );
            return self.scroll.area(t("Cooler LCD"), page).into_any_element();
        };

        let on = lcd_on(&snap);
        let failed = d.status == DeviceStatus::Failed || d.error.is_some();
        let active = on && !failed;
        let controls_ok = online && active;
        let chosen: Vec<String> = lcd_text(&snap, &ControlId::CarouselThemes)
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let save_empty = self.save_name_input.read(cx).value().trim().is_empty();
        let sel = self.selected_card.min(d.cards.len().saturating_sub(1));
        let sel_at = self.card_at(d, sel);
        let sel_card = d.cards.get(sel);

        let tabs = div()
            .id("lcd-tabs")
            .role(Role::TabList)
            .aria_label(t("LCD settings"))
            .flex()
            .flex_wrap()
            .gap_1()
            .p_1()
            .rounded(cx.theme().radius)
            .bg(cx.theme().muted)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let dir: isize = match e.keystroke.key.as_str() {
                    "right" => 1,
                    "left" => -1,
                    _ => return,
                };
                let len = Tab::ALL.len() as isize;
                let idx = Tab::ALL.iter().position(|t| *t == this.tab).unwrap_or(0) as isize;
                this.tab = Tab::ALL[((idx + dir + len) % len) as usize];
                cx.stop_propagation();
                cx.notify();
            }))
            .children(Tab::ALL.into_iter().map(|tab_id| {
                let btn = Button::new(SharedString::from(format!("lcd-tab-{tab_id:?}")))
                    .small()
                    .disabled(!controls_ok)
                    .accessibility_label(tab_id.label())
                    .label(tab_id.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab_id;
                        cx.notify();
                    }));
                if self.tab == tab_id {
                    btn.primary()
                } else {
                    btn.ghost()
                }
            }));

        let tab_body: AnyElement = match self.tab {
            Tab::Theme => div()
                .id("lcd-panel-theme")
                .role(Role::Group)
                .aria_label(t("Theme"))
                .flex()
                .flex_col()
                .gap_3()
                .when(!d.profiles.is_empty(), |el| {
                    el.child(
                        row(
                            div().flex_none().child(t("Theme")),
                            div().w(px(240.)).max_w_full().child(
                                Select::new(&self.theme_select)
                                    .accessibility_label(t("Theme"))
                                    .disabled(!controls_ok),
                            ),
                        )
                        .flex_wrap(),
                    )
                })
                .child(
                    row(
                        div().flex_none().child(t("Themes folder")),
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(muted(
                                t("After copying a theme folder in, scan to list it"),
                                cx,
                            ))
                            .child(
                                Button::new("lcd-rescan")
                                    .small()
                                    .disabled(!controls_ok)
                                    .accessibility_label(t("Rescan themes folder"))
                                    .label(t("Rescan themes folder"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.send(
                                            ControlId::Scan,
                                            ControlValue::Bool(true),
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .flex_wrap(),
                )
                .child(
                    row(
                        div().flex_none().child(t("Save theme as")),
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div().w(px(220.)).max_w_full().child(
                                    Input::new(&self.save_name_input).disabled(!controls_ok),
                                ),
                            )
                            .child(
                                Button::new("lcd-save-theme")
                                    .small()
                                    .disabled(!controls_ok || save_empty)
                                    .accessibility_label(t("Save"))
                                    .label(t("Save"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_theme(window, cx);
                                    })),
                            ),
                    )
                    .flex_wrap(),
                )
                .child(
                    row(
                        div().flex_none().child(t("Image or GIF")),
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("lcd-upload-image")
                                    .small()
                                    .disabled(!controls_ok || !admin || self.fitting.is_some())
                                    .accessibility_label(t("Upload image"))
                                    .label(t("Upload image"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.pick_image(window, cx);
                                    })),
                            )
                            .when(!admin, |el| {
                                el.child(muted(t("Needs administrator rights."), cx))
                            }),
                    )
                    .flex_wrap(),
                )
                .children(
                    self.fitting
                        .as_ref()
                        .map(|fit| self.render_bg_editor(fit, online, cx)),
                )
                .child(muted(
                    t("A png or jpg is fitted to the panel here before it is sent; a GIF should be 1600 × 720, up to 8 MB. The image is copied into the themes folder, which needs the app to run as administrator."),
                    cx,
                ))
                .into_any_element(),
            Tab::Layout => div()
                .id("lcd-panel-layout")
                .role(Role::Group)
                .aria_label(t("Layout"))
                .flex()
                .flex_col()
                .gap_3()
                .when(d.cards.is_empty(), |el| {
                    el.child(muted(t("This theme has no cards to move."), cx))
                })
                .when(!d.cards.is_empty(), |el| {
                    el.child(
                        row(
                            div().flex_none().child(t("Card")),
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .children(d.cards.iter().enumerate().map(|(i, c)| {
                                    let label = if c.label.is_empty() {
                                        c.kind.clone()
                                    } else {
                                        c.label.clone()
                                    };
                                    let btn = Button::new(SharedString::from(format!(
                                        "lcd-pick-card-{i}"
                                    )))
                                    .xsmall()
                                    .disabled(!controls_ok)
                                    .accessibility_label(label.clone())
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_card = i;
                                        cx.notify();
                                    }));
                                    if i == sel { btn.primary() } else { btn.ghost() }
                                })),
                        )
                        .flex_wrap(),
                    )
                    .child(
                        row(
                            div().flex_none().child(t("Position")),
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(
                                    sel_at.map_or_else(String::new, |(x, y, _)| {
                                        format!("x {x}   y {y}")
                                    }),
                                ))
                                .when_some(sel_card, |el, c| {
                                    let label = if c.label.is_empty() {
                                        &c.kind
                                    } else {
                                        &c.label
                                    };
                                    el.child(muted(format!("· {label}"), cx))
                                }),
                        )
                        .flex_wrap(),
                    )
                    .child(
                        row(
                            div().flex_none().child(t("Size")),
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(92.))
                                        .child(Input::new(&self.size_input).disabled(!controls_ok)),
                                )
                                .child(muted(
                                    t("Font size in pixels, 8 to 400. Drag the corner of the selected card, or press - and =."),
                                    cx,
                                )),
                        )
                        .flex_wrap(),
                    )
                    .child(
                        row(
                            div().flex_none().child(t("Move")),
                            muted(
                                t("Drag it on the preview, or click the preview and press W A S D. Shift moves 10 pixels."),
                                cx,
                            ),
                        )
                        .flex_wrap(),
                    )
                })
                .into_any_element(),
            Tab::Playback => {
                let themes = d.profiles.clone();
                let chosen_for_list = chosen.clone();
                div()
                    .id("lcd-panel-playback")
                    .role(Role::Group)
                    .aria_label(t("Playback"))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(self.brightness.clone())
                    .child(
                        row(
                            div().flex_none().child(t("Carousel seconds")),
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(92.))
                                        .child(Input::new(&self.secs_input).disabled(!controls_ok)),
                                )
                                .child(muted(t("0 is off, otherwise 5 to 3600"), cx)),
                        )
                        .flex_wrap(),
                    )
                    .child(
                        row(
                            div().flex_none().child(t("Themes in the carousel")),
                            div()
                                .id("lcd-carousel-themes")
                                .role(Role::Group)
                                .aria_label(t("Themes in the carousel"))
                                .flex()
                                .flex_wrap()
                                .gap_3()
                                .children(themes.iter().enumerate().map(|(idx, p)| {
                                    let checked = chosen_for_list.iter().any(|c| c == p);
                                    let capped = !checked && chosen_for_list.len() >= MAX_CAROUSEL;
                                    let all_themes = themes.clone();
                                    let target = p.clone();
                                    let prev_chosen = chosen_for_list.clone();
                                    Checkbox::new(SharedString::from(format!(
                                        "lcd-carousel-{idx}"
                                    )))
                                    .label(p.clone())
                                    .checked(checked)
                                    .disabled(!controls_ok || capped)
                                    .accessibility_label(p.clone())
                                    .on_click(cx.listener(move |this, next: &bool, _, cx| {
                                        let joined = all_themes
                                            .iter()
                                            .filter(|q| {
                                                if **q == target {
                                                    *next
                                                } else {
                                                    prev_chosen.iter().any(|c| c == *q)
                                                }
                                            })
                                            .cloned()
                                            .collect::<Vec<_>>()
                                            .join(",");
                                        this.send(
                                            ControlId::CarouselThemes,
                                            ControlValue::Text(joined),
                                            cx,
                                        );
                                    }))
                                })),
                        )
                        .flex_wrap(),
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
            .child(
                row(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .min_w_0()
                        .child(
                            div()
                                .id("title")
                                .role(Role::Heading)
                                .aria_label(t("Cooler LCD"))
                                .text_2xl()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t("Cooler LCD")),
                        )
                        .child(muted(
                            t("Shows themes with live values on the cooler's screen"),
                            cx,
                        )),
                    div().flex_none().w(px(220.)).child(self.enable.clone()),
                )
                .flex_wrap(),
            )
            .child(
                panel(t("LCD preview"), cx)
                    .when(failed, |p| {
                        p.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(error_line(
                                    "lcd-failed",
                                    tf(
                                        "The LCD is not working: {why}",
                                        &[("why", d.error.as_deref().unwrap_or(""))],
                                    ),
                                    cx,
                                ))
                                .child(
                                    Button::new("lcd-retry")
                                        .small()
                                        .disabled(!online)
                                        .accessibility_label(t("Retry"))
                                        .label(t("Retry"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.send(
                                                ControlId::Enable,
                                                ControlValue::Bool(true),
                                                cx,
                                            );
                                        })),
                                ),
                        )
                    })
                    .when(!failed && !on, |p| {
                        p.child(muted(
                            t("Turn on Show on the LCD above to show themes on the cooler."),
                            cx,
                        ))
                    })
                    .child(self.render_preview(d, active, online, cx)),
            )
            .child(
                panel(t("LCD settings"), cx)
                    .opacity(if active { 1. } else { 0.6 })
                    .child(tabs)
                    .child(tab_body),
            )
            .when_some(self.error.clone(), |el, e| {
                el.child(error_line(
                    "lcd-error",
                    tf("Could not change this: {why}", &[("why", &e)]),
                    cx,
                ))
            });

        self.scroll.area(t("Cooler LCD"), page).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{clamp_card_move, clamp_carousel_secs, is_gif};
    use std::path::Path;
    use sysvane_wire::LcdCard;

    #[test]
    fn clamps_card_position_and_font_size() {
        let card = LcdCard {
            kind: "value".into(),
            x: 100,
            y: 100,
            size: 100,
            w: 200,
            h: 100,
            label: "cpu_usage".into(),
        };
        assert_eq!(clamp_card_move(&card, -50., 999., 100.), (0, 620, 100));
        assert_eq!(clamp_card_move(&card, 1500., 50., 100.), (1400, 50, 100));
        assert_eq!(clamp_card_move(&card, 10., 10., 2.).2, 8);
        assert_eq!(clamp_card_move(&card, 10., 10., 999.).2, 400);
    }

    #[test]
    fn clamps_carousel_seconds_and_detects_gif() {
        assert_eq!(clamp_carousel_secs(0), 0);
        assert_eq!(clamp_carousel_secs(-4), 0);
        assert_eq!(clamp_carousel_secs(2), 5);
        assert_eq!(clamp_carousel_secs(9999), 3600);
        assert!(is_gif(Path::new("loop.GIF")));
        assert!(!is_gif(Path::new("bg.png")));
    }
}
