// Derived from GPL-3.0 upstream protocol implementations (approved under D-7):
// - ferloom/Wireless-Device-Battery-Monitor @ de3c4573cb48dab4ce157c938f5db15e18f96f27
//   src/drivers/rog_omni.rs (GPL-3.0)
// - seerge/g-helper @ ddece35f5cb3b19b46ad88db1e06d3db036f511f
//   app/Peripherals/PeripheralsProvider.cs, Mouse/AsusMouse.cs, Mouse/Models/KerisIIAce.cs,
//   Keyboard/AsusKeyboard.cs, Keyboard/Models/Azoth.cs (GPL-3.0)
// See THIRD-PARTY-NOTICES.md at the repository root for full attribution.

//! Pure packet encoders and decoders for the ASUS ROG Omni Receiver (`0B05:1ACE`).
//! No hardware I/O lives in this file.
//!
//! Write encoders are kept here for unit testing with `FakeHid` only; production per-collection
//! allowlists in `specs.rs` refuse all write commands.

use super::specs::{KERIS_DPI_MAX, KERIS_DPI_MIN, KERIS_DPI_PROFILE_COUNT, KERIS_DPI_STEP};
use sysvane_wire::{RgbDevice, RgbModeCaps};

pub const RID_PAIRS: u8 = 0x01;
pub const RID_KEYBOARD: u8 = 0x02;
pub const RID_MOUSE: u8 = 0x03;

// ---------------------------------------------------------------------------
// Read requests (exact lengths enforced in specs.rs)
// ---------------------------------------------------------------------------

pub const fn pairs_request() -> [u8; 4] {
    [RID_PAIRS, 0xA0, 0x00, 0x00]
}

pub const fn keyboard_power_request() -> [u8; 3] {
    [RID_KEYBOARD, 0x12, 0x01]
}

pub const fn mouse_power_request() -> [u8; 3] {
    [RID_MOUSE, 0x12, 0x07]
}

/// Active profile & active DPI profile query (`AsusMouse.cs:917-951`).
pub const fn mouse_profile_request() -> [u8; 3] {
    [RID_MOUSE, 0x12, 0x00]
}

pub const fn mouse_booster_request() -> [u8; 4] {
    [RID_MOUSE, 0x7D, 0x20, 0x02]
}

pub const fn mouse_polling_rate_request() -> [u8; 4] {
    [RID_MOUSE, 0x12, 0x04, 0x00]
}

/// Keris II Ace has `HasXYDPI() == true` (`KerisIIAce.cs:57-60`), so DPI query uses sub-command `0x02`.
pub const fn mouse_dpi_request() -> [u8; 4] {
    [RID_MOUSE, 0x12, 0x04, 0x02]
}

/// Default lighting zone for `AsusMouse` is `Logo` (index `0x00`).
/// Omitted from production read-only allowlist because `rgb_devices` is disabled in read-only mode.
#[cfg_attr(not(test), allow(dead_code))]
pub const fn mouse_lighting_request() -> [u8; 4] {
    [RID_MOUSE, 0x12, 0x03, 0x00]
}

// ---------------------------------------------------------------------------
// Shared enums
// ---------------------------------------------------------------------------

/// Auto power-off / sleep timeout (`AsusMouse.cs:9-17`, `AsusKeyboard.cs:442-443`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerOffSetting {
    Minutes1 = 0,
    Minutes2 = 1,
    Minutes3 = 2,
    Minutes5 = 3,
    Minutes10 = 4,
    Never = 0xFF,
}

impl PowerOffSetting {
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Minutes1),
            1 => Some(Self::Minutes2),
            2 => Some(Self::Minutes3),
            3 => Some(Self::Minutes5),
            4 => Some(Self::Minutes10),
            0xFF => Some(Self::Never),
            _ => None,
        }
    }

    pub fn as_choice(self) -> &'static str {
        match self {
            Self::Minutes1 => "1",
            Self::Minutes2 => "2",
            Self::Minutes3 => "3",
            Self::Minutes5 => "5",
            Self::Minutes10 => "10",
            Self::Never => "never",
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_choice(s: &str) -> Option<Self> {
        match s {
            "1" => Some(Self::Minutes1),
            "2" => Some(Self::Minutes2),
            "3" => Some(Self::Minutes3),
            "5" => Some(Self::Minutes5),
            "10" => Some(Self::Minutes10),
            "never" => Some(Self::Never),
            _ => None,
        }
    }

    pub const fn all_choices() -> &'static [&'static str] {
        &["1", "2", "3", "5", "10", "never"]
    }
}

/// Mouse polling rate (`AsusMouse.cs:31-41`, `KerisIIAce.cs:25-34`, `AsusMouse.cs:1045-1057`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollingRate {
    Hz125 = 0,
    Hz250 = 1,
    Hz500 = 2,
    Hz1000 = 3,
    Hz2000 = 4,
    Hz4000 = 5,
    Hz8000 = 6,
}

impl PollingRate {
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Hz125),
            1 => Some(Self::Hz250),
            2 => Some(Self::Hz500),
            3 => Some(Self::Hz1000),
            4 => Some(Self::Hz2000),
            5 => Some(Self::Hz4000),
            6 => Some(Self::Hz8000),
            _ => None,
        }
    }

    pub fn as_choice(self) -> &'static str {
        match self {
            Self::Hz125 => "125",
            Self::Hz250 => "250",
            Self::Hz500 => "500",
            Self::Hz1000 => "1000",
            Self::Hz2000 => "2000",
            Self::Hz4000 => "4000",
            Self::Hz8000 => "8000",
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_choice(s: &str) -> Option<Self> {
        match s {
            "125" => Some(Self::Hz125),
            "250" => Some(Self::Hz250),
            "500" => Some(Self::Hz500),
            "1000" => Some(Self::Hz1000),
            "2000" => Some(Self::Hz2000),
            "4000" => Some(Self::Hz4000),
            "8000" => Some(Self::Hz8000),
            _ => None,
        }
    }

    pub fn supported_for_keris(booster: bool) -> &'static [Self] {
        if booster {
            &[
                Self::Hz125,
                Self::Hz250,
                Self::Hz500,
                Self::Hz1000,
                Self::Hz2000,
                Self::Hz4000,
                Self::Hz8000,
            ]
        } else {
            &[Self::Hz125, Self::Hz250, Self::Hz500, Self::Hz1000]
        }
    }
}

/// Mouse lighting modes supported by Keris II Ace (`KerisIIAce.cs:63-71`, `AsusMouse.cs:60-70`).
/// None of these 6 modes support speed, direction, or random color (`AsusMouse.cs:1970-1983`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseLightingMode {
    Static = 0x00,
    Breathing = 0x01,
    ColorCycle = 0x02,
    React = 0x04,
    BatteryState = 0x06,
    Off = 0xF0,
}

impl MouseLightingMode {
    /// Matches `AsusMouse.cs:1954-1962`: modes `> 0x06` (including `0xF0`) are treated as `Off`.
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0x00 => Some(Self::Static),
            0x01 => Some(Self::Breathing),
            0x02 => Some(Self::ColorCycle),
            0x04 => Some(Self::React),
            0x06 => Some(Self::BatteryState),
            0x07..=0xFF => Some(Self::Off),
            _ => None, // Unsupported mode IDs (e.g. Rainbow 0x03, Comet 0x05) on Keris II Ace
        }
    }

    pub fn as_name(self) -> &'static str {
        match self {
            Self::Static => "Static",
            Self::Breathing => "Breathing",
            Self::ColorCycle => "Color Cycle",
            Self::React => "Reactive",
            Self::BatteryState => "Battery State",
            Self::Off => "Off",
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "static" => Some(Self::Static),
            "breathing" => Some(Self::Breathing),
            "color cycle" | "colorcycle" => Some(Self::ColorCycle),
            "reactive" | "react" => Some(Self::React),
            "battery state" | "batterystate" => Some(Self::BatteryState),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn supports_color(self) -> bool {
        matches!(self, Self::Static | Self::Breathing | Self::React)
    }

    pub fn all_names() -> Vec<String> {
        [
            Self::Static,
            Self::Breathing,
            Self::ColorCycle,
            Self::React,
            Self::BatteryState,
            Self::Off,
        ]
        .into_iter()
        .map(|m| m.as_name().to_owned())
        .collect()
    }

    pub fn mode_caps() -> Vec<RgbModeCaps> {
        [
            Self::Static,
            Self::Breathing,
            Self::ColorCycle,
            Self::React,
            Self::BatteryState,
            Self::Off,
        ]
        .into_iter()
        .map(|m| RgbModeCaps {
            mode: m.as_name().to_owned(),
            color: m.supports_color(),
            speed: false,
            direction: false,
            brightness: m != Self::Off,
            per_zone: false,
        })
        .collect()
    }
}

/// Non-chunked keyboard lighting modes (`AsusKeyboard.cs:9-22`, `Azoth.cs:31-34`).
/// `Wave`, `Ripple`, and `Quicksand` are intentionally excluded because Azoth requires chunked
/// 16-byte sequences (`UsesChunkedWaveEffects() => true`). Used only by write encoders in tests.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardLightingMode {
    Static = 0,
    Breathing = 1,
    ColorCycle = 2,
    Reactive = 3,
    StarryNight = 6,
    Current = 8,
    RainDrop = 9,
    Direct = 15,
}

/// Decoded power/sleep response from keyboard (`02 12 01`) or mouse (`03 12 07`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAnswer {
    Online {
        percent: u8,
        charging: bool,
        sleep_timeout: Option<PowerOffSetting>,
        low_battery_warning: Option<u8>,
    },
    Asleep,
}

/// Decoded mouse logo lighting setting (`03 12 03 00`).
/// Keris II Ace supports none of direction, random_color, or speed (`AsusMouse.cs:1970-1983`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseLighting {
    pub mode: MouseLightingMode,
    pub brightness: u8,
    pub color: [u8; 3],
}

impl MouseLighting {
    pub fn to_rgb_device(self, name: &str) -> RgbDevice {
        RgbDevice {
            index: 0,
            name: name.to_owned(),
            modes: MouseLightingMode::all_names(),
            mode: self.mode.as_name().to_owned(),
            color: format!(
                "{:02X}{:02X}{:02X}",
                self.color[0], self.color[1], self.color[2]
            ),
            brightness: self.brightness,
            speed: None,
            direction: None,
            mode_caps: MouseLightingMode::mode_caps(),
            zones: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Decoders & header matching
// ---------------------------------------------------------------------------

pub fn is_error_frame(r: &[u8]) -> bool {
    r.len() >= 3 && r[1] == 0xFF && r[2] == 0xAA
}

/// Empty packet returned by mice when idle/broken (`AsusMouse.cs:666-672`).
pub fn is_empty_frame(r: &[u8]) -> bool {
    r.len() >= 4 && r[1] == 0 && r[2] == 0 && r[3] == 0
}

/// Checks if `r` matches the expected `match_len`-byte prefix of `req` (or is an `FF AA` error
/// frame for the same report ID).
pub fn matches_reply_header(req: &[u8], r: &[u8], match_len: usize) -> bool {
    if r.is_empty() || req.is_empty() || r[0] != req[0] {
        return false;
    }
    if is_error_frame(r) {
        return true;
    }
    let need = match_len.min(req.len()).max(1);
    r.len() >= need && r[..need] == req[..need]
}

/// Decodes the pair list reply to `[0x01, 0xA0, 0x00, 0x00]` (report ID included).
/// Source: `rog_omni.rs:92-108`, `PeripheralsProvider.cs:745-780`.
/// Checks only `r[0..2] == [0x01, 0xA0]` (tolerant of flags/counters in bytes `[2..=3]`).
pub fn decode_pairs(r: &[u8]) -> Option<Vec<u16>> {
    if r.len() < 4 || r[0] != RID_PAIRS || r[1] != 0xA0 {
        return None;
    }
    let mut out = Vec::new();
    let mut off = 5;
    while off + 3 < r.len() {
        let pid = u16::from_le_bytes([r[off], r[off + 1]]);
        if pid == 0 {
            break;
        }
        if !out.contains(&pid) {
            out.push(pid);
        }
        off += 4;
    }
    Some(out)
}

/// Decodes the keyboard reply to `[0x02, 0x12, 0x01]` for Azoth (`level_at = 6`).
/// Source: `rog_omni.rs:121-138`, `AsusKeyboard.cs:409-445`.
pub fn decode_keyboard_power(r: &[u8]) -> Option<PowerAnswer> {
    if r.first() != Some(&RID_KEYBOARD) {
        return None;
    }
    if is_error_frame(r) {
        return Some(PowerAnswer::Asleep);
    }
    if r.len() <= 9 || r[..3] != keyboard_power_request() {
        return None;
    }
    let level = r[6];
    if level > 100 {
        return None;
    }
    let charging = r[9] == 1;
    let sleep_timeout = PowerOffSetting::from_byte(r[7]);
    Some(PowerAnswer::Online {
        percent: level,
        charging,
        sleep_timeout,
        low_battery_warning: None,
    })
}

/// Decodes the mouse reply to `[0x03, 0x12, 0x07]`.
/// Source: `rog_omni.rs:139-155`, `AsusMouse.cs:787-824`.
pub fn decode_mouse_power(r: &[u8]) -> Option<PowerAnswer> {
    if r.first() != Some(&RID_MOUSE) {
        return None;
    }
    if is_error_frame(r) {
        return Some(PowerAnswer::Asleep);
    }
    if r.len() < 11 || r[..3] != mouse_power_request() || r[5] > 100 {
        return None;
    }
    // G-Helper & WDBM: a mouse in standby stops reporting its level (reads 0).
    if r[5] == 0 {
        return Some(PowerAnswer::Asleep);
    }
    let sleep_timeout = PowerOffSetting::from_byte(r[6]);
    let low_battery_warning = (r[7] <= 50).then_some(r[7]);
    Some(PowerAnswer::Online {
        percent: r[5],
        charging: r[10] != 0,
        sleep_timeout,
        low_battery_warning,
    })
}

/// Decodes the active DPI profile (1..=4) from reply to `[0x03, 0x12, 0x00]`.
/// Source: `AsusMouse.cs:917-951`.
pub fn decode_mouse_active_dpi_profile(r: &[u8]) -> Option<u8> {
    if r.len() < 13 || r[..4] != [RID_MOUSE, 0x12, 0x00, 0x00] {
        return None;
    }
    let profile = r[12];
    (1..=KERIS_DPI_PROFILE_COUNT as u8)
        .contains(&profile)
        .then_some(profile)
}

/// Decodes Booster dongle capability reply to `[0x03, 0x7D, 0x20, 0x02]`.
/// Source: `PeripheralsProvider.cs:709-712` (checks only `[0x03, 0x7D]` because upstream does not
/// verify bytes `[2..=3]`).
pub fn decode_mouse_booster(r: &[u8]) -> Option<bool> {
    if r.len() < 6 || r[0] != RID_MOUSE || r[1] != 0x7D {
        return None;
    }
    Some(r[5] == 0x01)
}

/// Decodes mouse polling rate from reply to `[0x03, 0x12, 0x04, 0x00]`.
/// Source: `AsusMouse.cs:1081-1114`.
///
/// When `booster` is `None` (unknown because `03 7D 20 02` failed), refuses to guess whenever the
/// high nibble is non-zero (could be a 2000/4000/8000 Hz Booster rate).
pub fn decode_mouse_polling_rate(r: &[u8], booster: Option<bool>) -> Option<PollingRate> {
    if r.len() < 14 || r[..4] != mouse_polling_rate_request() {
        return None;
    }
    let raw = r[13];
    let high = (raw >> 4) & 0x0F;
    let (code, known_booster) = match booster {
        Some(true) => (if high > 0 { high } else { raw & 0x07 }, true),
        Some(false) => (raw & 0x07, false),
        None => {
            if high > 0 {
                return None;
            }
            (raw & 0x07, false)
        }
    };
    let rate = PollingRate::from_byte(code)?;
    if PollingRate::supported_for_keris(known_booster).contains(&rate) {
        Some(rate)
    } else {
        None
    }
}

/// Decodes up to 4 DPI profiles from reply to `[0x03, 0x12, 0x04, 0x02]` (XY DPI layout).
/// Source: `AsusMouse.cs:1447-1468` (`KerisIIAce.cs:14-17,43-46,57-60`).
pub fn decode_mouse_dpi_profiles(r: &[u8]) -> Option<Vec<i64>> {
    // 4 profiles * 4 bytes each starting at offset 5 => need at least 21 bytes.
    if r.len() < 5 + KERIS_DPI_PROFILE_COUNT * 4 || r[..4] != mouse_dpi_request() {
        return None;
    }
    let step = KERIS_DPI_STEP;
    let mut out = Vec::with_capacity(KERIS_DPI_PROFILE_COUNT);
    for i in 0..KERIS_DPI_PROFILE_COUNT {
        let off = 5 + i * 4;
        let raw = u16::from_le_bytes([r[off], r[off + 1]]) as i64;
        let dpi = raw.checked_mul(step)?.checked_add(step)?;
        if !(KERIS_DPI_MIN..=KERIS_DPI_MAX).contains(&dpi) {
            return None;
        }
        out.push(dpi);
    }
    Some(out)
}

/// Decodes mouse logo lighting from reply to `[0x03, 0x12, 0x03, 0x00]`.
/// Source: `AsusMouse.cs:2092-2126`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn decode_mouse_lighting(r: &[u8]) -> Option<MouseLighting> {
    if r.len() < 10 || r[..3] != [RID_MOUSE, 0x12, 0x03] {
        return None;
    }
    let mode = MouseLightingMode::from_byte(r[5])?;
    let brightness = r[6];
    if brightness > 100 {
        return None;
    }
    Some(MouseLighting {
        mode,
        brightness,
        color: [r[7], r[8], r[9]],
    })
}

// ---------------------------------------------------------------------------
// Write encoders (unit-tested with FakeHid ONLY; DISABLED in production)
// ---------------------------------------------------------------------------

#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_mouse_save() -> [u8; 3] {
    // Source: g-helper AsusMouse.cs:2249-2252
    [RID_MOUSE, 0x50, 0x03]
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_mouse_dpi(profile: u8, dpi: i64, color: [u8; 3]) -> Result<[u8; 10], String> {
    // Source: g-helper AsusMouse.cs:1424-1445 (Keris II Ace has HasDPIColors() == true)
    if !(1..=KERIS_DPI_PROFILE_COUNT as u8).contains(&profile) {
        return Err(format!("invalid DPI profile {profile}"));
    }
    if !(KERIS_DPI_MIN..=KERIS_DPI_MAX).contains(&dpi)
        || (dpi - KERIS_DPI_MIN) % KERIS_DPI_STEP != 0
    {
        return Err(format!(
            "DPI must be {KERIS_DPI_MIN}..={KERIS_DPI_MAX} in steps of {KERIS_DPI_STEP}, got {dpi}"
        ));
    }
    let encoded = ((dpi - KERIS_DPI_STEP) / KERIS_DPI_STEP) as u16;
    let [lo, hi] = encoded.to_le_bytes();
    Ok([
        RID_MOUSE,
        0x51,
        0x31,
        profile - 1,
        0x00,
        lo,
        hi,
        color[0],
        color[1],
        color[2],
    ])
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_mouse_polling_rate(rate: PollingRate, booster: bool) -> Result<[u8; 6], String> {
    // Source: g-helper AsusMouse.cs:1068-1071
    if !PollingRate::supported_for_keris(booster).contains(&rate) {
        return Err(format!(
            "polling rate {} Hz not supported without Booster",
            rate.as_choice()
        ));
    }
    Ok([RID_MOUSE, 0x51, 0x31, 0x04, 0x00, rate as u8])
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_mouse_energy(
    power_off: PowerOffSetting,
    low_battery_warning: u8,
) -> Result<[u8; 8], String> {
    // Source: g-helper AsusMouse.cs:824-827
    if low_battery_warning > 50 {
        return Err(format!(
            "low battery warning must be 0..=50%, got {low_battery_warning}"
        ));
    }
    Ok([
        RID_MOUSE,
        0x51,
        0x37,
        0x00,
        0x00,
        power_off as u8,
        0x00,
        low_battery_warning,
    ])
}

/// Encodes mouse logo lighting for Keris II Ace.
/// Source: `AsusMouse.cs:2082-2089` + `1970-1983`: bytes `[10..=12]` (direction, random color,
/// speed) are always `0x00` because none of Keris II Ace's 6 modes support them.
#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_mouse_lighting(setting: MouseLighting) -> Result<[u8; 13], String> {
    if setting.brightness > 100 {
        return Err(format!(
            "mouse brightness must be 0..=100, got {}",
            setting.brightness
        ));
    }
    Ok([
        RID_MOUSE,
        0x51,
        0x28,
        0x00,
        0x00,
        setting.mode as u8,
        setting.brightness,
        setting.color[0],
        setting.color[1],
        setting.color[2],
        0x00,
        0x00,
        0x00,
    ])
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_keyboard_sleep(power_off: PowerOffSetting) -> [u8; 6] {
    // Source: g-helper AsusKeyboard.cs:400-407
    [RID_KEYBOARD, 0x51, 0x38, 0x00, 0x00, power_off as u8]
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_keyboard_lighting_save() -> [u8; 3] {
    // Source: g-helper AsusKeyboard.cs:789-794
    [RID_KEYBOARD, 0x50, 0x55]
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_keyboard_lighting(
    mode: KeyboardLightingMode,
    color: [u8; 3],
    color2: [u8; 3],
    speed: u8,
    brightness: u8,
) -> Result<[u8; 19], String> {
    // Source: g-helper AsusKeyboard.cs:616-649 (Wave/Ripple/Quicksand omitted: require chunking)
    if brightness > 100 {
        return Err(format!(
            "keyboard brightness must be 0..=100, got {brightness}"
        ));
    }
    let mut p = [0u8; 19];
    p[0] = RID_KEYBOARD;
    p[1] = 0x51;
    p[2] = 0x2C;
    p[3] = mode as u8;
    p[5] = speed;
    p[6] = brightness;
    p[9] = 0x02;
    let dual_ok = matches!(
        mode,
        KeyboardLightingMode::Breathing
            | KeyboardLightingMode::Reactive
            | KeyboardLightingMode::StarryNight
            | KeyboardLightingMode::Current
            | KeyboardLightingMode::RainDrop
    );
    if color == [0, 0, 0] {
        p[7] = 1;
    } else if dual_ok && color2 != [0, 0, 0] {
        p[7] = 16;
    }
    p[10..13].copy_from_slice(&color);
    p[13..16].copy_from_slice(&color2);
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(head: &[u8]) -> Vec<u8> {
        let mut f = vec![0u8; 64];
        f[..head.len()].copy_from_slice(head);
        f
    }

    #[test]
    fn requests_match_upstream_bytes() {
        assert_eq!(pairs_request(), [0x01, 0xA0, 0x00, 0x00]);
        assert_eq!(keyboard_power_request(), [0x02, 0x12, 0x01]);
        assert_eq!(mouse_power_request(), [0x03, 0x12, 0x07]);
        assert_eq!(mouse_profile_request(), [0x03, 0x12, 0x00]);
        assert_eq!(mouse_booster_request(), [0x03, 0x7D, 0x20, 0x02]);
        assert_eq!(mouse_polling_rate_request(), [0x03, 0x12, 0x04, 0x00]);
        assert_eq!(mouse_dpi_request(), [0x03, 0x12, 0x04, 0x02]);
        assert_eq!(mouse_lighting_request(), [0x03, 0x12, 0x03, 0x00]);
    }

    #[test]
    fn matches_reply_header_tolerates_nonzero_bytes_2_3_where_upstream_does() {
        // Pair list: only [0x01, 0xA0] required.
        assert!(matches_reply_header(
            &pairs_request(),
            &frame(&[0x01, 0xA0, 0x01, 0x02, 0x00, 0x85, 0x1A, 0x00, 0x00]),
            2
        ));
        assert!(!matches_reply_header(
            &pairs_request(),
            &frame(&[0x01, 0x99, 0x00, 0x00]),
            2
        ));
        // Booster: only [0x03, 0x7D] required.
        assert!(matches_reply_header(
            &mouse_booster_request(),
            &frame(&[0x03, 0x7D, 0x21, 0x00, 0x00, 0x01]),
            2
        ));
        // Lighting: 3 bytes [0x03, 0x12, 0x03] matching G-Helper.
        assert!(matches_reply_header(
            &mouse_lighting_request(),
            &frame(&[0x03, 0x12, 0x03, 0x01, 0x00, 0x00, 50, 1, 2, 3]),
            3
        ));
        // Polling rate & DPI keep strict 4-byte match matching G-Helper matchLength=4.
        assert!(!matches_reply_header(
            &mouse_polling_rate_request(),
            &frame(&[0x03, 0x12, 0x04, 0x02]),
            4
        ));
        assert!(matches_reply_header(
            &mouse_dpi_request(),
            &frame(&[0x03, 0x12, 0x04, 0x02]),
            4
        ));
        // Empty frame detection.
        assert!(is_empty_frame(&frame(&[0x03, 0x00, 0x00, 0x00])));
        assert!(!is_empty_frame(&frame(&[0x03, 0x12, 0x00, 0x00])));
    }

    #[test]
    fn decodes_pair_lists_and_rejects_corrupt_frames() {
        let r = frame(&[
            0x01, 0xA0, 0x00, 0x00, 0x00, 0x94, 0x1A, 0x00, 0x00, 0x85, 0x1A, 0x00, 0x00,
        ]);
        assert_eq!(decode_pairs(&r), Some(vec![0x1A94, 0x1A85]));

        // Non-zero bytes [2..=3] still decode cleanly.
        let nonzero = frame(&[
            0x01, 0xA0, 0x01, 0x04, 0x00, 0x85, 0x1A, 0x00, 0x00, 0x1A, 0x1B, 0x00, 0x00,
        ]);
        assert_eq!(decode_pairs(&nonzero), Some(vec![0x1A85, 0x1B1A]));

        let swapped = frame(&[
            0x01, 0xA0, 0x00, 0x00, 0x00, 0x18, 0x1B, 0x00, 0x00, 0x85, 0x1A, 0x00, 0x00,
        ]);
        assert_eq!(decode_pairs(&swapped), Some(vec![0x1B18, 0x1A85]));

        let dup = frame(&[
            0x01, 0xA0, 0x00, 0x00, 0x00, 0x85, 0x1A, 0x00, 0x00, 0x85, 0x1A, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x1A, 0x1B, 0x00, 0x00,
        ]);
        assert_eq!(decode_pairs(&dup), Some(vec![0x1A85]));

        assert_eq!(decode_pairs(&[0x01, 0xA0]), None);
        assert_eq!(
            decode_pairs(&frame(&[0x02, 0xA0, 0, 0, 0, 0x85, 0x1A])),
            None
        );
        assert_eq!(
            decode_pairs(&frame(&[0x01, 0x99, 0, 0, 0, 0x85, 0x1A])),
            None
        );
    }

    #[test]
    fn decodes_keyboard_power_and_handles_sleep_and_bad_values() {
        let mut r = frame(&[0x02, 0x12, 0x01]);
        r[6] = 77;
        r[7] = 3;
        r[9] = 1;
        assert_eq!(
            decode_keyboard_power(&r),
            Some(PowerAnswer::Online {
                percent: 77,
                charging: true,
                sleep_timeout: Some(PowerOffSetting::Minutes5),
                low_battery_warning: None,
            })
        );
        r[7] = 0xFF;
        r[9] = 0;
        assert_eq!(
            decode_keyboard_power(&r),
            Some(PowerAnswer::Online {
                percent: 77,
                charging: false,
                sleep_timeout: Some(PowerOffSetting::Never),
                low_battery_warning: None,
            })
        );
        r[7] = 0x09;
        assert_eq!(
            decode_keyboard_power(&r),
            Some(PowerAnswer::Online {
                percent: 77,
                charging: false,
                sleep_timeout: None,
                low_battery_warning: None,
            })
        );
        r[6] = 0;
        assert_eq!(
            decode_keyboard_power(&r),
            Some(PowerAnswer::Online {
                percent: 0,
                charging: false,
                sleep_timeout: None,
                low_battery_warning: None,
            })
        );
        r[6] = 101;
        assert_eq!(decode_keyboard_power(&r), None);
        assert_eq!(
            decode_keyboard_power(&frame(&[0x02, 0xFF, 0xAA])),
            Some(PowerAnswer::Asleep)
        );
        assert_eq!(
            decode_keyboard_power(&[0x02, 0x12, 0x01, 0, 0, 0, 50]),
            None
        );
        assert_eq!(decode_keyboard_power(&frame(&[0x02, 0x12, 0x00])), None);
        assert_eq!(decode_keyboard_power(&frame(&[0x03, 0x12, 0x01])), None);
    }

    #[test]
    fn decodes_mouse_power_and_handles_sleep_and_bad_values() {
        let mut r = frame(&[0x03, 0x12, 0x07]);
        r[5] = 64;
        r[6] = 2;
        r[7] = 20;
        r[10] = 1;
        assert_eq!(
            decode_mouse_power(&r),
            Some(PowerAnswer::Online {
                percent: 64,
                charging: true,
                sleep_timeout: Some(PowerOffSetting::Minutes3),
                low_battery_warning: Some(20),
            })
        );
        r[5] = 0;
        r[10] = 0;
        assert_eq!(decode_mouse_power(&r), Some(PowerAnswer::Asleep));
        assert_eq!(
            decode_mouse_power(&frame(&[0x03, 0xFF, 0xAA])),
            Some(PowerAnswer::Asleep)
        );
        r[5] = 105;
        assert_eq!(decode_mouse_power(&r), None);
        r[5] = 50;
        r[7] = 80;
        assert_eq!(
            decode_mouse_power(&r),
            Some(PowerAnswer::Online {
                percent: 50,
                charging: false,
                sleep_timeout: Some(PowerOffSetting::Minutes3),
                low_battery_warning: None,
            })
        );
        assert_eq!(decode_mouse_power(&[0x03, 0x12, 0x07, 0, 0, 50]), None);
        assert_eq!(decode_mouse_power(&frame(&[0x03, 0x12, 0x06])), None);
        assert_eq!(decode_mouse_power(&frame(&[0x02, 0x12, 0x07])), None);
    }

    #[test]
    fn decodes_mouse_profile_booster_polling_dpi_and_lighting() {
        let mut prof = frame(&[0x03, 0x12, 0x00, 0x00]);
        prof[12] = 3;
        assert_eq!(decode_mouse_active_dpi_profile(&prof), Some(3));
        prof[12] = 0;
        assert_eq!(decode_mouse_active_dpi_profile(&prof), None);
        prof[12] = 5;
        assert_eq!(decode_mouse_active_dpi_profile(&prof), None);
        assert_eq!(decode_mouse_active_dpi_profile(&prof[..10]), None);

        let mut b = frame(&[0x03, 0x7D, 0x20, 0x02]);
        b[5] = 0x01;
        assert_eq!(decode_mouse_booster(&b), Some(true));
        b[2] = 0x99; // tolerant of bytes [2..=3]
        assert_eq!(decode_mouse_booster(&b), Some(true));
        b[5] = 0x00;
        assert_eq!(decode_mouse_booster(&b), Some(false));
        assert_eq!(decode_mouse_booster(&[0x03, 0x7D, 0x20]), None);
        assert_eq!(decode_mouse_booster(&frame(&[0x03, 0xFF, 0xAA])), None);

        let mut pr = frame(&[0x03, 0x12, 0x04, 0x00]);
        pr[13] = 0x03;
        assert_eq!(
            decode_mouse_polling_rate(&pr, Some(false)),
            Some(PollingRate::Hz1000)
        );
        assert_eq!(
            decode_mouse_polling_rate(&pr, None),
            Some(PollingRate::Hz1000)
        );
        pr[13] = 0x53; // high nibble 5 = 4000 Hz on Booster; refuse to guess when booster is None!
        assert_eq!(
            decode_mouse_polling_rate(&pr, Some(true)),
            Some(PollingRate::Hz4000)
        );
        assert_eq!(
            decode_mouse_polling_rate(&pr, Some(false)),
            Some(PollingRate::Hz1000)
        );
        assert_eq!(decode_mouse_polling_rate(&pr, None), None);
        pr[13] = 0x06;
        assert_eq!(decode_mouse_polling_rate(&pr, Some(false)), None);
        assert_eq!(
            decode_mouse_polling_rate(&pr, Some(true)),
            Some(PollingRate::Hz8000)
        );
        pr[13] = 0x07;
        assert_eq!(decode_mouse_polling_rate(&pr, Some(true)), None);

        let mut dpi = frame(&[0x03, 0x12, 0x04, 0x02]);
        let vals = [400i64, 800, 1600, 3200];
        for (i, &v) in vals.iter().enumerate() {
            let raw = ((v - 50) / 50) as u16;
            let [lo, hi] = raw.to_le_bytes();
            dpi[5 + i * 4] = lo;
            dpi[5 + i * 4 + 1] = hi;
        }
        assert_eq!(decode_mouse_dpi_profiles(&dpi), Some(vals.to_vec()));
        let bad_raw = 900u16;
        dpi[5] = bad_raw.to_le_bytes()[0];
        dpi[6] = bad_raw.to_le_bytes()[1];
        assert_eq!(decode_mouse_dpi_profiles(&dpi), None);
        assert_eq!(decode_mouse_dpi_profiles(&dpi[..15]), None);

        // Lighting: no guessed speed/direction on Keris II Ace.
        let mut rgb = frame(&[0x03, 0x12, 0x03, 0x01]);
        rgb[5] = 0x00;
        rgb[6] = 80;
        rgb[7] = 0x3E;
        rgb[8] = 0xCF;
        rgb[9] = 0x8E;
        let lit = decode_mouse_lighting(&rgb).unwrap();
        assert_eq!(lit.mode, MouseLightingMode::Static);
        assert_eq!(lit.brightness, 80);
        assert_eq!(lit.color, [0x3E, 0xCF, 0x8E]);
        let dev = lit.to_rgb_device("ROG Keris II Ace");
        assert_eq!(dev.color, "3ECF8E");
        assert_eq!(dev.speed, None);
        assert_eq!(dev.direction, None);
        rgb[5] = 0xF0;
        assert_eq!(
            decode_mouse_lighting(&rgb).unwrap().mode,
            MouseLightingMode::Off
        );
        rgb[6] = 101;
        assert_eq!(decode_mouse_lighting(&rgb), None);
        rgb[6] = 50;
        rgb[5] = 0x03;
        assert_eq!(decode_mouse_lighting(&rgb), None);
    }

    #[test]
    fn write_encoders_match_ghelper_bytes_and_validate_bounds() {
        assert_eq!(
            encode_mouse_dpi(2, 1600, [0xFF, 0x00, 0x80]).unwrap(),
            [0x03, 0x51, 0x31, 0x01, 0x00, 31, 0, 0xFF, 0x00, 0x80]
        );
        assert!(encode_mouse_dpi(0, 1600, [0, 0, 0]).is_err());
        assert!(encode_mouse_dpi(1, 50, [0, 0, 0]).is_err());
        assert!(encode_mouse_dpi(1, 1625, [0, 0, 0]).is_err());
        assert!(encode_mouse_dpi(1, 42_050, [0, 0, 0]).is_err());

        assert_eq!(
            encode_mouse_polling_rate(PollingRate::Hz1000, false).unwrap(),
            [0x03, 0x51, 0x31, 0x04, 0x00, 3]
        );
        assert!(encode_mouse_polling_rate(PollingRate::Hz4000, false).is_err());
        assert_eq!(
            encode_mouse_polling_rate(PollingRate::Hz4000, true).unwrap(),
            [0x03, 0x51, 0x31, 0x04, 0x00, 5]
        );

        assert_eq!(
            encode_mouse_energy(PowerOffSetting::Minutes5, 20).unwrap(),
            [0x03, 0x51, 0x37, 0x00, 0x00, 3, 0x00, 20]
        );
        assert!(encode_mouse_energy(PowerOffSetting::Minutes5, 51).is_err());
        assert_eq!(encode_mouse_save(), [0x03, 0x50, 0x03]);

        // Bytes [10..=12] MUST be 0x00 for all Keris II Ace modes (AsusMouse.cs:2086-2088).
        assert_eq!(
            encode_mouse_lighting(MouseLighting {
                mode: MouseLightingMode::Static,
                brightness: 50,
                color: [0x11, 0x22, 0x33],
            })
            .unwrap(),
            [
                0x03, 0x51, 0x28, 0x00, 0x00, 0x00, 50, 0x11, 0x22, 0x33, 0x00, 0x00, 0x00
            ]
        );

        assert_eq!(
            encode_keyboard_sleep(PowerOffSetting::Never),
            [0x02, 0x51, 0x38, 0x00, 0x00, 0xFF]
        );
        assert_eq!(encode_keyboard_lighting_save(), [0x02, 0x50, 0x55]);
        let kb = encode_keyboard_lighting(
            KeyboardLightingMode::Static,
            [0x3E, 0xCF, 0x8E],
            [0, 0, 0],
            30,
            75,
        )
        .unwrap();
        assert_eq!(
            kb[..13],
            [0x02, 0x51, 0x2C, 0, 0, 30, 75, 0, 0, 2, 0x3E, 0xCF, 0x8E]
        );
        let breath = encode_keyboard_lighting(
            KeyboardLightingMode::Breathing,
            [0xFF, 0x00, 0x00],
            [0x00, 0x00, 0xFF],
            30,
            80,
        )
        .unwrap();
        assert_eq!(breath[7], 16);
        assert!(
            encode_keyboard_lighting(KeyboardLightingMode::Static, [0, 0, 0], [0, 0, 0], 30, 101)
                .is_err()
        );
    }
}
