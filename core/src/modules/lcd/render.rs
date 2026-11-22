//! Turns a theme and sensor values into the JPEG `Frames::push` takes. The renderer draws only when a shown
//! value changes (a still background, at most once a second) or a GIF frame is due (about 15 fps at most);
//! between draws the module keeps re-sending the last JPEG, so this never sits on the 150 ms clock.
//! Brightness is applied to the pixels before encoding because the device has no brightness command.
//!
//! shortcut: a GIF stays compressed in memory and is decoded one frame at a time into one canvas; frames
//! are stretched to 1600x720 (no aspect fit) and disposal modes are ignored. Author GIFs at 1600x720.

use super::Frames;
use super::frame::{HEIGHT, WIDTH};
use super::theme::{
    BgKind, CardKind, Loaded, MAX_GIF_FRAMES, MAX_IMAGE_BYTES, MAX_SIDE, Source, Theme, parse_color,
};
use fontdue::{Font, FontSettings};
use image::codecs::gif::GifDecoder;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{FilterType, replace, resize};
use image::{AnimationDecoder, Frames as GifFrames, ImageDecoder, RgbImage, RgbaImage};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Never faster than about 15 fps, never stuck on one frame for long.
const MIN_DELAY: Duration = Duration::from_millis(66);
const MAX_DELAY: Duration = Duration::from_secs(2);
const REDRAW: Duration = Duration::from_secs(1);
/// How often the preview is made while it is on: a GIF background then moves in it, about five times a second.
const PREVIEW_EVERY: Duration = Duration::from_millis(200);
/// JPEG quality steps; the guard refuses more than 512 KB, so stay under about 480 KB.
/// TRCC sends quality 95 in every captured frame; lower steps only if a frame would not fit.
const QUALITY: [u8; 4] = [95, 85, 70, 55];
const MAX_BYTES: usize = 480 * 1024;
/// Each of the two stacked pictures of the preview: the LCD as shown, and the same without its cards.
pub const PREVIEW_W: u32 = 800;
pub const PREVIEW_H: u32 = 360;

/// What the cards show. `None` is shown as "--", never as an old number.
#[derive(Default, Clone, Copy)]
pub struct Values {
    pub cpu_usage: Option<f32>,
    pub cpu_temp: Option<f32>,
    pub gpu_usage: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub ram_usage: Option<f32>,
}

impl Values {
    /// Reads one snapshot line from the hub. Only the fields shown are decoded; the rest is skipped.
    pub fn from_line(line: &str) -> Option<Self> {
        #[derive(serde::Deserialize)]
        struct Cpu {
            usage: f32,
        }
        #[derive(serde::Deserialize)]
        struct Mem {
            used: u64,
            total: u64,
        }
        #[derive(serde::Deserialize)]
        struct Gpu {
            util: u32,
            temp_c: Option<u32>,
            #[serde(default)]
            integrated: bool,
        }
        #[derive(serde::Deserialize)]
        struct Temp {
            celsius: f32,
            kind: String,
        }
        #[derive(serde::Deserialize)]
        struct Line {
            cpu: Cpu,
            mem: Mem,
            #[serde(default)]
            gpus: Vec<Gpu>,
            temps: Vec<Temp>,
        }
        let s: Line = serde_json::from_str(line).ok()?;
        let primary_gpu = s
            .gpus
            .iter()
            .find(|g| !g.integrated)
            .or_else(|| s.gpus.first());
        Some(Self {
            cpu_usage: Some(s.cpu.usage),
            cpu_temp: s.temps.iter().find(|t| t.kind == "cpu").map(|t| t.celsius),
            gpu_usage: primary_gpu.map(|g| g.util as f32),
            gpu_temp: primary_gpu.and_then(|g| g.temp_c).map(|t| t as f32),
            ram_usage: (s.mem.total > 0).then(|| s.mem.used as f32 * 100.0 / s.mem.total as f32),
        })
    }

    fn get(&self, s: Source) -> (Option<f32>, &'static str) {
        match s {
            Source::CpuUsage => (self.cpu_usage, "%"),
            Source::GpuUsage => (self.gpu_usage, "%"),
            Source::RamUsage => (self.ram_usage, "%"),
            Source::CpuTemp => (self.cpu_temp, "°C"),
            Source::GpuTemp => (self.gpu_temp, "°C"),
        }
    }
}

/// Local date and time; `weekday` 0 is Sunday.
#[derive(Clone, Copy)]
pub struct Clock {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
}

impl Clock {
    pub fn now() -> Self {
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
        Self {
            year: t.wYear,
            month: t.wMonth as u8,
            day: t.wDay as u8,
            weekday: t.wDayOfWeek as u8,
            hour: t.wHour as u8,
            minute: t.wMinute as u8,
        }
    }
}

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

struct Gif {
    bytes: Arc<[u8]>,
    frames: GifFrames<'static>,
    frame: RgbImage,
    next_at: Instant,
}

enum Base {
    Solid([u8; 3]),
    Gradient([u8; 3], [u8; 3]),
    Still(RgbImage),
    Gif(Box<Gif>),
}

pub struct Renderer {
    theme: Theme,
    base: Base,
    font: Option<Font>,
    brightness: u8,
    key: String,
    drawn: Option<Instant>,
    preview_on: bool,
    /// Drawn width and height of each card, from the last draw, in panel pixels.
    bounds: Vec<(u32, u32)>,
    preview_at: Option<Instant>,
    preview: Option<Vec<u8>>,
}

/// A Windows font read at runtime, so no font is embedded in the binary.
fn system_font() -> Option<Font> {
    let dir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    ["segoeui.ttf", "arial.ttf"].iter().find_map(|f| {
        let bytes = std::fs::read(std::path::Path::new(&dir).join("Fonts").join(f)).ok()?;
        Font::from_bytes(bytes, FontSettings::default()).ok()
    })
}

/// Stretches to 1600x720 and drops alpha onto black.
fn fit(img: RgbaImage) -> RgbImage {
    let img = if img.dimensions() == (WIDTH, HEIGHT) {
        img
    } else {
        resize(&img, WIDTH, HEIGHT, FilterType::Triangle)
    };
    let mut out = RgbImage::new(WIDTH, HEIGHT);
    for (o, p) in out.pixels_mut().zip(img.pixels()) {
        let a = u32::from(p[3]);
        o.0 = [0, 1, 2].map(|i| (u32::from(p[i]) * a / 255) as u8);
    }
    out
}

fn gif_frames(bytes: &Arc<[u8]>) -> Result<GifFrames<'static>, String> {
    let d = GifDecoder::new(Cursor::new(bytes.clone())).map_err(|e| format!("GIF: {e}"))?;
    let (w, h) = d.dimensions();
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err("GIF is larger than 4096 px".into());
    }
    Ok(d.into_frames())
}

impl Gif {
    fn open(bytes: Vec<u8>, now: Instant) -> Result<Self, String> {
        let bytes: Arc<[u8]> = bytes.into();
        // One pass at load: count frames (one decoded at a time) so a huge GIF is refused up front.
        let n = gif_frames(&bytes)?.take(MAX_GIF_FRAMES + 1).count();
        if n == 0 || n > MAX_GIF_FRAMES {
            return Err(format!("GIF needs 1 to {MAX_GIF_FRAMES} frames"));
        }
        let mut g = Self {
            frames: gif_frames(&bytes)?,
            bytes,
            frame: RgbImage::new(WIDTH, HEIGHT),
            next_at: now,
        };
        g.advance(now)?;
        Ok(g)
    }

    fn advance(&mut self, now: Instant) -> Result<(), String> {
        let f = match self.frames.next() {
            Some(f) => f,
            None => {
                self.frames = gif_frames(&self.bytes)?;
                self.frames.next().ok_or("GIF has no frames")?
            }
        }
        .map_err(|e| format!("GIF: {e}"))?;
        let (n, d) = f.delay().numer_denom_ms();
        let delay = Duration::from_millis(u64::from(n / d.max(1)));
        self.next_at = now + delay.clamp(MIN_DELAY, MAX_DELAY);
        self.frame = fit(f.into_buffer());
        Ok(())
    }
}

impl Renderer {
    /// `loaded.file` is already inside the theme folder (see `theme::load`).
    pub fn new(loaded: Loaded, now: Instant) -> Result<Self, String> {
        let Loaded { theme, file } = loaded;
        let b = &theme.background;
        let rgb = |c: &Option<String>| parse_color(c.as_deref().unwrap_or_default());
        let read = || -> Result<Vec<u8>, String> {
            let f = file.as_deref().ok_or("theme has no background file")?;
            if std::fs::metadata(f).map_err(|e| e.to_string())?.len() > MAX_IMAGE_BYTES {
                return Err("background file is larger than 8 MB".into());
            }
            std::fs::read(f).map_err(|e| e.to_string())
        };
        let base = match b.kind {
            BgKind::Solid => Base::Solid(rgb(&b.color)?),
            BgKind::Gradient => Base::Gradient(rgb(&b.color)?, rgb(&b.color2)?),
            BgKind::Image => {
                let bytes = read()?;
                let probe = image::ImageReader::new(Cursor::new(&bytes))
                    .with_guessed_format()
                    .map_err(|e| e.to_string())?;
                let (w, h) = probe.into_dimensions().map_err(|e| e.to_string())?;
                if w > MAX_SIDE || h > MAX_SIDE {
                    return Err("image is larger than 4096 px".into());
                }
                let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
                Base::Still(fit(img.into_rgba8()))
            }
            BgKind::Gif => Base::Gif(Box::new(Gif::open(read()?, now)?)),
        };
        Ok(Self {
            theme,
            base,
            font: system_font(),
            brightness: 100,
            key: String::new(),
            drawn: None,
            preview_on: false,
            preview_at: None,
            preview: None,
            bounds: Vec::new(),
        })
    }

    /// 0 to 100. Takes effect on the next `update`.
    pub fn set_brightness(&mut self, percent: u8) {
        self.brightness = percent.min(100);
    }

    /// While on, `take_preview` yields a small JPEG at most once a second.
    pub fn set_preview(&mut self, on: bool) {
        self.preview_on = on;
        self.preview_at = None;
        self.preview = None;
        // Draw again on the next update, so the first preview does not wait for a value to change.
        self.key.clear();
        self.drawn = None;
    }
    /// Drawn size of each card after the last draw (empty without a font): what the UI's drag boxes use.
    pub fn bounds(&self) -> &[(u32, u32)] {
        &self.bounds
    }

    pub fn take_preview(&mut self) -> Option<Vec<u8>> {
        self.preview.take()
    }

    pub fn is_animated(&self) -> bool {
        matches!(self.base, Base::Gif(_))
    }

    /// Moves, and optionally resizes, a card of the shown theme; checked like a theme file's.
    pub fn move_card(
        &mut self,
        card: usize,
        x: i32,
        y: i32,
        size: Option<f32>,
    ) -> Result<(), String> {
        self.theme = self.theme.with_card_at(card, x, y, size)?;
        self.key.clear();
        self.drawn = None;
        Ok(())
    }

    #[cfg(test)]
    pub fn has_font(&self) -> bool {
        self.font.is_some()
    }

    fn texts(&self, v: &Values, c: &Clock) -> Vec<String> {
        self.theme
            .cards
            .iter()
            .map(|card| {
                let label = card.text.as_deref().unwrap_or_default();
                match card.kind {
                    CardKind::Text => label.to_owned(),
                    CardKind::Clock => format!("{:02}:{:02}", c.hour, c.minute),
                    CardKind::Date => format!("{:04}-{:02}-{:02}", c.year, c.month, c.day),
                    CardKind::Weekday => DAYS[usize::from(c.weekday % 7)].to_owned(),
                    CardKind::Value => {
                        let (n, unit) = card.source.map_or((None, ""), |s| v.get(s));
                        let num = n.map_or("--".to_owned(), |n| format!("{n:.0}{unit}"));
                        format!("{label} {num}").trim_start().to_owned()
                    }
                }
            })
            .collect()
    }

    /// Draws and pushes a new frame when something shown changed or a GIF frame is due.
    pub fn update(
        &mut self,
        v: &Values,
        clock: &Clock,
        now: Instant,
        frames: &Frames,
    ) -> Result<(), String> {
        let texts = self.texts(v, clock);
        let key = format!("{}|{}", self.brightness, texts.join("\u{1}"));
        match &mut self.base {
            Base::Gif(g) => {
                if now < g.next_at {
                    return Ok(());
                }
                g.advance(now)?;
            }
            _ => {
                let throttled = self.drawn.is_some_and(|t| now.duration_since(t) < REDRAW);
                if key == self.key || throttled {
                    return Ok(());
                }
            }
        }
        let jpeg = self.draw(&texts, now)?;
        frames.push(&jpeg)?;
        self.key = key;
        self.drawn = Some(now);
        Ok(())
    }

    fn draw(&mut self, texts: &[String], now: Instant) -> Result<Vec<u8>, String> {
        let want = self.preview_due(now);
        let (img, plain) = self.compose(texts, want)?;
        self.encode_frame(&img, plain.as_ref(), now)
    }

    fn preview_due(&self, now: Instant) -> bool {
        self.preview_on
            && self
                .preview_at
                .is_none_or(|t| now.duration_since(t) >= PREVIEW_EVERY)
    }

    /// The finished canvas: background, cards, brightness. With `bare`, also the background alone, for the preview's editing view.
    fn compose(
        &mut self,
        texts: &[String],
        bare: bool,
    ) -> Result<(RgbImage, Option<RgbImage>), String> {
        let mut img = match &self.base {
            Base::Solid(c) => RgbImage::from_pixel(WIDTH, HEIGHT, image::Rgb(*c)),
            // Dithered by up to one level, so a slow gradient has no visible bands on the panel.
            Base::Gradient(a, b) => RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
                let noise = x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663);
                let noise = (noise >> 7) & 0xff;
                image::Rgb([0, 1, 2].map(|i| {
                    let fixed = (u32::from(a[i]) * (HEIGHT - 1 - y) + u32::from(b[i]) * y) * 256
                        / (HEIGHT - 1);
                    ((fixed + noise) >> 8) as u8
                }))
            }),
            Base::Still(i) => i.clone(),
            Base::Gif(g) => g.frame.clone(),
        };
        let plain = bare.then(|| img.clone());
        if let Some(font) = &self.font {
            self.bounds.clear();
            for (card, text) in self.theme.cards.iter().zip(texts) {
                let color = parse_color(&card.color)?;
                draw_text(&mut img, font, text, card.x, card.y, card.size, color);
                self.bounds.push(measure(font, text, card.size));
            }
        }
        if self.brightness < 100 {
            let b = u32::from(self.brightness);
            img.iter_mut()
                .for_each(|p| *p = (u32::from(*p) * b / 100) as u8);
        }
        Ok((img, plain))
    }

    fn encode_frame(
        &mut self,
        img: &RgbImage,
        plain: Option<&RgbImage>,
        now: Instant,
    ) -> Result<Vec<u8>, String> {
        if self.preview_due(now) {
            // The picture as shown on top, the same without the cards below it.
            let mut small = RgbImage::new(PREVIEW_W, PREVIEW_H * 2);
            let half = |i: &RgbImage| resize(i, PREVIEW_W, PREVIEW_H, FilterType::Triangle);
            replace(&mut small, &half(img), 0, 0);
            replace(
                &mut small,
                &half(plain.unwrap_or(img)),
                0,
                i64::from(PREVIEW_H),
            );
            let mut out = Vec::new();
            JpegEncoder::new_with_quality(&mut out, 70)
                .encode_image(&small)
                .map_err(|e| e.to_string())?;
            self.preview = Some(out);
            self.preview_at = Some(now);
        }
        for q in QUALITY {
            let out = encode(img, q)?;
            if out.len() <= MAX_BYTES {
                return Ok(out);
            }
        }
        Err("image is too detailed to fit one frame".into())
    }
}

/// A JPEG with the structure TRCC's frames have in every capture (see `jpegcheck`): baseline, 4:2:0, JFIF
/// 1.1 with 96 dpi, the standard Huffman tables, no restart markers. The panel shows ghosts of older content
/// under frames that differ from this, so do not change it without a capture to compare.
fn encode(img: &RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, quality);
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
    e.set_density(jpeg_encoder::PixelDensity::dpi(96));
    e.encode(
        img.as_raw(),
        WIDTH as u16,
        HEIGHT as u16,
        jpeg_encoder::ColorType::Rgb,
    )
    .map_err(|e| e.to_string())?;
    // The crate writes SOF before the quantisation tables; TRCC writes them first. Move SOF behind the DQTs.
    let mut head: Vec<&[u8]> = Vec::new();
    let mut i = 2;
    while out.get(i + 1).is_some_and(|m| *m != 0xc4) {
        let len = 2 + usize::from(u16::from_be_bytes([out[i + 2], out[i + 3]]));
        head.push(&out[i..i + len]);
        i += len;
    }
    let (sof, rest): (Vec<_>, Vec<_>) = head.into_iter().partition(|s| s[1] == 0xc0);
    let mut fixed = out[..2].to_vec();
    fixed.extend(rest.concat());
    fixed.extend(sof.concat());
    fixed.extend_from_slice(&out[i..]);
    let mut out = fixed;
    // The crate numbers the components 0 to 2; TRCC numbers them 1 to 3 (in the SOF and in the SOS).
    let mut i = 2;
    while out.get(i + 1).is_some_and(|m| *m != 0xd9) {
        let (marker, len) = (
            out[i + 1],
            2 + usize::from(u16::from_be_bytes([out[i + 2], out[i + 3]])),
        );
        let ids: Vec<usize> = match marker {
            0xc0 => (0..3).map(|k| i + 10 + 3 * k).collect(),
            0xda => (0..3).map(|k| i + 5 + 2 * k).collect(),
            _ => Vec::new(),
        };
        ids.into_iter().for_each(|at| out[at] += 1);
        if marker == 0xda {
            break;
        }
        i += len;
    }
    // The crate writes JFIF 1.2; TRCC writes 1.1. The version bytes follow SOI, APP0, its length and "JFIF\0".
    if out.len() > 13 && out[6..11] == *b"JFIF\0" {
        out[11..13].copy_from_slice(&[1, 1]);
    }
    Ok(out)
}

/// The box `draw_text` fills: the sum of the advances by the line height, with the same font and size.
fn measure(font: &Font, text: &str, size: f32) -> (u32, u32) {
    let width: f32 = text
        .chars()
        .map(|c| font.metrics(c, size).advance_width)
        .sum();
    let height = font
        .horizontal_line_metrics(size)
        .map_or(size, |m| m.ascent - m.descent);
    (width.ceil() as u32, height.ceil() as u32)
}

fn draw_text(img: &mut RgbImage, font: &Font, text: &str, x: i32, y: i32, size: f32, c: [u8; 3]) {
    let ascent = font
        .horizontal_line_metrics(size)
        .map_or(size, |m| m.ascent);
    let base = y + ascent.round() as i32;
    let mut pen = x as f32;
    for ch in text.chars() {
        let (m, bitmap) = font.rasterize(ch, size);
        let gx = pen.round() as i32 + m.xmin;
        let gy = base - m.height as i32 - m.ymin;
        for (i, cov) in bitmap.iter().enumerate().filter(|(_, c)| **c > 0) {
            let (px, py) = (gx + (i % m.width) as i32, gy + (i / m.width) as i32);
            if px < 0 || py < 0 || px >= WIDTH as i32 || py >= HEIGHT as i32 {
                continue;
            }
            let p = img.get_pixel_mut(px as u32, py as u32);
            let a = u32::from(*cov);
            for k in 0..3 {
                p[k] = ((u32::from(c[k]) * a + u32::from(p[k]) * (255 - a)) / 255) as u8;
            }
        }
        pen += m.advance_width;
    }
}

#[cfg(test)]
pub fn system_font_for_tests() -> Option<Font> {
    system_font()
}

#[cfg(test)]
pub fn measure_for_tests(font: &Font, text: &str, size: f32) -> (u32, u32) {
    measure(font, text, size)
}

#[cfg(test)]
mod tests {
    use super::super::theme::builtin;
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame};

    const CLOCK: Clock = Clock {
        year: 2026,
        month: 11,
        day: 17,
        weekday: 2,
        hour: 9,
        minute: 5,
    };

    fn values() -> Values {
        Values {
            cpu_usage: Some(23.4),
            cpu_temp: Some(51.0),
            gpu_usage: Some(7.0),
            gpu_temp: None,
            ram_usage: Some(48.9),
        }
    }

    fn latest(f: &Frames) -> Vec<u8> {
        f.latest().expect("a frame was pushed").to_vec()
    }

    fn loaded(theme: Theme) -> Loaded {
        Loaded { theme, file: None }
    }

    fn mean(jpeg: &[u8]) -> f32 {
        let img = image::load_from_memory(jpeg).unwrap().into_rgb8();
        img.iter().map(|v| f32::from(*v)).sum::<f32>() / img.len() as f32
    }

    /// For the owner's eyes: `cargo test -p sysvane-core lcd_preview -- --ignored` writes target/lcd-preview/*.jpg.
    #[test]
    #[ignore = "writes files for a human to look at"]
    fn lcd_preview_writes_the_built_in_themes() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/lcd-preview");
        std::fs::create_dir_all(&dir).unwrap();
        for t in builtin() {
            let name = t.name.clone();
            let mut r = Renderer::new(loaded(t), Instant::now()).unwrap();
            let frames = Frames::default();
            r.update(&values(), &CLOCK, Instant::now(), &frames)
                .unwrap();
            std::fs::write(dir.join(format!("{name}.jpg")), &latest(&frames)[64..]).unwrap();
        }
    }

    /// What every TRCC frame in captures/lcd/*.pcap looks like (tested with `jpegcheck::capture_structure`):
    /// 3 theme, startup, gif, idle and brightness captures, 500+ frames, one structure.
    const TRCC_ORDER: [u8; 9] = [0xe0, 0xdb, 0xdb, 0xc0, 0xc4, 0xc4, 0xc4, 0xc4, 0xda];
    const TRCC_APP0: [u8; 14] = [0x4a, 0x46, 0x49, 0x46, 0, 1, 1, 1, 0, 0x60, 0, 0x60, 0, 0];
    const TRCC_DQT_Y: [u8; 64] = [
        2, 1, 1, 1, 1, 1, 2, 1, 1, 1, 2, 2, 2, 2, 2, 4, 3, 2, 2, 2, 2, 5, 4, 4, 3, 4, 6, 5, 6, 6,
        6, 5, 6, 6, 6, 7, 9, 8, 6, 7, 9, 7, 6, 6, 8, 11, 8, 9, 10, 10, 10, 10, 10, 6, 8, 11, 12,
        11, 10, 12, 9, 10, 10, 10,
    ];
    const TRCC_DQT_C: [u8; 64] = [
        2, 2, 2, 2, 2, 2, 5, 3, 3, 5, 10, 7, 6, 7, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10,
        10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10,
        10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10,
    ];

    #[test]
    fn our_frames_decode_to_the_canvas_they_were_made_from() {
        use super::super::jpegcheck::parse;
        for t in builtin() {
            let name = t.name.clone();
            let mut r = Renderer::new(loaded(t), Instant::now()).unwrap();
            let frames = Frames::default();
            r.update(&values(), &CLOCK, Instant::now(), &frames)
                .unwrap();
            let jpeg = latest(&frames)[64..].to_vec();
            // The scan's component selectors are the SOF's component ids.
            let s = parse(&jpeg).unwrap();
            let ids: Vec<u8> = s.sof.as_ref().unwrap().4.iter().map(|c| c.0).collect();
            let selectors: Vec<u8> = (0..3).map(|k| s.sos[0][1 + 2 * k]).collect();
            assert_eq!((ids.clone(), selectors), (vec![1, 2, 3], ids), "{name}");
            // Decoded by the image crate's decoder (zune-jpeg), the only JPEG decoder in the build.
            let got = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg)
                .unwrap_or_else(|e| panic!("{name}: {e}"))
                .into_rgb8();
            assert_eq!(got.dimensions(), (1600, 720), "{name}");
            let texts = r.texts(&values(), &CLOCK);
            let want = r.compose(&texts, false).unwrap().0;
            let total: u64 = got
                .iter()
                .zip(want.iter())
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            let mean = total as f64 / got.len() as f64;
            assert!(mean < 1.5, "{name}: mean error {mean}");
            // Flat areas (the background, away from text) match closely; the gradient is dithered by one level.
            for (x, y) in [
                (5, 5),
                (1590, 5),
                (5, 715),
                (1590, 715),
                (800, 360),
                (1500, 650),
            ] {
                let (a, b) = (got.get_pixel(x, y).0, want.get_pixel(x, y).0);
                let d = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
                assert!(d <= 3, "{name}: pixel ({x},{y}) is {a:?}, wanted {b:?}");
            }
        }
        // Coloured text: the Dark theme's CPU card is #4fc3f7; some decoded pixel inside its box is close to it.
        let mut r = Renderer::new(loaded(builtin().remove(0)), Instant::now()).unwrap();
        let frames = Frames::default();
        r.update(&values(), &CLOCK, Instant::now(), &frames)
            .unwrap();
        let got = image::load_from_memory(&latest(&frames)[64..])
            .unwrap()
            .into_rgb8();
        let (w, h) = r.bounds()[0];
        let near = (100..100 + w)
            .flat_map(|x| (90..90 + h).map(move |y| (x, y)))
            .any(|(x, y)| {
                let p = got.get_pixel(x, y).0;
                [0x4f, 0xc3, 0xf7]
                    .iter()
                    .zip(p)
                    .all(|(a, b)| u8::abs_diff(*a, b) <= 12)
            });
        assert!(near, "no pixel of the coloured text came through the codec");
    }

    #[test]
    fn our_frames_have_the_structure_of_trccs() {
        use super::super::jpegcheck::parse;
        for t in builtin() {
            let name = t.name.clone();
            let mut r = Renderer::new(loaded(t), Instant::now()).unwrap();
            let frames = Frames::default();
            r.update(&values(), &CLOCK, Instant::now(), &frames)
                .unwrap();
            let f = latest(&frames);
            let s = parse(&f[64..]).unwrap();
            let name = name.as_str();
            let mut order = TRCC_ORDER.to_vec();
            order.push(0xd9);
            assert_eq!(s.order, order, "{name}: marker order");
            assert_eq!(s.app0, TRCC_APP0, "{name}: JFIF 1.1, 96 dpi");
            assert_eq!(
                s.dqt,
                vec![(0, TRCC_DQT_Y.to_vec()), (1, TRCC_DQT_C.to_vec())],
                "{name}: quality 95 tables"
            );
            let sof = s.sof.unwrap();
            assert_eq!(
                (sof.0, sof.1, sof.2, sof.3),
                (0xc0, 8, 720, 1600),
                "{name}: baseline 8 bit"
            );
            assert_eq!(
                sof.4,
                vec![(1, 0x22, 0), (2, 0x11, 1), (3, 0x11, 1)],
                "{name}: 4:2:0, ids 1 to 3"
            );
            let totals: Vec<(u8, usize)> = s
                .dht
                .iter()
                .map(|(id, c)| (*id, c.iter().map(|n| usize::from(*n)).sum()))
                .collect();
            assert_eq!(
                totals,
                [(0x00, 12), (0x10, 162), (0x01, 12), (0x11, 162)],
                "{name}: standard Huffman tables"
            );
            assert_eq!(
                (s.dri, s.sos.len(), s.restarts),
                (None, 1, 0),
                "{name}: one scan, no restarts"
            );
            assert_eq!(
                s.sos[0],
                [3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0],
                "{name}: scan layout"
            );
        }
    }

    #[test]
    fn every_built_in_theme_renders_a_frame_the_guard_accepts() {
        for t in builtin() {
            let name = t.name.clone();
            let mut r = Renderer::new(loaded(t), Instant::now()).unwrap();
            assert!(r.has_font(), "no Windows font to draw {name} with");
            let frames = Frames::default();
            r.update(&values(), &CLOCK, Instant::now(), &frames)
                .unwrap();
            let f = latest(&frames);
            super::super::frame::check(&f).unwrap();
            assert!(f.len() < 512 * 1024, "{name}: {} bytes", f.len());
            let img = image::load_from_memory(&f[64..]).unwrap();
            assert_eq!((img.width(), img.height()), (1600, 720), "{name}");
        }
    }

    #[test]
    fn a_missing_sensor_shows_dashes_and_a_value_is_rounded() {
        let r = Renderer::new(loaded(builtin().remove(0)), Instant::now()).unwrap();
        let t = r.texts(&values(), &CLOCK);
        assert_eq!(t[0], "CPU 23%");
        assert_eq!(t[2], "RAM 49%");
        assert_eq!(t[3], "09:05");
        assert_eq!(t[5], "GPU --", "no GPU temperature");
        assert_eq!(r.texts(&Values::default(), &CLOCK)[0], "CPU --");
    }

    #[test]
    fn it_redraws_only_when_a_shown_value_changes() {
        let mut r = Renderer::new(loaded(builtin().remove(0)), Instant::now()).unwrap();
        let (frames, t0) = (Frames::default(), Instant::now());
        r.update(&values(), &CLOCK, t0, &frames).unwrap();
        let first = Arc::as_ptr(&frames.latest().unwrap());
        let later = t0 + Duration::from_secs(2);
        let mut same = values();
        same.cpu_usage = Some(23.2); // still shows 23
        r.update(&same, &CLOCK, later, &frames).unwrap();
        assert_eq!(Arc::as_ptr(&frames.latest().unwrap()), first, "no redraw");
        same.cpu_usage = Some(80.0);
        r.update(&same, &CLOCK, later, &frames).unwrap();
        assert_ne!(Arc::as_ptr(&frames.latest().unwrap()), first, "redrawn");
        let again = Arc::as_ptr(&frames.latest().unwrap());
        same.cpu_usage = Some(10.0);
        r.update(&same, &CLOCK, later + Duration::from_millis(100), &frames)
            .unwrap();
        assert_eq!(
            Arc::as_ptr(&frames.latest().unwrap()),
            again,
            "at most once a second"
        );
    }

    #[test]
    fn brightness_zero_is_near_black_and_full_is_not() {
        let mut theme = builtin().remove(1); // the gradient
        theme.cards.clear();
        let mut r = Renderer::new(loaded(theme), Instant::now()).unwrap();
        let frames = Frames::default();
        r.update(&values(), &CLOCK, Instant::now(), &frames)
            .unwrap();
        let bright = mean(&latest(&frames)[64..]);
        r.set_brightness(0);
        r.update(
            &values(),
            &CLOCK,
            Instant::now() + Duration::from_secs(2),
            &frames,
        )
        .unwrap();
        let dark = mean(&latest(&frames)[64..]);
        assert!(bright > 10.0 && dark < 2.0, "{bright} {dark}");
    }

    fn gif(frames: u8) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = GifEncoder::new(&mut out);
            e.set_repeat(Repeat::Infinite).unwrap();
            for i in 0..frames {
                let img = RgbaImage::from_pixel(16, 9, image::Rgba([i * 60, 0, 0, 255]));
                let delay = Delay::from_numer_denom_ms(100, 1);
                e.encode_frame(Frame::from_parts(img, 0, 0, delay)).unwrap();
            }
        }
        out
    }

    #[test]
    fn turning_the_preview_on_draws_at_once_without_a_value_changing() {
        let t0 = Instant::now();
        let mut r = Renderer::new(loaded(builtin().remove(0)), t0).unwrap();
        let frames = Frames::default();
        r.update(&values(), &CLOCK, t0, &frames).unwrap();
        // Same values a little later: nothing to redraw, as before.
        let later = t0 + REDRAW * 2;
        r.set_preview(true);
        r.update(&values(), &CLOCK, later, &frames).unwrap();
        assert!(
            r.take_preview().is_some(),
            "the first preview waited for a change"
        );
    }

    #[test]
    fn a_gif_advances_one_frame_at_a_time_and_is_capped_in_rate_and_count() {
        let t0 = Instant::now();
        let mut theme = builtin().remove(2);
        theme.cards.clear();
        theme.background.kind = BgKind::Gif;
        let mut g = Gif::open(gif(3), t0).unwrap();
        let red = |g: &Gif| g.frame.get_pixel(0, 0)[0];
        assert_eq!(red(&g), 0);
        assert!(g.next_at >= t0 + MIN_DELAY);
        g.advance(t0).unwrap();
        assert_eq!(red(&g), 60);
        g.advance(t0).unwrap();
        g.advance(t0).unwrap();
        assert_eq!(red(&g), 0, "wraps around");
        assert!(Gif::open(gif(0), t0).is_err());
        assert!(Gif::open(vec![1, 2, 3], t0).is_err());
        let mut r = Renderer {
            theme,
            base: Base::Gif(Box::new(g)),
            font: None,
            brightness: 100,
            key: String::new(),
            drawn: None,
            preview_on: false,
            preview_at: None,
            preview: None,
            bounds: Vec::new(),
        };
        let frames = Frames::default();
        let due = t0 + Duration::from_secs(1);
        r.update(&values(), &CLOCK, due, &frames).unwrap();
        let first = Arc::as_ptr(&frames.latest().unwrap());
        r.update(&values(), &CLOCK, due, &frames).unwrap();
        assert_eq!(
            Arc::as_ptr(&frames.latest().unwrap()),
            first,
            "next frame not due yet"
        );
        r.update(&values(), &CLOCK, due + Duration::from_secs(1), &frames)
            .unwrap();
        assert_ne!(Arc::as_ptr(&frames.latest().unwrap()), first);
    }
}
