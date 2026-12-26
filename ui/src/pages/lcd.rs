//! Cooler LCD page matching `desktop/src/components/Lcd.tsx` and `BgEditor.tsx`.
//! Uses only existing `wire/` commands; previews `data_dir(admin)/lcd/preview.jpg` under the
//! core's 10 s preview lease (renewed every 4 s, ended on leave).

use super::PageId;
use crate::host;
use crate::i18n::{Lang, t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{
    Choice, HeldSelect, HeldSlider, HeldToggle, Scroll, SliderSpec, control, error_line, muted,
    panel, row, selected_aria,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use image::ImageDecoder as _;
use image::metadata::Orientation;
use std::collections::HashMap;
use std::io::Write as _;
use std::os::windows::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysvane_wire::{ControlId, ControlValue, Device, DeviceId, DeviceStatus, LcdCard, Snapshot};

// The panel is 1600×720; the core's preview stacks two 800×360 pictures (shown on top, bare below).
const PANEL_W: f32 = 1600.;
const PANEL_H: f32 = 720.;
const PANEL_W_U32: u32 = 1600;
const PANEL_H_U32: u32 = 720;
const MAX_WIDTH: f32 = 960.;
const MAX_THEME_NAME_LEN: usize = 40;
const MAX_PREVIEW_BYTES: u64 = 512 * 1024;
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_IMAGE_DIM: u32 = 8192;
const MAX_IMAGE_PIXELS: u64 = 36_000_000;
const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;
const JPEG_QUALITY: u8 = 92;
const MIN_SIZE: i64 = 8;
const MAX_SIZE: i64 = 400;
const MAX_CAROUSEL: usize = 16;
const LEASE_RENEW: Duration = Duration::from_secs(4);
const PREVIEW_POLL: Duration = Duration::from_millis(200);
const PENDING_PATIENCE: Duration = Duration::from_secs(3);
const STAGED_PREFIX: &str = "sysvane-lcd-bg-";
/// Keep recently staged files while running so the core's async reader always has time to open them.
const STAGED_MAX_AGE: Duration = Duration::from_secs(120);
/// Shorter grace period on exit: deletes this session's files older than 5 s without creating `tmp`.
const STAGED_EXIT_AGE: Duration = Duration::from_secs(5);
const REPARSE_POINT: u32 = 0x400;

static SESSION_STAGED: std::sync::Mutex<Vec<(PathBuf, Instant)>> =
    std::sync::Mutex::new(Vec::new());

/// User-private staging folder `%LOCALAPPDATA%\SysVane\tmp`, matching `core/src/modules/lcd/display.rs`
/// (`validate_local_image_path` + `non_admin_can_read`) without touching shared `%TEMP%`.
fn staging_dir_create() -> Result<PathBuf, String> {
    let base = sysvane_wire::data_dir(false);
    ensure_real_dir(&base)?;
    let tmp = base.join("tmp");
    ensure_real_dir(&tmp)?;
    Ok(tmp)
}

/// Returns `%LOCALAPPDATA%\SysVane\tmp` only if it already exists as a regular directory (never creates it).
fn existing_staging_dir() -> Option<PathBuf> {
    let base = sysvane_wire::data_dir(false);
    let tmp = base.join("tmp");
    let m1 = std::fs::symlink_metadata(&base).ok()?;
    let m2 = std::fs::symlink_metadata(&tmp).ok()?;
    (m1.is_dir()
        && m1.file_attributes() & REPARSE_POINT == 0
        && m2.is_dir()
        && m2.file_attributes() & REPARSE_POINT == 0)
        .then_some(tmp)
}

fn ensure_real_dir(path: &Path) -> Result<(), String> {
    if !path.exists() {
        std::fs::create_dir_all(path).map_err(|e| {
            tf(
                "Could not access the temp folder: {why}",
                &[("why", &e.to_string())],
            )
        })?;
    }
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        tf(
            "Could not access the temp folder: {why}",
            &[("why", &e.to_string())],
        )
    })?;
    if !meta.is_dir() || meta.file_attributes() & REPARSE_POINT != 0 {
        return Err(tf(
            "Could not access the temp folder: {why}",
            &[("why", "not a regular folder")],
        ));
    }
    Ok(())
}

/// Removes staged background JPEGs older than `STAGED_MAX_AGE` without creating `tmp` if absent.
pub fn cleanup_old_staged_bg() {
    let Some(dir) = existing_staging_dir() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(STAGED_PREFIX) || !name.ends_with(".jpg") {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && meta.is_file()
            && let Ok(modified) = meta.modified()
            && now.duration_since(modified).unwrap_or_default() >= STAGED_MAX_AGE
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Cleans up this session's staged files older than `STAGED_EXIT_AGE` on exit, plus any old leftovers.
fn cleanup_session_staged_on_exit() {
    if let Ok(mut list) = SESSION_STAGED.lock() {
        list.retain(|(path, at)| {
            if at.elapsed() >= STAGED_EXIT_AGE {
                let _ = std::fs::remove_file(path);
                false
            } else {
                true
            }
        });
    }
    cleanup_old_staged_bg();
}

fn forget_and_remove_staged(path: &Path) {
    if let Ok(mut list) = SESSION_STAGED.lock() {
        list.retain(|(p, _)| p != path);
    }
    let _ = std::fs::remove_file(path);
}

/// Swaps `(w, h)` for 90°/270° EXIF orientations so preview and export agree.
fn oriented_dimensions(w: u32, h: u32, orientation: Orientation) -> (u32, u32) {
    match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (h, w),
        _ => (w, h),
    }
}

/// Composites RGBA bytes onto `#000000` so transparent PNG areas become black instead of raw RGB junk.
fn blend_over_black(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4) * 3);
    for px in rgba.as_chunks::<4>().0 {
        let a = u16::from(px[3]);
        rgb.push(((u16::from(px[0]) * a + 127) / 255) as u8);
        rgb.push(((u16::from(px[1]) * a + 127) / 255) as u8);
        rgb.push(((u16::from(px[2]) * a + 127) / 255) as u8);
    }
    rgb
}

/// Adjusts pan offset so zooming keeps the point at the center of the 1600×720 panel fixed.
fn zoom_around_center(panel_dx: f32, panel_dy: f32, old_zoom: f32, new_zoom: f32) -> (f32, f32) {
    if old_zoom <= 0.0 || new_zoom <= 0.0 {
        return (panel_dx, panel_dy);
    }
    let ratio = new_zoom / old_zoom;
    (panel_dx * ratio, panel_dy * ratio)
}

/// Generation counter guarding async image pick / decode / encode tasks against stale completions.
#[derive(Default)]
struct BgPickSeq {
    current: u64,
}

impl BgPickSeq {
    fn next(&mut self) -> u64 {
        self.current += 1;
        self.current
    }

    fn invalidate(&mut self) {
        self.current += 1;
    }

    fn is_current(&self, seq: u64) -> bool {
        self.current == seq
    }
}

/// Source and destination rectangles (in pixels) for the visible overlap between a placed image
/// and the 1600×720 panel frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct CropRect {
    sx: u32,
    sy: u32,
    sw: u32,
    sh: u32,
    dx: u32,
    dy: u32,
    dw: u32,
    dh: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct BgPlacement {
    scale: f32,
    dest_x: f32,
    dest_y: f32,
    drawn_w: f32,
    drawn_h: f32,
}

fn bg_placement(
    src_w: u32,
    src_h: u32,
    cover: bool,
    zoom: f32,
    panel_dx: f32,
    panel_dy: f32,
) -> BgPlacement {
    let sw = src_w.max(1) as f32;
    let sh = src_h.max(1) as f32;
    let base = if cover {
        (PANEL_W / sw).max(PANEL_H / sh)
    } else {
        (PANEL_W / sw).min(PANEL_H / sh)
    };
    let scale = base * zoom.clamp(0.25, 4.0);
    let drawn_w = sw * scale;
    let drawn_h = sh * scale;
    let dest_x = (PANEL_W - drawn_w) / 2.0 + panel_dx;
    let dest_y = (PANEL_H - drawn_h) / 2.0 + panel_dy;
    BgPlacement {
        scale,
        dest_x,
        dest_y,
        drawn_w,
        drawn_h,
    }
}

/// Computes which part of `(src_w, src_h)` lands inside `[0..1600, 0..720]`.
/// Returns `None` when the image is dragged completely outside the frame.
fn visible_region(src_w: u32, src_h: u32, p: BgPlacement) -> Option<CropRect> {
    if src_w == 0 || src_h == 0 || p.scale <= 0.0 {
        return None;
    }
    let left = p.dest_x.max(0.0);
    let top = p.dest_y.max(0.0);
    let right = (p.dest_x + p.drawn_w).min(PANEL_W);
    let bottom = (p.dest_y + p.drawn_h).min(PANEL_H);
    if right <= left || bottom <= top {
        return None;
    }
    let sx = (((left - p.dest_x) / p.scale).floor() as i64).clamp(0, src_w as i64 - 1) as u32;
    let sy = (((top - p.dest_y) / p.scale).floor() as i64).clamp(0, src_h as i64 - 1) as u32;
    let sx_end =
        (((right - p.dest_x) / p.scale).ceil() as i64).clamp(sx as i64 + 1, src_w as i64) as u32;
    let sy_end =
        (((bottom - p.dest_y) / p.scale).ceil() as i64).clamp(sy as i64 + 1, src_h as i64) as u32;
    let dx = (left.floor() as i64).clamp(0, PANEL_W_U32 as i64 - 1) as u32;
    let dy = (top.floor() as i64).clamp(0, PANEL_H_U32 as i64 - 1) as u32;
    let dw = (right.ceil() as i64 - dx as i64).clamp(1, (PANEL_W_U32 - dx) as i64) as u32;
    let dh = (bottom.ceil() as i64 - dy as i64).clamp(1, (PANEL_H_U32 - dy) as i64) as u32;
    Some(CropRect {
        sx,
        sy,
        sw: sx_end - sx,
        sh: sy_end - sy,
        dx,
        dy,
        dw,
        dh,
    })
}

fn decode_oriented_rgb(path: &Path) -> Result<image::RgbImage, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| tf("Could not read image: {why}", &[("why", &e.to_string())]))?;
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(t("Image is larger than 8 MB.").into());
    }
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| tf("Could not read image: {why}", &[("why", &e.to_string())]))?
        .with_guessed_format()
        .map_err(|e| tf("Could not read image: {why}", &[("why", &e.to_string())]))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);

    let mut decoder = reader
        .into_decoder()
        .map_err(|e| tf("Could not read image: {why}", &[("why", &e.to_string())]))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (raw_w, raw_h) = decoder.dimensions();
    let (w, h) = oriented_dimensions(raw_w, raw_h, orientation);
    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        return Err(tf(
            "Image dimensions {w}×{h} exceed the {max}×{max} limit.",
            &[
                ("w", &w.to_string()),
                ("h", &h.to_string()),
                ("max", &MAX_IMAGE_DIM.to_string()),
            ],
        ));
    }
    if u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
        return Err(t("Image has too many pixels.").into());
    }

    let mut img = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| tf("Could not read image: {why}", &[("why", &e.to_string())]))?;
    img.apply_orientation(orientation);
    let rgba = img.into_rgba8();
    let (ow, oh) = rgba.dimensions();
    let blended = blend_over_black(rgba.as_raw());
    image::RgbImage::from_raw(ow, oh, blended)
        .ok_or_else(|| t("Encoded background image is invalid or larger than 8 MB.").into())
}

fn validate_gif_file(path: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| tf("Could not read image: {why}", &[("why", &e.to_string())]))?;
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(t("Image is larger than 8 MB.").into());
    }
    Ok(())
}

fn encode_and_stage_bg(
    src: &image::RgbImage,
    cover: bool,
    zoom: f32,
    panel_dx: f32,
    panel_dy: f32,
) -> Result<String, String> {
    let (src_w, src_h) = src.dimensions();

    let mut canvas = image::RgbImage::new(PANEL_W_U32, PANEL_H_U32);
    let placement = bg_placement(src_w, src_h, cover, zoom, panel_dx, panel_dy);
    if let Some(r) = visible_region(src_w, src_h, placement) {
        let cropped = image::imageops::crop_imm(src, r.sx, r.sy, r.sw, r.sh).to_image();
        let resized =
            image::imageops::resize(&cropped, r.dw, r.dh, image::imageops::FilterType::Triangle);
        image::imageops::overlay(&mut canvas, &resized, i64::from(r.dx), i64::from(r.dy));
    }

    let mut jpeg = Vec::with_capacity(128 * 1024);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY);
    encoder
        .encode_image(&canvas)
        .map_err(|e| tf("Could not read image: {why}", &[("why", &e.to_string())]))?;
    if jpeg.len() as u64 > MAX_IMAGE_BYTES || !jpeg.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(t("Encoded background image is invalid or larger than 8 MB.").into());
    }

    cleanup_old_staged_bg();
    let dir = staging_dir_create()?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let staged = dir.join(format!("{STAGED_PREFIX}{}-{nanos}.jpg", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .map_err(|e| {
            tf(
                "Could not access the temp folder: {why}",
                &[("why", &e.to_string())],
            )
        })?;
    if let Err(e) = file.write_all(&jpeg) {
        drop(file);
        let _ = std::fs::remove_file(&staged);
        return Err(tf(
            "Could not access the temp folder: {why}",
            &[("why", &e.to_string())],
        ));
    }
    if let Ok(mut list) = SESSION_STAGED.lock() {
        list.push((staged.clone(), Instant::now()));
    }
    Ok(staged.to_string_lossy().into_owned())
}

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

struct BgFit {
    path: PathBuf,
    /// Decoded oriented RGB pixels kept in memory so `apply_bg_fit` never decodes from disk twice.
    decoded: Arc<image::RgbImage>,
    src_w: u32,
    src_h: u32,
    zoom: f32,
    /// Pan offset in panel pixels (1600×720 space).
    panel_dx: f32,
    panel_dy: f32,
    cover: bool,
    encoding: bool,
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
    theme_select: HeldSelect,
    last_theme: String,
    save_name_input: Entity<InputState>,
    secs_input: Entity<InputState>,
    size_input: Entity<InputState>,
    editing_secs: bool,
    editing_size: bool,
    secs_pending: Option<(i64, Instant)>,
    carousel_pending: Option<(Vec<String>, Instant)>,
    tab: Tab,
    tab_focus: [FocusHandle; 3],
    selected_card: usize,
    drafts: HashMap<usize, CardOver>,
    dragging_card: Option<(usize, f32, f32)>,
    resizing_card: Option<(usize, i32, i32, u32, f32)>,
    preview_focus: FocusHandle,
    preview_bytes: Vec<u8>,
    preview_image: Option<Arc<Image>>,
    preview_width: f32,
    fitting: Option<BgFit>,
    picking: bool,
    bg_seq: BgPickSeq,
    error: Option<String>,
    visible: bool,
    syncing: bool,
    lease_seq: u64,
    poll_seq: u64,
    last_lang: Lang,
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

        let theme_select = HeldSelect::new(Vec::new(), None, window, cx);
        cx.subscribe_in(
            &theme_select.state,
            window,
            |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                if this.syncing || this.theme_select.syncing {
                    return;
                }
                if let SelectEvent::Confirm(Some(v)) = event {
                    let err_at = this
                        .store
                        .read(cx)
                        .snap
                        .as_deref()
                        .and_then(lcd_device)
                        .and_then(|d| d.error.as_deref());
                    let ticket = this.theme_select.pick(v.clone(), err_at);
                    this.error = None;
                    let reply = this.store.read(cx).send(
                        DeviceId::Lcd,
                        ControlId::Profile,
                        ControlValue::Text(v.clone()),
                    );
                    cx.spawn_in(window, async move |this, cx| {
                        let res = reply.await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.theme_select.answered(ticket, res.is_ok(), window, cx);
                            if let Err(e) = res {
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

        let save_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("Name for the shown theme")));
        cx.subscribe_in(
            &save_name_input,
            window,
            |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let cur = state.read(cx).value();
                    if cur.chars().count() > MAX_THEME_NAME_LEN {
                        let trimmed: String = cur.chars().take(MAX_THEME_NAME_LEN).collect();
                        state.update(cx, |s, cx| s.set_value(trimmed, window, cx));
                    }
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

        let last_lang = store.read(cx).lang;
        let mut page = Self {
            store: store.clone(),
            scroll: Scroll::new(cx),
            enable,
            brightness: None,
            theme_select,
            last_theme: String::new(),
            save_name_input,
            secs_input,
            size_input,
            editing_secs: false,
            editing_size: false,
            secs_pending: None,
            carousel_pending: None,
            tab: Tab::Theme,
            tab_focus: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            selected_card: 0,
            drafts: HashMap::new(),
            dragging_card: None,
            resizing_card: None,
            preview_focus: cx.focus_handle().tab_stop(true),
            preview_bytes: Vec::new(),
            preview_image: None,
            preview_width: 640.,
            fitting: None,
            picking: false,
            bg_seq: BgPickSeq::default(),
            error: None,
            visible: true,
            syncing: false,
            lease_seq: 0,
            poll_seq: 0,
            last_lang,
        };

        if let Some(snap) = store.read(cx).snap.clone() {
            let online = store.read(cx).online();
            page.sync_from_snapshot(&snap, online, window, cx);
        }

        page.start_preview(cx);

        // Single observer combining visibility transitions, language refresh, and snapshot sync.
        let store_obs = store.clone();
        cx.observe_in(&store, window, move |this, _, window, cx| {
            let state = store_obs.read(cx);
            let now_visible = super::shown(state, PageId::Lcd);
            let online = state.online();
            let lang = state.lang;
            let snap = state.snap.clone();
            if now_visible != this.visible {
                this.visible = now_visible;
                if now_visible {
                    this.start_preview(cx);
                } else {
                    this.stop_preview(cx);
                    this.dragging_card = None;
                    this.resizing_card = None;
                    this.bg_seq.invalidate();
                    this.picking = false;
                }
            }
            if !now_visible {
                return;
            }
            if lang != this.last_lang {
                this.last_lang = lang;
                this.save_name_input.update(cx, |s, cx| {
                    s.set_placeholder(t("Name for the shown theme"), window, cx);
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
        // Skip reading disk when offline or when no LCD device is reported.
        cx.spawn(async move |this, cx| {
            loop {
                let target = this
                    .update(cx, |this, cx| {
                        if !this.visible || this.poll_seq != poll {
                            return None;
                        }
                        let st = this.store.read(cx);
                        let should_read =
                            st.online() && st.snap.as_deref().and_then(lcd_device).is_some();
                        let admin = st.snap.as_deref().is_some_and(|s| s.host.admin);
                        Some((should_read, admin))
                    })
                    .ok()
                    .flatten();
                let Some((should_read, admin)) = target else {
                    break;
                };
                if should_read {
                    let bytes = cx
                        .background_executor()
                        .spawn(async move { read_preview_jpeg(admin) })
                        .await;
                    if let Some(bytes) = bytes {
                        let _ = this.update(cx, |this, cx| {
                            if this.visible && this.poll_seq == poll && bytes != this.preview_bytes
                            {
                                this.preview_image = Some(Arc::new(Image::from_bytes(
                                    ImageFormat::Jpeg,
                                    bytes.clone(),
                                )));
                                this.preview_bytes = bytes;
                                cx.notify();
                            }
                        });
                    }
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

    fn sync_from_snapshot(
        &mut self,
        snap: &Snapshot,
        online: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = lcd_device(snap) else {
            return;
        };
        let dev_err = d.error.as_deref();
        let on = lcd_on(snap);
        if !on && (self.picking || self.fitting.is_some()) {
            self.bg_seq.invalidate();
            self.picking = false;
            self.fitting = None;
        }
        self.syncing = true;

        // Brightness slider (only created when core exposes `brightness`).
        if lcd_int(snap, &ControlId::Brightness).is_some() && self.brightness.is_none() {
            let store = self.store.clone();
            self.brightness = Some(cx.new(|cx| {
                HeldSlider::new(
                    store,
                    SliderSpec::new(
                        PageId::Lcd,
                        DeviceId::Lcd,
                        ControlId::Brightness,
                        "LCD brightness",
                        0,
                        100,
                    ),
                    |s| lcd_int(s, &ControlId::Brightness),
                    window,
                    cx,
                )
            }));
        }

        // Theme list and active theme via shared HeldSelect (never resets open menu every second).
        let items: Vec<Choice> = d
            .profiles
            .iter()
            .map(|p| Choice {
                value: p.clone(),
                label: SharedString::from(p.clone()),
            })
            .collect();
        let current_theme = lcd_text(snap, &ControlId::Profile)
            .filter(|t| d.profiles.iter().any(|p| p.eq_ignore_ascii_case(t)))
            .or_else(|| d.profiles.first().map(String::as_str))
            .unwrap_or("")
            .to_string();
        if !current_theme.eq_ignore_ascii_case(&self.last_theme) {
            self.last_theme = current_theme.clone();
            self.drafts.clear();
            self.selected_card = 0;
        }
        self.theme_select.sync(
            items,
            (!current_theme.is_empty()).then_some(current_theme.as_str()),
            dev_err,
            online,
            window,
            cx,
        );

        // Clear pending carousel/secs immediately on disconnect, match, or timeout.
        let snap_carousel: Vec<String> = lcd_text(snap, &ControlId::CarouselThemes)
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if let Some((wanted, at)) = &self.carousel_pending
            && (!online || *wanted == snap_carousel || at.elapsed() >= PENDING_PATIENCE)
        {
            self.carousel_pending = None;
        }

        let snap_secs = lcd_int(snap, &ControlId::Carousel).unwrap_or(0);
        if let Some((wanted, at)) = self.secs_pending
            && (!online || wanted == snap_secs || at.elapsed() >= PENDING_PATIENCE)
        {
            self.secs_pending = None;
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
            let secs = self.secs_pending.map_or(snap_secs, |(w, _)| w).to_string();
            if self.secs_input.read(cx).value().as_ref() != secs {
                self.secs_input
                    .update(cx, |s, cx| s.set_value(secs, window, cx));
            }
        }
        if !self.editing_size {
            self.sync_size_input(d, window, cx);
        }

        self.syncing = false;
    }

    fn sync_size_input(&mut self, d: &Device, window: &mut Window, cx: &mut Context<Self>) {
        let size_text = self
            .card_at(d, self.selected_card)
            .map_or_else(String::new, |(_, _, s)| s.to_string());
        if self.size_input.read(cx).value().as_ref() != size_text {
            self.size_input
                .update(cx, |s, cx| s.set_value(size_text, window, cx));
        }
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
            // Restore current value on invalid text.
            let fallback = self
                .secs_pending
                .map(|(w, _)| w)
                .or_else(|| {
                    self.store
                        .read(cx)
                        .snap
                        .as_deref()
                        .and_then(|s| lcd_int(s, &ControlId::Carousel))
                })
                .unwrap_or(0);
            self.secs_input
                .update(cx, |s, cx| s.set_value(fallback.to_string(), window, cx));
            return;
        };
        let clamped = clamp_carousel_secs(n);
        self.secs_pending = Some((clamped, Instant::now()));
        self.secs_input
            .update(cx, |s, cx| s.set_value(clamped.to_string(), window, cx));
        self.error = None;
        let reply = self.store.read(cx).send(
            DeviceId::Lcd,
            ControlId::Carousel,
            ControlValue::Int(clamped),
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = reply.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.error = Some(e);
                    this.secs_pending = None;
                    if let Some(snap) = this.store.read(cx).snap.clone() {
                        let secs = lcd_int(&snap, &ControlId::Carousel).unwrap_or(0);
                        this.secs_input
                            .update(cx, |s, cx| s.set_value(secs.to_string(), window, cx));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn commit_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_size = false;
        let raw = self.size_input.read(cx).value().trim().to_string();
        let Ok(n) = raw.parse::<f32>() else {
            if let Some(snap) = self.store.read(cx).snap.clone()
                && let Some(d) = lcd_device(&snap)
            {
                self.sync_size_input(d, window, cx);
            }
            return;
        };
        if let Some(snap) = self.store.read(cx).snap.clone()
            && let Some(d) = lcd_device(&snap)
            && let Some((x, y, _)) = self.card_at(d, self.selected_card)
        {
            self.move_card(d, self.selected_card, x as f32, y as f32, n);
            self.sync_size_input(d, window, cx);
            cx.notify();
        }
    }

    fn pick_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking || self.fitting.is_some() {
            return;
        }
        let seq = self.bg_seq.next();
        self.picking = true;
        self.error = None;
        cx.notify();

        let task = host::pick_image(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = task.await else {
                let _ = this.update(cx, |this, cx| {
                    if this.bg_seq.is_current(seq) {
                        this.picking = false;
                        cx.notify();
                    }
                });
                return;
            };
            if is_gif(&path) {
                let check_path = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { validate_gif_file(&check_path) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if !this.bg_seq.is_current(seq) {
                        return;
                    }
                    this.picking = false;
                    match res {
                        Ok(()) => {
                            let active = this.visible
                                && this.store.read(cx).online()
                                && this.store.read(cx).snap.as_deref().is_some_and(lcd_on);
                            if active {
                                this.send(
                                    ControlId::ImportBackground,
                                    ControlValue::Text(path.to_string_lossy().into_owned()),
                                    cx,
                                );
                            }
                        }
                        Err(err) => {
                            this.error = Some(err);
                            cx.notify();
                        }
                    }
                });
                return;
            }
            let decode_path = path.clone();
            let decoded = cx
                .background_executor()
                .spawn(async move { decode_oriented_rgb(&decode_path).map(Arc::new) })
                .await;
            let decoded = match decoded {
                Ok(img) => img,
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.bg_seq.is_current(seq) {
                            this.picking = false;
                            this.error = Some(err);
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let (src_w, src_h) = decoded.dimensions();
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.bg_seq.is_current(seq) {
                    return;
                }
                this.picking = false;
                let slider = cx.new(|_| {
                    SliderState::new()
                        .min(0.5)
                        .max(4.0)
                        .step(0.05)
                        .default_value(1.0)
                });
                cx.subscribe_in(&slider, window, |this, _, event: &SliderEvent, _, cx| {
                    if let Some(fit) = &mut this.fitting {
                        let new_zoom = match event {
                            SliderEvent::Change(r) | SliderEvent::Release(r) => r.end(),
                        };
                        let (nx, ny) =
                            zoom_around_center(fit.panel_dx, fit.panel_dy, fit.zoom, new_zoom);
                        fit.panel_dx = nx;
                        fit.panel_dy = ny;
                        fit.zoom = new_zoom;
                        cx.notify();
                    }
                })
                .detach();
                this.fitting = Some(BgFit {
                    path,
                    decoded,
                    src_w,
                    src_h,
                    zoom: 1.0,
                    panel_dx: 0.0,
                    panel_dy: 0.0,
                    cover: true,
                    encoding: false,
                    slider,
                    dragging: None,
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_bg_fit(&mut self, cx: &mut Context<Self>) {
        let Some(fit) = &mut self.fitting else {
            return;
        };
        if fit.encoding {
            return;
        }
        let seq = self.bg_seq.next();
        fit.encoding = true;
        self.error = None;
        let decoded = Arc::clone(&fit.decoded);
        let cover = fit.cover;
        let zoom = fit.zoom;
        let panel_dx = fit.panel_dx;
        let panel_dy = fit.panel_dy;
        cx.notify();

        let encoded = cx
            .background_executor()
            .spawn(async move { encode_and_stage_bg(&decoded, cover, zoom, panel_dx, panel_dy) });
        cx.spawn(async move |this, cx| {
            let result = encoded.await;
            let _ = this.update(cx, |this, cx| {
                let still_valid = this.bg_seq.is_current(seq)
                    && this.visible
                    && this.fitting.is_some()
                    && this.store.read(cx).online()
                    && this.store.read(cx).snap.as_deref().is_some_and(lcd_on);
                match result {
                    Ok(staged_path) => {
                        if !still_valid {
                            forget_and_remove_staged(Path::new(&staged_path));
                            return;
                        }
                        this.fitting = None;
                        this.error = None;
                        let cleanup_path = PathBuf::from(&staged_path);
                        let reply = this.store.read(cx).send(
                            DeviceId::Lcd,
                            ControlId::ImportBackground,
                            ControlValue::Text(staged_path),
                        );
                        cx.spawn(async move |this, cx| {
                            if let Err(e) = reply.await {
                                forget_and_remove_staged(&cleanup_path);
                                let _ = this.update(cx, |this, cx| {
                                    this.error = Some(e);
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                        cx.notify();
                    }
                    Err(err) => {
                        if !this.bg_seq.is_current(seq) {
                            return;
                        }
                        if let Some(fit) = &mut this.fitting {
                            fit.encoding = false;
                        }
                        this.error = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn render_bg_editor(&self, fit: &BgFit, online: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let w = self.preview_width.clamp(240., 680.);
        let h = preview_height(w);
        let k = w / PANEL_W;
        let placement = bg_placement(
            fit.src_w,
            fit.src_h,
            fit.cover,
            fit.zoom,
            fit.panel_dx,
            fit.panel_dy,
        );
        let busy = fit.encoding;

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
                    .mx_auto()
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
                            if let Some(fit) = &mut this.fitting
                                && !fit.encoding
                            {
                                fit.dragging = Some(e.position);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                        if let Some(fit) = &mut this.fitting
                            && let Some(prev) = fit.dragging
                        {
                            let inv_k = PANEL_W / w.max(1.);
                            fit.panel_dx += f32::from(e.position.x - prev.x) * inv_k;
                            fit.panel_dy += f32::from(e.position.y - prev.y) * inv_k;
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
                    .on_mouse_up_out(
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
                            .left(px(placement.dest_x * k))
                            .top(px(placement.dest_y * k))
                            .w(px(placement.drawn_w * k))
                            .h(px(placement.drawn_h * k))
                            .child(img(fit.path.clone()).size_full().object_fit(ObjectFit::Fill)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(muted(t("Zoom"), cx))
                    .child(
                        div().w(px(180.)).child(
                            Slider::new(&fit.slider)
                                .accessibility_label(t("Zoom"))
                                .disabled(!online || busy),
                        ),
                    )
                    .child(
                        Button::new("lcd-bg-fill")
                            .xsmall()
                            .disabled(busy)
                            .accessibility_label(t("Fill"))
                            .label(t("Fill"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(fit) = &mut this.fitting {
                                    fit.cover = true;
                                    fit.zoom = 1.0;
                                    fit.panel_dx = 0.0;
                                    fit.panel_dy = 0.0;
                                    fit.slider.update(cx, |s, cx| s.set_value(1.0, window, cx));
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("lcd-bg-fit")
                            .xsmall()
                            .disabled(busy)
                            .accessibility_label(t("Fit"))
                            .label(t("Fit"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(fit) = &mut this.fitting {
                                    fit.cover = false;
                                    fit.zoom = 1.0;
                                    fit.panel_dx = 0.0;
                                    fit.panel_dy = 0.0;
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
                            .disabled(!online || busy)
                            .accessibility_label(if busy {
                                t("Encoding…")
                            } else {
                                t("Use this image")
                            })
                            .label(if busy {
                                t("Encoding…")
                            } else {
                                t("Use this image")
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.apply_bg_fit(cx))),
                    )
                    .child(
                        Button::new("lcd-bg-cancel")
                            .small()
                            .accessibility_label(t("Cancel"))
                            .label(t("Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.bg_seq.invalidate();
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
        if handles && self.preview_image.is_some() {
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
                    .mx_auto()
                    .w(px(w))
                    .max_w_full()
                    .h(px(h))
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(strong_border(cx))
                    .overflow_hidden()
                    .when(handles, |el| {
                        el.on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                            if !this.store.read(cx).online() {
                                return;
                            }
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
                                this.sync_size_input(d, window, cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, window, cx| {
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
                                    this.sync_size_input(d, window, cx);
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
                        .on_mouse_up_out(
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
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.drafts.clear();
                                    if let Some(snap) = this.store.read(cx).snap.clone()
                                        && let Some(d) = lcd_device(&snap)
                                    {
                                        this.sync_size_input(d, window, cx);
                                    }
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
        cleanup_session_staged_on_exit();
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
        let chosen: Vec<String> = self
            .carousel_pending
            .as_ref()
            .map(|(v, _)| v.clone())
            .unwrap_or_else(|| {
                lcd_text(&snap, &ControlId::CarouselThemes)
                    .unwrap_or("")
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            });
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
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if !controls_ok {
                    return;
                }
                let dir: isize = match e.keystroke.key.as_str() {
                    "right" => 1,
                    "left" => -1,
                    _ => return,
                };
                let len = Tab::ALL.len() as isize;
                let idx = Tab::ALL.iter().position(|t| *t == this.tab).unwrap_or(0) as isize;
                let next_i = ((idx + dir + len) % len) as usize;
                this.tab = Tab::ALL[next_i];
                window.focus(&this.tab_focus[next_i], cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .children(Tab::ALL.into_iter().enumerate().map(|(i, tab_id)| {
                let active = self.tab == tab_id;
                let focus = self.tab_focus[i].clone();
                let btn = Button::new(SharedString::from(format!("lcd-tab-{tab_id:?}")))
                    .small()
                    .role(Role::Tab)
                    .track_focus(&self.tab_focus[i])
                    .tab_stop(active && controls_ok)
                    .disabled(!controls_ok)
                    .selected(active)
                    .accessibility_label(selected_aria(tab_id.label(), active))
                    .label(tab_id.label())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&focus, cx);
                        this.tab = tab_id;
                        cx.notify();
                    }));
                if active { btn.primary() } else { btn.ghost() }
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
                                Select::new(&self.theme_select.state)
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
                                    Input::new(&self.save_name_input)
                                        .aria_label(t("Theme name"))
                                        .disabled(!controls_ok),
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
                                    .disabled(
                                        !controls_ok
                                            || !admin
                                            || self.picking
                                            || self.fitting.is_some(),
                                    )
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
                                    let active = i == sel;
                                    let btn = Button::new(SharedString::from(format!(
                                        "lcd-pick-card-{i}"
                                    )))
                                    .xsmall()
                                    .disabled(!controls_ok)
                                    .selected(active)
                                    .accessibility_label(selected_aria(&label, active))
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.selected_card = i;
                                        if let Some(snap) = this.store.read(cx).snap.clone()
                                            && let Some(d) = lcd_device(&snap)
                                        {
                                            this.sync_size_input(d, window, cx);
                                        }
                                        cx.notify();
                                    }));
                                    if active { btn.primary() } else { btn.ghost() }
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
                                    div().w(px(92.)).child(
                                        Input::new(&self.size_input)
                                            .aria_label(t("Size"))
                                            .disabled(!controls_ok),
                                    ),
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
                                    div().w(px(92.)).child(
                                        Input::new(&self.secs_input)
                                            .aria_label(t("Carousel seconds"))
                                            .disabled(!controls_ok),
                                    ),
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
                                        let base = this
                                            .carousel_pending
                                            .as_ref()
                                            .map(|(v, _)| v.clone())
                                            .unwrap_or_else(|| prev_chosen.clone());
                                        let updated: Vec<String> = all_themes
                                            .iter()
                                            .filter(|q| {
                                                if **q == target {
                                                    *next
                                                } else {
                                                    base.iter().any(|c| c == *q)
                                                }
                                            })
                                            .cloned()
                                            .collect();
                                        let joined = updated.join(",");
                                        this.carousel_pending = Some((updated, Instant::now()));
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
    use super::{
        CropRect, bg_placement, clamp_card_move, clamp_carousel_secs, is_gif, visible_region,
    };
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

    #[test]
    fn computes_crop_region_for_fill_fit_pan_and_offscreen() {
        // Fill a 1600×1600 square onto 1600×720: center vertical crop of 720 rows.
        let fill = bg_placement(1600, 1600, true, 1.0, 0.0, 0.0);
        assert_eq!(
            visible_region(1600, 1600, fill),
            Some(CropRect {
                sx: 0,
                sy: 440,
                sw: 1600,
                sh: 720,
                dx: 0,
                dy: 0,
                dw: 1600,
                dh: 720,
            })
        );

        // Fit a 1600×1600 square onto 1600×720: 720×720 centered horizontally.
        let fit = bg_placement(1600, 1600, false, 1.0, 0.0, 0.0);
        assert_eq!(
            visible_region(1600, 1600, fit),
            Some(CropRect {
                sx: 0,
                sy: 0,
                sw: 1600,
                sh: 1600,
                dx: 440,
                dy: 0,
                dw: 720,
                dh: 720,
            })
        );

        // Panned halfway off the left edge.
        let panned = bg_placement(1600, 720, true, 1.0, -800.0, 0.0);
        assert_eq!(
            visible_region(1600, 720, panned),
            Some(CropRect {
                sx: 800,
                sy: 0,
                sw: 800,
                sh: 720,
                dx: 0,
                dy: 0,
                dw: 800,
                dh: 720,
            })
        );

        // Dragged completely outside the panel frame.
        let away = bg_placement(1600, 720, true, 1.0, 5000.0, 0.0);
        assert_eq!(visible_region(1600, 720, away), None);
    }

    #[test]
    fn handles_exif_dimensions_alpha_blend_pick_seq_and_center_zoom() {
        use super::{BgPickSeq, blend_over_black, oriented_dimensions, zoom_around_center};
        use image::metadata::Orientation;

        assert_eq!(
            oriented_dimensions(4000, 3000, Orientation::Rotate90),
            (3000, 4000)
        );
        assert_eq!(
            oriented_dimensions(4000, 3000, Orientation::Rotate270FlipH),
            (3000, 4000)
        );
        assert_eq!(
            oriented_dimensions(4000, 3000, Orientation::Rotate180),
            (4000, 3000)
        );

        // Fully transparent white pixel blends to pure black; 50% white blends near 128.
        let rgb = blend_over_black(&[255, 255, 255, 0, 255, 255, 255, 128]);
        assert_eq!(&rgb[..3], &[0, 0, 0]);
        assert!((127..=129).contains(&rgb[3]));

        // Generation counter invalidates older async tasks.
        let mut seq = BgPickSeq::default();
        let a = seq.next();
        assert!(seq.is_current(a));
        let b = seq.next();
        assert!(!seq.is_current(a));
        assert!(seq.is_current(b));
        seq.invalidate();
        assert!(!seq.is_current(b));

        // Zooming 2× doubles offset from panel center so the centered pixel stays pinned.
        assert_eq!(zoom_around_center(100.0, -50.0, 1.0, 2.0), (200.0, -100.0));
    }
}
