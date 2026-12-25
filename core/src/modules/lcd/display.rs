//! The LCD as the module host sees it: the settings the Displays page changes, the themes on disk, and
//! the render thread. It is OFF until the owner switches it on (`lcd.toml`, `enabled = false`): while off,
//! nothing opens the device, no thread runs and no snapshot is requested.
//!
//! Threads: the host thread runs `Lcd` (the 150 ms resend and the guard); a render thread owns the
//! `Renderer`, reads snapshots from the hub and pushes finished JPEGs into the `Frames` slot, so drawing
//! never delays a resend. Values older than `STALE` show as "--". The thread runs while the LCD is on or a
//! preview is wanted; only `Enable` opens the device.
//!
//! Files: everything is in `%ProgramData%\SysVane\lcd`, made admin-only by `system::trust`. Import and export are out
//! of scope: an administrator places a theme folder in `lcd/themes`, then `Scan` lists it. There is no
//! command that takes a path from the UI and reads it with the core's rights (confused deputy); `Background` and
//! `Profile` take names relative to that folder only.
//!
//! shortcut: while on, the hub keeps one full sampler alive for the values (about what one open UI window
//! costs). A light CPU/GPU/RAM-only sampler would cut that; build it if background RAM with the LCD on matters.

use super::frame::Transport;
use super::render::{Clock, Renderer, Values};
use super::theme::{self, Loaded, MAX_IMAGE_BYTES};
use super::{Frames, Heartbeat, Lcd};
use crate::modules::device::{CapabilityKind, CapabilitySnapshot, LcdCaps, StableId};
use crate::modules::{DeviceDriver, config};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use sysvane_wire::{Control, ControlId, ControlValue, DeviceId};

/// Hands out a fresh receiver of snapshot lines (the hub's `subscribe`).
pub type Feed = Arc<dyn Fn() -> Receiver<Arc<str>> + Send + Sync>;

/// A reading older than this is not shown as live.
const STALE: Duration = Duration::from_secs(3);
const MAX_THEMES: usize = 64;
const MAX_CAROUSEL: usize = 16;
/// A `Preview` command keeps the preview on this long; the UI repeats it about every 4 s.
const PREVIEW_LEASE: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub enabled: bool,
    pub theme: String,
    pub brightness: u8,
    /// Seconds between themes; 0 is off.
    pub carousel_secs: u32,
    pub carousel: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            theme: "Dark".into(),
            brightness: 100,
            carousel_secs: 0,
            carousel: Vec::new(),
        }
    }
}

impl Config {
    /// A saved file is data from disk: out-of-range values fall back, never apply.
    fn checked(mut self) -> Self {
        let d = Self::default();
        if self.brightness > 100 {
            self.brightness = d.brightness;
        }
        if self.carousel_secs != 0 && !(5..=3600).contains(&self.carousel_secs) {
            self.carousel_secs = 0;
        }
        self.carousel.truncate(MAX_CAROUSEL);
        self
    }
}

#[derive(Clone)]
pub struct Dirs {
    /// The folder `system::trust::prepare_data` makes trusted before anything is read or written. None in tests.
    pub lcd: Option<PathBuf>,
    pub config: PathBuf,
    pub themes: PathBuf,
    pub preview: PathBuf,
}

impl Dirs {
    /// Everything lives in `%ProgramData%\SysVane\lcd`, an administrator-only folder (see `system::trust`).
    pub fn system() -> Self {
        let lcd = config::dir()
            .parent()
            .map_or_else(PathBuf::new, PathBuf::from)
            .join("lcd");
        Self {
            config: lcd.join("lcd.toml"),
            themes: lcd.join("themes"),
            preview: lcd.join("preview.jpg"),
            lcd: Some(lcd),
        }
    }
}

/// A folder name for a saved theme: no path characters, no device names.
/// The folder in the themes folder that holds the picked background; it is not a theme.
const IMPORTED: &str = "imported";

pub fn valid_name(s: &str) -> bool {
    let ok = !s.is_empty()
        && s.chars().count() <= 40
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        && s == s.trim();
    let up = s.to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&up.as_str())
        || ((up.starts_with("COM") || up.starts_with("LPT")) && up.len() == 4);
    ok && !device
}

/// What the render thread shows when the last snapshot is too old or missing.
fn fresh(last: Option<(Values, Instant)>, now: Instant) -> Values {
    match last {
        Some((v, at)) if now.duration_since(at) <= STALE => v,
        _ => Values::default(),
    }
}

enum Ctl {
    Load(Loaded),
    Brightness(u8),
    Preview(bool),
    Move(usize, i32, i32, Option<f32>),
}

struct Worker {
    tx: Sender<Ctl>,
    thread: JoinHandle<()>,
}

impl Worker {
    fn stop(self) {
        let Self { tx, thread } = self;
        drop(tx);
        let _ = thread.join();
    }
}

struct Run {
    rx: Receiver<Ctl>,
    feed: Feed,
    frames: Frames,
    first: Loaded,
    brightness: u8,
    preview: bool,
    preview_path: PathBuf,
    error: Arc<Mutex<Option<String>>>,
    beat: Heartbeat,
    bounds: Arc<Mutex<Vec<(u32, u32)>>>,
}

fn run(a: Run) {
    let Run {
        rx,
        feed,
        frames,
        first,
        mut brightness,
        mut preview,
        preview_path,
        error,
        beat,
        bounds,
    } = a;
    let mut reported: Option<String> = None;
    let mut report = |r: Result<(), String>| match r {
        Ok(()) => reported = None,
        Err(e) if reported.as_ref() != Some(&e) => {
            *error.lock().unwrap() = Some(e.clone());
            reported = Some(e);
        }
        Err(_) => {}
    };
    let mut renderer = build(first, brightness, preview, &mut report);
    let mut snaps = feed();
    let mut last: Option<(Values, Instant)> = None;
    let mut wrote_preview = false;
    let mut preview_err: Option<String> = None;
    loop {
        let wait = if renderer.as_ref().is_some_and(Renderer::is_animated) {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(250)
        };
        beat.beat();
        let mut next = match rx.recv_timeout(wait) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        while let Some(c) = next.take() {
            match c {
                Ctl::Load(l) => {
                    renderer = build(l, brightness, preview, &mut report);
                }
                Ctl::Brightness(b) => {
                    brightness = b;
                    if let Some(r) = &mut renderer {
                        r.set_brightness(b);
                    }
                }
                Ctl::Preview(on) => {
                    preview = on;
                    if !on {
                        let _ = std::fs::remove_file(&preview_path);
                        wrote_preview = false;
                    }
                    if let Some(r) = &mut renderer {
                        r.set_preview(on);
                    }
                }
                Ctl::Move(card, x, y, size) => {
                    if let Some(r) = &mut renderer {
                        report(r.move_card(card, x, y, size));
                    }
                }
            }
            next = rx.try_recv().ok();
        }
        loop {
            match snaps.try_recv() {
                Ok(line) => {
                    if let Some(v) = Values::from_line(&line) {
                        last = Some((v, Instant::now()));
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    snaps = feed(); // the hub dropped a reader that fell behind
                    break;
                }
            }
        }
        if let Some(r) = &mut renderer {
            let now = Instant::now();
            report(r.update(&fresh(last, now), &Clock::now(), now, &frames));
            if bounds.lock().unwrap().as_slice() != r.bounds() {
                *bounds.lock().unwrap() = r.bounds().to_vec();
            }
            if let Some(p) = r.take_preview() {
                match config::write_atomic(&preview_path, &p) {
                    Ok(()) => {
                        wrote_preview = true;
                        preview_err = None;
                    }
                    Err(e) if preview_err.as_deref() != Some(e.as_str()) => {
                        crate::system::log::error(&format!("LCD preview: {e}"));
                        preview_err = Some(e);
                    }
                    Err(_) => {}
                }
            }
        }
    }
    if wrote_preview {
        let _ = std::fs::remove_file(&preview_path);
    }
}

pub struct Display<T: Transport> {
    id: DeviceId,
    lcd: Lcd<T>,
    frames: Frames,
    feed: Feed,
    dirs: Dirs,
    cfg: Config,
    /// Built-in themes first, then folders found in the themes folder.
    themes: Vec<String>,
    /// The theme on screen: a loaded one, possibly with cards moved or a new background.
    current: Loaded,
    worker: Option<Worker>,
    error: Arc<Mutex<Option<String>>>,
    preview: bool,
    /// The preview is a lease: it ends when this passes, so a UI that died cannot leave the renderer running.
    preview_until: Option<Instant>,
    carousel_at: Instant,
    carousel_next: usize,
    beat: Heartbeat,
    bounds: Arc<Mutex<Vec<(u32, u32)>>>,
    /// False when the LCD folder failed its checks: nothing is read or written there and the LCD stays off.
    trusted: bool,
}

fn builtin(name: &str) -> Option<Loaded> {
    theme::builtin()
        .into_iter()
        .find(|t| t.name == name)
        .map(|theme| Loaded { theme, file: None })
}

impl<T: Transport> Display<T> {
    pub fn new(id: DeviceId, transport: T, feed: Feed, dirs: Dirs) -> Self {
        let cfg = Config::default();
        let beat = Heartbeat::new();
        let frames = Frames::default();
        let mut lcd = Lcd::new(id, transport, frames.clone()).with_heartbeat(beat.clone());
        lcd.set_enabled(false);
        let current = Loaded {
            theme: theme::builtin()
                .into_iter()
                .next()
                .expect("a built-in theme"),
            file: None,
        };
        Self {
            id,
            lcd,
            frames,
            feed,
            dirs,
            cfg,
            themes: Vec::new(),
            current,
            worker: None,
            error: Arc::default(),
            preview: false,
            preview_until: None,
            carousel_at: Instant::now(),
            carousel_next: 0,
            beat,
            bounds: Arc::default(),
            trusted: true,
        }
    }

    fn scan(&mut self) {
        let mut names: Vec<String> = theme::builtin().into_iter().map(|t| t.name).collect();
        let found = std::fs::read_dir(&self.dirs.themes).into_iter().flatten();
        for e in found.flatten().filter(|e| e.path().is_dir()) {
            let name = e.file_name().to_string_lossy().into_owned();
            if names.len() >= MAX_THEMES
                || name == IMPORTED
                || !valid_name(&name)
                || names.contains(&name)
            {
                continue;
            }
            match theme::load(&e.path()) {
                Ok(_) => names.push(name),
                Err(err) => crate::system::log::error(&format!("LCD theme '{name}': {err}")),
            }
        }
        self.themes = names;
    }

    fn resolve(&self, name: &str) -> Result<Loaded, String> {
        if !self.themes.iter().any(|t| t == name) {
            return Err(format!("no theme named '{name}'"));
        }
        let mut l = match builtin(name) {
            Some(l) => l,
            None => theme::load(&self.dirs.themes.join(name))?,
        };
        l.theme.name = name.to_owned(); // the list shows folder names
        Ok(l)
    }

    fn save(&self) -> Result<(), String> {
        config::save(&self.dirs.config, &self.cfg)
    }

    fn send(&self, c: Ctl) {
        if let Some(w) = &self.worker {
            let _ = w.tx.send(c);
        }
    }

    fn start_worker(&mut self) {
        let (tx, rx) = channel();
        let run_args = Run {
            rx,
            feed: self.feed.clone(),
            frames: self.frames.clone(),
            first: self.current.clone(),
            brightness: self.cfg.brightness,
            preview: self.preview,
            preview_path: self.dirs.preview.clone(),
            error: self.error.clone(),
            beat: self.beat.clone(),
            bounds: self.bounds.clone(),
        };
        let thread = std::thread::spawn(move || run(run_args));
        self.worker = Some(Worker { tx, thread });
    }

    /// The render thread runs while the LCD is on or a preview is wanted; only `Enable` opens the device.
    fn sync_worker(&mut self) {
        let want = self.cfg.enabled || self.preview;
        if want && self.worker.is_none() {
            self.beat.beat();
            self.start_worker();
        } else if !want && let Some(w) = self.worker.take() {
            w.stop();
        }
    }

    /// Off always takes effect first; a failed save is reported after. On is kept only if it can be saved.
    fn enable(&mut self, on: bool, persist: bool) -> Result<(), String> {
        // Who turned it on is the first question when a device is touched; the log answers it.
        crate::system::log::info(&format!(
            "LCD {} {}",
            if on { "enabled" } else { "disabled" },
            if persist {
                "by command"
            } else {
                "from lcd.toml at start"
            }
        ));
        if on && persist {
            config::save(
                &self.dirs.config,
                &Config {
                    enabled: true,
                    ..self.cfg.clone()
                },
            )?;
        }
        self.cfg.enabled = on;
        self.lcd.set_enabled(on);
        self.sync_worker();
        if !on && persist { self.save() } else { Ok(()) }
    }

    fn set_preview(&mut self, on: bool) {
        self.preview = on;
        self.preview_until = on.then(|| Instant::now() + PREVIEW_LEASE);
        self.send(Ctl::Preview(on));
        self.sync_worker();
    }

    fn pick(&mut self, name: &str) -> Result<(), String> {
        self.current = self.resolve(name)?;
        self.carousel_at = Instant::now();
        self.send(Ctl::Load(self.current.clone()));
        Ok(())
    }

    fn save_as(&mut self, name: &str) -> Result<(), String> {
        if !valid_name(name) || builtin(name).is_some() || name == IMPORTED {
            return Err(
                "a theme name is letters, digits, space, - or _, and not a built-in's".into(),
            );
        }
        if !self.themes.iter().any(|t| t == name) && self.themes.len() >= MAX_THEMES {
            return Err("too many themes".into());
        }
        let dir = self.dirs.themes.join(name);
        let mut t = self.current.theme.clone();
        t.name = name.to_owned();
        if let Some(f) = &self.current.file {
            use std::io::Read;
            let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("png");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let copy = format!("bg.{}", ext.to_ascii_lowercase());
            let to = dir.join(&copy);
            // Saving a theme under its own name: the file is already there.
            let same = to
                .canonicalize()
                .is_ok_and(|d| Some(d) == f.canonicalize().ok());
            if !same {
                let mut bytes = Vec::new();
                std::fs::File::open(f)
                    .map_err(|e| e.to_string())?
                    .take(MAX_IMAGE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if bytes.len() as u64 > MAX_IMAGE_BYTES {
                    return Err("background file is larger than 8 MB".into());
                }
                config::write_atomic(&to, &bytes)?;
            }
            t.background.file = Some(copy);
        }
        t.validate()?;
        let text = toml::to_string(&t).map_err(|e| e.to_string())?;
        config::write_atomic(&dir.join("theme.toml"), text.as_bytes())?;
        self.scan();
        self.cfg.theme = name.to_owned();
        self.save()?;
        self.current = theme::load(&dir)?;
        Ok(())
    }

    fn background(&mut self, rel: &str) -> Result<(), String> {
        let path = theme::inside(&self.dirs.themes, rel)?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        let kind = match ext.as_deref() {
            Some("png" | "jpg" | "jpeg") => theme::BgKind::Image,
            Some("gif") => theme::BgKind::Gif,
            _ => return Err("a background is a png, jpg or gif".into()),
        };
        let len = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
        if len > MAX_IMAGE_BYTES {
            return Err("background file is larger than 8 MB".into());
        }
        let mut t = self.current.theme.clone();
        t.background = theme::Background {
            kind,
            color: None,
            color2: None,
            file: Some(rel.to_owned()),
        };
        t.validate()?;
        self.current = Loaded {
            theme: t,
            file: Some(path),
        };
        self.send(Ctl::Load(self.current.clone()));
        Ok(())
    }

    /// Copies an image the user picked into the themes folder and shows it. The path comes from the UI, so the file is checked here:
    /// a local drive path without links or alternate streams, a png/jpg/gif by name and by its first bytes, a regular file, at most 8 MB.
    fn import_background(&mut self, from: &str) -> Result<(), String> {
        use std::io::Read;
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const REPARSE_POINT: u32 = 0x400;
        let p = validate_local_image_path(from)?;
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "gif"))
            .ok_or("a background is a png, jpg or gif")?;
        // Open without following reparse points so an elevated core cannot be tricked through a symlink.
        let f = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&p)
            .map_err(|e| e.to_string())?;
        let meta = f.metadata().map_err(|e| e.to_string())?;
        if meta.file_attributes() & REPARSE_POINT != 0 || !meta.is_file() {
            return Err("pick a regular file, not a link or folder".into());
        }
        if crate::ipc::access::is_elevated() {
            non_admin_can_read(&f)?;
        }
        let mut bytes = Vec::new();
        f.take(MAX_IMAGE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return Err("background file is larger than 8 MB".into());
        }
        let magic = [&[0x89, b'P', b'N', b'G'][..], &[0xff, 0xd8, 0xff], b"GIF8"];
        if !magic.iter().any(|m| bytes.starts_with(m)) {
            return Err("the file is not a png, jpg or gif".into());
        }
        let rel = format!("{IMPORTED}/bg.{ext}");
        config::write_atomic(&self.dirs.themes.join(&rel), &bytes)?;
        self.background(&rel)
    }

    fn move_card(&mut self, spec: &str) -> Result<(), String> {
        const USAGE: &str = "a move is \"card,x,y\" or \"card,x,y,size\"";
        let p: Vec<&str> = spec.split(',').map(str::trim).collect();
        if !(3..=4).contains(&p.len()) {
            return Err(USAGE.into());
        }
        let int = |s: &str| s.parse::<i32>().map_err(|_| USAGE.to_owned());
        let (card, x, y) = (int(p[0])?, int(p[1])?, int(p[2])?);
        // The size is a font size; the theme's own range check refuses one out of 8 to 400.
        let size = p
            .get(3)
            .map(|s| s.parse::<f32>().map_err(|_| USAGE.to_owned()))
            .transpose()?;
        let card = usize::try_from(card).map_err(|_| "no such card")?;
        self.current.theme = self.current.theme.with_card_at(card, x, y, size)?;
        self.send(Ctl::Move(card, x, y, size));
        Ok(())
    }

    fn carousel_themes(&mut self, list: &str) -> Result<(), String> {
        let names: Vec<String> = list
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        // The command line is 512 bytes, so a longer list could not be sent anyway.
        if list.len() > 400
            || names.len() > MAX_CAROUSEL
            || names.iter().any(|n| !self.themes.contains(n))
        {
            return Err("the carousel lists up to 16 existing themes".into());
        }
        self.cfg.carousel = names;
        self.carousel_next = 0;
        self.save()
    }

    fn advance_carousel(&mut self) {
        let c = &self.cfg;
        let due = c.carousel_secs > 0
            && c.carousel.len() > 1
            && self.worker.is_some()
            && self.carousel_at.elapsed() >= Duration::from_secs(c.carousel_secs.into());
        if !due {
            return;
        }
        let name = c.carousel[self.carousel_next % c.carousel.len()].clone();
        self.carousel_next += 1;
        if let Err(e) = self.pick(&name) {
            crate::system::log::error(&format!("LCD carousel: {e}"));
        }
        self.carousel_at = Instant::now();
    }
}

impl<T: Transport> Drop for Display<T> {
    fn drop(&mut self) {
        if let Some(w) = self.worker.take() {
            w.stop();
        }
    }
}

impl<T: Transport> DeviceDriver for Display<T> {
    fn id(&self) -> DeviceId {
        self.id
    }

    fn stable_id(&self) -> StableId {
        StableId::new("usb:87ad:70db")
    }

    fn declared_capabilities(&self) -> &'static [CapabilityKind] {
        &[CapabilityKind::Lcd]
    }

    fn name(&self) -> String {
        self.lcd.name()
    }

    fn model(&self) -> Option<String> {
        self.lcd.model()
    }

    fn start(&mut self) -> Result<(), String> {
        // The data folder around the LCD's own must be trusted before anything is read or written (the log ran
        // the same check at start; it is idempotent).
        if let Some(lcd) = &self.dirs.lcd
            && let Err(e) = lcd.parent().map_or(Ok(()), |root| {
                crate::system::trust::prepare(root, &crate::system::trust::FOLDERS)
            })
        {
            // Nothing is read or written in an untrusted folder: the built-in themes only, and the LCD stays off.
            self.trusted = false;
            self.themes = theme::builtin().into_iter().map(|t| t.name).collect();
            return Err(format!(
                "the LCD folder is not trusted, so the LCD is off: {e}"
            ));
        }
        self.cfg = config::load::<Config>(&self.dirs.config).checked();
        self.scan();
        let wanted = self.cfg.theme.clone();
        match self.resolve(&wanted) {
            Ok(l) => self.current = l,
            Err(e) => {
                crate::system::log::error(&format!("LCD theme: {e}; using the first built-in"))
            }
        }
        if self.cfg.enabled {
            self.enable(true, false)?;
        }
        Ok(())
    }

    fn controls(&self) -> Vec<Control> {
        let c = |id, value| Control { id, value };
        vec![
            c(ControlId::Enable, ControlValue::Bool(self.cfg.enabled)),
            c(
                ControlId::Brightness,
                ControlValue::Int(self.cfg.brightness.into()),
            ),
            c(
                ControlId::Profile,
                ControlValue::Text(self.current.theme.name.clone()),
            ),
            c(
                ControlId::Carousel,
                ControlValue::Int(self.cfg.carousel_secs.into()),
            ),
            c(
                ControlId::CarouselThemes,
                ControlValue::Text(self.cfg.carousel.join(",")),
            ),
            c(ControlId::Preview, ControlValue::Bool(self.preview)),
        ]
    }

    fn snapshot_caps(&self) -> CapabilitySnapshot {
        let bounds = self.bounds.lock().unwrap().clone();
        let known = bounds.len() == self.current.theme.cards.len();
        let cards = self
            .current
            .theme
            .cards
            .iter()
            .enumerate()
            .take(theme::MAX_CARDS)
            .map(|(i, c)| sysvane_wire::LcdCard {
                kind: c.kind.label().to_owned(),
                x: c.x,
                y: c.y,
                size: c.size as u32,
                w: if known { bounds[i].0 } else { 0 },
                h: if known { bounds[i].1 } else { 0 },
                label: match (c.kind, c.source) {
                    (theme::CardKind::Value, Some(s)) => s.label().to_owned(),
                    _ => c
                        .text
                        .clone()
                        .unwrap_or_default()
                        .chars()
                        .take(24)
                        .collect(),
                },
            })
            .collect();
        CapabilitySnapshot {
            profiles: self.themes.clone(),
            lcd: Some(LcdCaps { cards }),
            ..Default::default()
        }
    }

    fn wake(&self) -> Option<Duration> {
        self.worker.is_some().then(|| self.lcd.wake()).flatten()
    }

    fn clear_error(&self) -> bool {
        self.trusted && self.lcd.clear_error()
    }

    fn tick(&mut self) -> Result<(), String> {
        if let Some(e) = self.error.lock().unwrap().take() {
            return Err(e);
        }
        if self.preview && self.preview_until.is_some_and(|t| Instant::now() >= t) {
            self.set_preview(false);
        }
        self.advance_carousel();
        self.lcd.tick()
    }

    fn set(&mut self, control: ControlId, value: ControlValue) -> Result<(), String> {
        use ControlValue::{Bool, Int, Text};
        let off = matches!(
            (control, &value),
            (ControlId::Enable | ControlId::Preview, Bool(false))
        );
        if !self.trusted && !off {
            return Err("the LCD folder is not trusted; see the log".into());
        }
        match (control, value) {
            (ControlId::Enable, Bool(on)) => self.enable(on, self.trusted),
            (ControlId::Brightness, Int(n @ 0..=100)) => {
                self.cfg.brightness = n as u8;
                self.send(Ctl::Brightness(n as u8));
                self.save()
            }
            (ControlId::Profile, Text(name)) => {
                self.pick(&name)?;
                self.cfg.theme = name;
                self.save()
            }
            (ControlId::SaveProfile, Text(name)) => self.save_as(&name),
            (ControlId::Scan, Bool(true)) => {
                self.scan();
                Ok(())
            }
            (ControlId::Carousel, Int(n)) if n == 0 || (5..=3600).contains(&n) => {
                self.cfg.carousel_secs = n as u32;
                self.carousel_at = Instant::now();
                self.save()
            }
            (ControlId::CarouselThemes, Text(list)) => self.carousel_themes(&list),
            (ControlId::Background, Text(rel)) => self.background(&rel),
            (ControlId::ImportBackground, Text(from)) => self.import_background(&from),
            (ControlId::MoveCard, Text(spec)) => self.move_card(&spec),
            (ControlId::Preview, Bool(on)) => {
                self.set_preview(on);
                Ok(())
            }
            _ => Err("the LCD does not take this control or value".to_owned()),
        }
    }

    fn reapply(&mut self) -> Result<(), String> {
        self.lcd.reapply()
    }
}

fn validate_local_image_path(from: &str) -> Result<PathBuf, String> {
    use std::os::windows::fs::MetadataExt;
    use std::path::{Component, Path, Prefix};
    const REPARSE_POINT: u32 = 0x400;
    if from.starts_with('\\') || from.starts_with('/') {
        return Err("pick a file on a local drive".into());
    }
    let p = Path::new(from);
    let mut comps = p.components();
    let drive = match (comps.next(), comps.next()) {
        (Some(Component::Prefix(pre)), Some(Component::RootDir)) => match pre.kind() {
            Prefix::Disk(d) => d,
            _ => return Err("pick a file on a local drive".into()),
        },
        _ => return Err("pick a file on a local drive".into()),
    };
    if from.get(2..).is_some_and(|rest| rest.contains(':')) {
        return Err("pick a file on a local drive".into());
    }
    let rest: Vec<_> = comps.collect();
    if rest.is_empty()
        || rest
            .iter()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("pick a file on a local drive".into());
    }
    // Check every ancestor directory from the drive root down to the parent for reparse points (junctions/symlinks).
    let mut cur = PathBuf::from(format!("{}:\\", drive as char));
    for seg in &rest[..rest.len() - 1] {
        cur.push(seg.as_os_str());
        let m = std::fs::symlink_metadata(&cur).map_err(|e| e.to_string())?;
        if !m.is_dir() || m.file_attributes() & REPARSE_POINT != 0 {
            return Err("pick a regular file, not a link or folder".into());
        }
    }
    Ok(p.to_path_buf())
}

fn non_admin_can_read(file: &std::fs::File) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        AccessCheck, CreateRestrictedToken, DACL_SECURITY_INFORMATION, DISABLE_MAX_PRIVILEGE,
        DuplicateToken, GENERIC_MAPPING, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PRIVILEGE_SET, PSECURITY_DESCRIPTOR, SID_AND_ATTRIBUTES, SecurityImpersonation,
        TOKEN_DUPLICATE, TOKEN_QUERY,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: Win32 security descriptors, SIDs and tokens are allocated by OS calls and freed on every exit path.
    unsafe {
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let rc = GetSecurityInfo(
            file.as_raw_handle() as HANDLE,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        );
        if rc != 0 {
            return Err("cannot check file permissions".into());
        }
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &mut token,
        ) == 0
        {
            LocalFree(sd);
            return Err("cannot check file permissions".into());
        }
        let ba_sddl = crate::system::win::wide("S-1-5-32-544");
        let mut ba_sid = std::ptr::null_mut();
        if ConvertStringSidToSidW(ba_sddl.as_ptr(), &mut ba_sid) == 0 {
            CloseHandle(token);
            LocalFree(sd);
            return Err("cannot check file permissions".into());
        }
        let disable = SID_AND_ATTRIBUTES {
            Sid: ba_sid,
            Attributes: 0,
        };
        let mut restricted: HANDLE = std::ptr::null_mut();
        let ok_res = CreateRestrictedToken(
            token,
            DISABLE_MAX_PRIVILEGE,
            1,
            &disable,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut restricted,
        );
        LocalFree(ba_sid);
        CloseHandle(token);
        if ok_res == 0 {
            LocalFree(sd);
            return Err("cannot check file permissions".into());
        }
        let mut imp: HANDLE = std::ptr::null_mut();
        let ok_dup = DuplicateToken(restricted, SecurityImpersonation, &mut imp);
        CloseHandle(restricted);
        if ok_dup == 0 {
            LocalFree(sd);
            return Err("cannot check file permissions".into());
        }
        let mapping = GENERIC_MAPPING {
            GenericRead: FILE_GENERIC_READ,
            GenericWrite: FILE_GENERIC_WRITE,
            GenericExecute: FILE_GENERIC_EXECUTE,
            GenericAll: FILE_ALL_ACCESS,
        };
        let mut privs: PRIVILEGE_SET = std::mem::zeroed();
        let mut priv_len = size_of::<PRIVILEGE_SET>() as u32;
        let mut granted = 0u32;
        let mut allowed = 0i32;
        let ok_chk = AccessCheck(
            sd,
            imp,
            FILE_GENERIC_READ,
            &mapping,
            &mut privs,
            &mut priv_len,
            &mut granted,
            &mut allowed,
        );
        CloseHandle(imp);
        LocalFree(sd);
        if ok_chk == 0 || allowed == 0 {
            return Err("file requires administrator rights to read".into());
        }
        Ok(())
    }
}

fn build(
    l: Loaded,
    brightness: u8,
    preview: bool,
    report: &mut dyn FnMut(Result<(), String>),
) -> Option<Renderer> {
    match Renderer::new(l, Instant::now()) {
        Ok(mut r) => {
            r.set_brightness(brightness);
            r.set_preview(preview);
            report(Ok(()));
            Some(r)
        }
        Err(e) => {
            report(Err(e));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::frame::fake::FakeTransport;
    use super::*;
    use crate::modules::tests::wait;
    use std::sync::atomic::Ordering;

    struct Rig {
        d: Display<FakeTransport>,
        t: FakeTransport,
        dirs: Dirs,
        feed_tx: Sender<Arc<str>>,
    }

    fn rig(name: &str, saved: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("sysvane-lcd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dirs = Dirs {
            lcd: None,
            config: root.join("lcd.toml"),
            themes: root.join("themes"),
            preview: root.join("preview.jpg"),
        };
        std::fs::write(&dirs.config, saved).unwrap();
        let (feed_tx, rx) = channel::<Arc<str>>();
        let rx = Arc::new(Mutex::new(Some(rx)));
        // A fake hub: the first reader gets the test's channel, later ones an idle one.
        let feed: Feed = Arc::new(move || rx.lock().unwrap().take().unwrap_or_else(|| channel().1));
        let t = FakeTransport::default();
        let mut d = Display::new(DeviceId::Fake, t.clone(), feed, dirs.clone());
        d.start().unwrap();
        Rig {
            d,
            t,
            dirs,
            feed_tx,
        }
    }

    fn sent(r: &Rig) -> usize {
        r.t.sent.lock().unwrap().len()
    }

    fn text(r: &Rig, id: ControlId) -> ControlValue {
        r.d.controls()
            .into_iter()
            .find(|c| c.id == id)
            .unwrap()
            .value
    }

    #[test]
    fn it_is_off_by_default_and_opens_nothing() {
        let mut r = rig("off", "");
        for _ in 0..5 {
            r.d.tick().unwrap();
        }
        assert!(r.d.worker.is_none());
        assert_eq!(text(&r, ControlId::Enable), ControlValue::Bool(false));
        assert_eq!(r.t.connects.load(Ordering::SeqCst), 0);
        assert_eq!(r.t.hello.load(Ordering::SeqCst), 0);
        assert_eq!(sent(&r), 0);
        assert_eq!(
            r.d.snapshot_caps().profiles.len(),
            3,
            "the built-in themes are listed"
        );
        assert!(
            r.d.wake().is_none(),
            "an idle LCD does not wake the host thread"
        );
    }

    #[test]
    fn a_corrupt_config_stays_off_and_enable_is_kept() {
        let r = rig("bad", "enabled = \"yes\"");
        assert!(!r.d.cfg.enabled);
        let mut r = rig("keep", "brightness = 250\ncarousel_secs = 2");
        assert_eq!((r.d.cfg.brightness, r.d.cfg.carousel_secs), (100, 0));
        r.d.set(ControlId::Enable, ControlValue::Bool(true))
            .unwrap();
        let saved: Config = config::load(&r.dirs.config);
        assert!(saved.enabled);
        assert!(r.d.worker.is_some());
        r.d.set(ControlId::Enable, ControlValue::Bool(false))
            .unwrap();
        assert!(r.d.worker.is_none());
    }

    #[test]
    fn enabling_sends_frames_and_disabling_stops_them() {
        let mut r = rig("on", "");
        r.d.set(ControlId::Enable, ControlValue::Bool(true))
            .unwrap();
        wait("a frame reaches the fake device", || {
            r.d.tick().unwrap();
            sent(&r) > 0
        });
        assert_eq!(r.t.hello.load(Ordering::SeqCst), 1);
        r.d.set(ControlId::Enable, ControlValue::Bool(false))
            .unwrap();
        let n = sent(&r);
        for _ in 0..5 {
            r.d.tick().unwrap();
        }
        assert_eq!(sent(&r), n, "nothing is sent while off");
    }

    #[test]
    fn controls_validate_in_the_core() {
        use ControlValue::{Bool, Int, Text};
        let mut r = rig("val", "");
        let bad = [
            (ControlId::Brightness, Int(101)),
            (ControlId::Brightness, Int(-1)),
            (ControlId::Carousel, Int(3)),
            (ControlId::Carousel, Int(4000)),
            (ControlId::CarouselThemes, Text("Dark,Nope".into())),
            (ControlId::Profile, Text("Nope".into())),
            (ControlId::Profile, Text("..\\x".into())),
            (ControlId::SaveProfile, Text("../x".into())),
            (ControlId::SaveProfile, Text("Dark".into())),
            (ControlId::SaveProfile, Text("CON".into())),
            (ControlId::Background, Text("../secret.png".into())),
            (ControlId::Background, Text("C:\\Windows\\win.ini".into())),
            (ControlId::ImportBackground, Text("bg.png".into())),
            (
                ControlId::ImportBackground,
                Text(r"\\host\share\bg.png".into()),
            ),
            (
                ControlId::ImportBackground,
                Text(r"C:\Windows\win.ini".into()),
            ),
            (ControlId::MoveCard, Text("99,1,1".into())),
            (ControlId::MoveCard, Text("0,99999,1".into())),
            (ControlId::MoveCard, Text("a,b".into())),
            (ControlId::MoveCard, Text("0,1,1,7".into())),
            (ControlId::MoveCard, Text("0,1,1,401".into())),
            (ControlId::MoveCard, Text("0,1,1,x".into())),
            (ControlId::Enable, Int(1)),
            (ControlId::Level, Int(1)),
            (ControlId::Scan, Bool(false)),
        ];
        for (c, v) in bad {
            assert!(r.d.set(c, v.clone()).is_err(), "{c:?} {v:?} was accepted");
        }
        assert_eq!(text(&r, ControlId::Brightness), Int(100));
        r.d.set(ControlId::Brightness, Int(40)).unwrap();
        r.d.set(ControlId::Carousel, Int(10)).unwrap();
        r.d.set(ControlId::CarouselThemes, Text("Dark, Mono".into()))
            .unwrap();
        r.d.set(ControlId::MoveCard, Text("0,10,20".into()))
            .unwrap();
        let saved: Config = config::load(&r.dirs.config);
        assert_eq!((saved.brightness, saved.carousel_secs), (40, 10));
        assert_eq!(saved.carousel, ["Dark", "Mono"]);
    }

    #[test]
    fn a_theme_is_saved_listed_and_picked() {
        let mut r = rig("save", "");
        r.d.set(ControlId::MoveCard, ControlValue::Text("0,55,66".into()))
            .unwrap();
        r.d.set(
            ControlId::SaveProfile,
            ControlValue::Text("My theme".into()),
        )
        .unwrap();
        assert!(
            r.d.snapshot_caps()
                .profiles
                .contains(&"My theme".to_owned())
        );
        r.d.set(ControlId::Profile, ControlValue::Text("Mono".into()))
            .unwrap();
        r.d.set(ControlId::Profile, ControlValue::Text("My theme".into()))
            .unwrap();
        assert_eq!(
            (r.d.current.theme.cards[0].x, r.d.current.theme.cards[0].y),
            (55, 66)
        );
        assert_eq!(
            text(&r, ControlId::Profile),
            ControlValue::Text("My theme".into())
        );
        let broken = r.dirs.themes.join("Broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("theme.toml"), "name = ").unwrap();
        r.d.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        assert!(
            !r.d.snapshot_caps().profiles.contains(&"Broken".to_owned()),
            "a bad theme is not listed"
        );
    }

    #[test]
    fn a_background_must_be_a_picture_inside_the_themes_folder() {
        let mut r = rig("bg", "");
        std::fs::create_dir_all(r.dirs.themes.join("pics")).unwrap();
        image::RgbImage::new(32, 18)
            .save(r.dirs.themes.join("pics").join("a.png"))
            .unwrap();
        std::fs::write(r.dirs.themes.join("pics").join("a.txt"), "x").unwrap();
        std::fs::write(r.dirs.themes.join("..").join("out.png"), "x").unwrap();
        let mut t = |p: &str| r.d.set(ControlId::Background, ControlValue::Text(p.into()));
        assert!(t("pics/a.png").is_ok());
        assert!(t("pics/a.txt").is_err());
        assert!(t("../out.png").is_err());
        assert!(t("pics\\..\\..\\out.png").is_err());
    }

    #[test]
    fn the_preview_is_written_small_only_while_asked_for() {
        let mut r = rig("prev", "");
        r.d.set(ControlId::Preview, ControlValue::Bool(true))
            .unwrap();
        wait("preview file", || r.dirs.preview.exists());
        let img = image::open(&r.dirs.preview).unwrap();
        // The picture on top and the same without its cards below.
        assert_eq!((img.width(), img.height()), (800, 720));
        r.d.set(ControlId::Preview, ControlValue::Bool(false))
            .unwrap();
        wait("preview removed", || !r.dirs.preview.exists());
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!r.dirs.preview.exists(), "nothing is written while off");
        drop(r.feed_tx);
    }

    #[test]
    fn an_old_reading_is_shown_as_dashes() {
        let v = Values {
            cpu_usage: Some(50.0),
            ..Values::default()
        };
        let t0 = Instant::now();
        assert_eq!(
            fresh(Some((v, t0)), t0 + Duration::from_secs(1)).cpu_usage,
            Some(50.0)
        );
        assert_eq!(
            fresh(Some((v, t0)), t0 + Duration::from_secs(10)).cpu_usage,
            None
        );
        assert_eq!(fresh(None, t0).cpu_usage, None);
    }

    #[test]
    fn a_snapshot_line_gives_the_shown_values() {
        let mut s = sysvane_wire::sample();
        s.cpu.usage = 12.5;
        s.mem.total = 200;
        s.mem.used = 50;
        s.temps = vec![
            sysvane_wire::Temp {
                label: "Tctl".into(),
                celsius: 61.0,
                kind: sysvane_wire::TempKind::Cpu,
            },
            sysvane_wire::Temp {
                label: "CCD1".into(),
                celsius: 70.0,
                kind: sysvane_wire::TempKind::Ccd,
            },
        ];
        let g = &mut s.gpus[0];
        g.util = 33;
        g.temp_c = Some(44);
        let v = Values::from_line(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(v.cpu_usage, Some(12.5));
        assert_eq!(v.cpu_temp, Some(61.0));
        assert_eq!((v.gpu_usage, v.gpu_temp), (Some(33.0), Some(44.0)));
        assert_eq!(v.ram_usage, Some(25.0));
        s.gpus.clear();
        let v = Values::from_line(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!((v.gpu_usage, v.gpu_temp), (None, None));
        assert!(Values::from_line("not json").is_none());
    }

    #[test]
    fn off_takes_effect_even_when_the_config_cannot_be_written() {
        let mut r = rig("ro", "");
        r.d.set(ControlId::Enable, ControlValue::Bool(true))
            .unwrap();
        assert!(r.d.wake().is_some());
        std::fs::remove_file(&r.dirs.config).unwrap();
        std::fs::create_dir(&r.dirs.config).unwrap(); // writes to this path now fail
        assert!(
            r.d.set(ControlId::Enable, ControlValue::Bool(false))
                .is_err()
        );
        assert!(r.d.worker.is_none(), "the worker stopped");
        let n = sent(&r);
        for _ in 0..5 {
            r.d.tick().unwrap();
        }
        assert_eq!(sent(&r), n, "nothing is sent");
        assert!(
            r.d.set(ControlId::Enable, ControlValue::Bool(true))
                .is_err()
        );
        assert!(r.d.worker.is_none(), "on is kept only when it can be saved");
        assert_eq!(text(&r, ControlId::Enable), ControlValue::Bool(false));
    }

    #[test]
    fn the_shown_name_is_the_folder_name_and_a_theme_can_be_saved_over_itself() {
        let mut r = rig("name", "");
        let dir = r.dirs.themes.join("Cool");
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::new(32, 18)
            .save(dir.join("bg.png"))
            .unwrap();
        let toml = "name = \"Dark\"\n[background]\nkind = \"image\"\nfile = \"bg.png\"\n[[cards]]\nkind = \"clock\"\nx = 1\ny = 2\nsize = 40\ncolor = \"#ffffff\"\n";
        std::fs::write(dir.join("theme.toml"), toml).unwrap();
        r.d.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        r.d.set(ControlId::Profile, ControlValue::Text("Cool".into()))
            .unwrap();
        assert_eq!(
            text(&r, ControlId::Profile),
            ControlValue::Text("Cool".into())
        );
        r.d.set(ControlId::MoveCard, ControlValue::Text("0,30,40".into()))
            .unwrap();
        let before = std::fs::metadata(dir.join("bg.png")).unwrap().len();
        r.d.set(ControlId::SaveProfile, ControlValue::Text("Cool".into()))
            .unwrap();
        assert_eq!(
            std::fs::metadata(dir.join("bg.png")).unwrap().len(),
            before,
            "image intact"
        );
        assert_eq!(r.d.current.theme.cards[0].x, 30);
        let long = "Cool,".repeat(100);
        assert!(
            r.d.set(ControlId::CarouselThemes, ControlValue::Text(long))
                .is_err()
        );
    }

    #[test]
    fn a_preview_needs_no_device_and_opens_nothing() {
        let mut r = rig("prevonly", "");
        r.d.set(ControlId::Preview, ControlValue::Bool(true))
            .unwrap();
        assert!(
            r.d.worker.is_some(),
            "the render thread runs for the preview"
        );
        wait("preview file", || {
            r.d.tick().unwrap();
            r.dirs.preview.exists()
        });
        for _ in 0..5 {
            r.d.tick().unwrap();
        }
        assert_eq!(text(&r, ControlId::Enable), ControlValue::Bool(false));
        assert_eq!(
            r.t.connects.load(Ordering::SeqCst),
            0,
            "device never opened"
        );
        assert_eq!(r.t.hello.load(Ordering::SeqCst), 0);
        assert_eq!(sent(&r), 0);
        r.d.set(ControlId::Preview, ControlValue::Bool(false))
            .unwrap();
        assert!(r.d.worker.is_none(), "no thread once nothing needs it");
        // With the LCD on, turning the preview off keeps the renderer for the device.
        r.d.set(ControlId::Preview, ControlValue::Bool(true))
            .unwrap();
        r.d.set(ControlId::Enable, ControlValue::Bool(true))
            .unwrap();
        r.d.set(ControlId::Preview, ControlValue::Bool(false))
            .unwrap();
        assert!(r.d.worker.is_some());
    }

    #[test]
    fn the_render_thread_beats_even_when_it_pushes_nothing() {
        let mut r = rig("beat", "");
        r.d.set(ControlId::Preview, ControlValue::Bool(true))
            .unwrap();
        std::thread::sleep(Duration::from_millis(700));
        assert!(
            r.d.beat.age() < Duration::from_secs(2),
            "{:?}",
            r.d.beat.age()
        );
    }

    #[test]
    fn an_untrusted_folder_keeps_the_lcd_off_and_unwritten() {
        let root =
            std::env::temp_dir().join(format!("sysvane-lcd-untrusted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let target = root.join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        let lcd = root.join("lcd");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&lcd)
            .arg(&target)
            .output()
            .unwrap();
        assert!(made.status.success());
        let dirs = Dirs {
            lcd: Some(lcd.clone()),
            config: lcd.join("lcd.toml"),
            themes: lcd.join("themes"),
            preview: lcd.join("preview.jpg"),
        };
        let feed: Feed = Arc::new(|| channel().1);
        let t = FakeTransport::default();
        let mut d = Display::new(DeviceId::Fake, t.clone(), feed, dirs);
        assert!(d.start().unwrap_err().contains("not trusted"));
        assert_eq!(d.snapshot_caps().profiles.len(), 3, "built-in themes only");
        use ControlValue::{Bool, Int, Text};
        for (c, v) in [
            (ControlId::Enable, Bool(true)),
            (ControlId::Preview, Bool(true)),
            (ControlId::Brightness, Int(50)),
            (ControlId::SaveProfile, Text("X".into())),
        ] {
            assert!(d.set(c, v).is_err());
        }
        d.set(ControlId::Enable, Bool(false)).unwrap();
        assert!(d.worker.is_none());
        assert_eq!(t.connects.load(Ordering::SeqCst), 0);
        assert_eq!(
            std::fs::read_dir(&target).unwrap().count(),
            0,
            "nothing written through the link"
        );
        let _ = std::process::Command::new("cmd")
            .args(["/C", "rmdir"])
            .arg(&lcd)
            .output();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_preview_is_a_lease_that_a_dead_ui_lets_lapse() {
        let mut r = rig("lease", "");
        r.d.set(ControlId::Preview, ControlValue::Bool(true))
            .unwrap();
        wait("preview file", || r.dirs.preview.exists());
        r.d.tick().unwrap();
        assert!(r.d.worker.is_some(), "a fresh lease keeps it on");
        // Repeating the command renews it.
        r.d.preview_until = Some(Instant::now() + Duration::from_millis(50));
        r.d.set(ControlId::Preview, ControlValue::Bool(true))
            .unwrap();
        assert!(r.d.preview_until.unwrap() > Instant::now() + Duration::from_secs(5));
        r.d.preview_until = Some(Instant::now() - Duration::from_secs(1));
        r.d.tick().unwrap();
        assert!(r.d.worker.is_none(), "the render thread stopped");
        assert_eq!(text(&r, ControlId::Preview), ControlValue::Bool(false));
        assert!(!r.dirs.preview.exists(), "the preview file was deleted");
        assert_eq!(r.t.connects.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_picked_image_is_checked_then_copied_into_the_themes_folder() {
        use ControlValue::Text;
        let mut r = rig("import", "");
        let from = r.dirs.config.with_file_name("pick");
        std::fs::create_dir_all(&from).unwrap();
        // A png by name that is not one by content, and a real image.
        let fake = from.join("fake.png");
        std::fs::write(&fake, b"not an image").unwrap();
        let err = r.d.set(
            ControlId::ImportBackground,
            Text(fake.to_string_lossy().into()),
        );
        assert!(err.is_err());
        assert!(!r.dirs.themes.join("imported").exists());
        let real = from.join("real.png");
        image::RgbImage::new(4, 4).save(&real).unwrap();
        r.d.set(
            ControlId::ImportBackground,
            Text(real.to_string_lossy().into()),
        )
        .unwrap();
        assert!(r.dirs.themes.join("imported").join("bg.png").is_file());
    }

    #[test]
    fn import_background_rejects_unc_slashes_parent_and_ads() {
        for bad in [
            r"\\server\share\bg.png",
            "//server/share/bg.png",
            r"/\server/share/bg.png",
            r"\/server\share\bg.png",
            r"\\.\C:\bg.png",
            "//./C:/bg.png",
            r"C:relative.png",
            r"C:\a\..\bg.png",
            r"C:\a\bg.png:stream.png",
            "relative.png",
        ] {
            assert!(validate_local_image_path(bad).is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn the_cards_are_reported_from_their_true_position() {
        let mut r = rig("cards", "");
        let cards = r.d.snapshot_caps().lcd.unwrap().cards;
        assert_eq!(cards.len(), 6);
        assert_eq!(
            (cards[0].kind.as_str(), cards[0].label.as_str()),
            ("value", "cpu_usage")
        );
        assert_eq!(cards[3].kind, "clock");
        r.d.set(ControlId::MoveCard, ControlValue::Text("3,111,222".into()))
            .unwrap();
        let c = r.d.snapshot_caps().lcd.unwrap().cards[3].clone();
        assert_eq!((c.x, c.y), (111, 222));
        let size = c.size;
        r.d.set(
            ControlId::MoveCard,
            ControlValue::Text("3,111,222,48".into()),
        )
        .unwrap();
        let c = r.d.snapshot_caps().lcd.unwrap().cards[3].clone();
        assert_eq!((c.x, c.y, c.size), (111, 222, 48));
        r.d.set(
            ControlId::MoveCard,
            ControlValue::Text(format!("3,111,222,{size}")),
        )
        .unwrap();
        assert_eq!(r.d.snapshot_caps().lcd.unwrap().cards[3].size, size);
        assert!(r.d.snapshot_caps().lcd.unwrap().cards.len() <= 32);
    }

    fn on_disk(r: &Rig) -> Config {
        config::load(&r.dirs.config)
    }

    #[test]
    fn nothing_but_an_enable_command_turns_the_lcd_on() {
        use ControlValue::{Bool, Int, Text};
        let mut r = rig("never", "");
        r.d.set(ControlId::Profile, Text("Aurora".into())).unwrap();
        r.d.set(ControlId::Brightness, Int(70)).unwrap();
        r.d.set(ControlId::Carousel, Int(30)).unwrap();
        r.d.set(ControlId::CarouselThemes, Text("Dark,Mono".into()))
            .unwrap();
        r.d.set(ControlId::MoveCard, Text("0,5,5".into())).unwrap();
        r.d.set(ControlId::SaveProfile, Text("Mine".into()))
            .unwrap();
        r.d.set(ControlId::Scan, Bool(true)).unwrap();
        r.d.set(ControlId::Preview, Bool(true)).unwrap();
        r.d.set(ControlId::Preview, Bool(false)).unwrap();
        for _ in 0..5 {
            r.d.tick().unwrap();
        }
        assert!(!r.d.cfg.enabled && !on_disk(&r).enabled, "still off");
        assert_eq!(on_disk(&r).theme, "Mine");
        assert_eq!(r.t.connects.load(Ordering::SeqCst), 0);
        // A failed or refused command does not enable it either.
        assert!(r.d.set(ControlId::Enable, Int(1)).is_err());
        assert!(r.d.set(ControlId::Profile, Text("Nope".into())).is_err());
        assert!(!r.d.cfg.enabled && !on_disk(&r).enabled);
        // A restart with the saved file stays off; only the command turns it on, and Off turns it off again.
        let mut again = Display::new(
            DeviceId::Fake,
            r.t.clone(),
            Arc::new(|| channel().1),
            r.dirs.clone(),
        );
        again.start().unwrap();
        assert!(!again.cfg.enabled && again.worker.is_none());
        r.d.set(ControlId::Enable, Bool(true)).unwrap();
        assert!(on_disk(&r).enabled);
        r.d.set(ControlId::Enable, Bool(false)).unwrap();
        assert!(!on_disk(&r).enabled);
    }

    #[test]
    fn a_damaged_config_never_means_on() {
        for (i, bad) in [
            "",
            "enabled = \"true\"",
            "enabled = 1",
            "enabled = true\nsurprise = 1",
            "enabled = true\ntheme = ",
            "\u{0}\u{0}garbage",
            "enabled = tru",
        ]
        .iter()
        .enumerate()
        {
            let r = rig(&format!("dmg{i}"), bad);
            assert!(!r.d.cfg.enabled, "{bad:?} turned the LCD on");
            assert!(r.d.worker.is_none());
            assert_eq!(r.t.connects.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn card_bounds_are_the_drawn_size_and_follow_the_digits() {
        let mut r = rig("bounds", "");
        assert_eq!(
            (
                r.d.snapshot_caps().lcd.unwrap().cards[0].w,
                r.d.snapshot_caps().lcd.unwrap().cards[0].h
            ),
            (0, 0),
            "unknown before the first draw"
        );
        r.d.set(ControlId::Preview, ControlValue::Bool(true))
            .unwrap();
        wait("bounds from the first draw", || {
            r.d.snapshot_caps().lcd.unwrap().cards[0].w > 0
        });
        let c = r.d.snapshot_caps().lcd.unwrap().cards;
        // Dark: the first card is "CPU --" at size 120 with no reading yet.
        assert!(
            c[0].w > 100 && c[0].w < 1600 && c[0].h >= 120 && c[0].h < 220,
            "{:?}",
            c[0]
        );
        let font = super::super::render::system_font_for_tests().expect("a Windows font");
        let size = 120.0;
        let narrow = super::super::render::measure_for_tests(&font, "CPU --", size);
        let wide = super::super::render::measure_for_tests(&font, "CPU 100%", size);
        assert_eq!(
            (c[0].w, c[0].h),
            narrow,
            "the box is the drawn string's box"
        );
        assert!(wide.0 > narrow.0, "more digits, a wider box");
        drop(r.feed_tx);
    }
}
