// Based on Sapd/HeadsetControl (GPL-3.0-or-later)
// Repository: https://github.com/Sapd/HeadsetControl
// Commit: 580e62d43a1f6bb9be0c2f90a589fc68a2ae6c25
// Files:
//   - lib/device.hpp (line 12: VENDOR_STEELSERIES)
//   - lib/devices/protocols/steelseries_protocol.hpp (lines 246, 253-269, 302, 315)
//   - lib/devices/steelseries_arctis_nova_3p_wireless.hpp (lines 26, 30-83, 102-105, 160-350)
//   - Relevant upstream fixes:
//     - #556 (9ab503180df2b172812fcc8ae26818af5f6525eb): output reports on Windows;
//       PR #556 live capture documents data[1]: 0x03 online / 0x02 off, data[4]: 0x01 charging / 0x03 discharging
//     - #589 (29fde414b9a3efed20f08934e67dc034e09a94cf): mic volume range 0..=15
// License: GNU General Public License v3.0 (see COPYING in this directory).

//! Pure protocol encoding and decoding for SteelSeries Arctis Nova 3P Wireless (`1038:2269`).
//! No hardware I/O lives here.

/// SteelSeries USB Vendor ID (`lib/device.hpp:12`).
pub const VENDOR_ID: u16 = 0x1038;
/// Arctis Nova 3P Wireless USB Product ID (`steelseries_arctis_nova_3p_wireless.hpp:26`).
pub const PRODUCT_ID_NOVA_3P: u16 = 0x2269;

/// HID interface matcher from `steelseries_arctis_nova_3p_wireless.hpp:102-105`.
/// Matches only the vendor-defined control interface (`MI_03`), never audio (`MI_00`),
/// consumer control (`MI_04`), or the second vendor-defined interface (`MI_05`).
pub const CONTROL_USAGE_PAGE: u16 = 0xFFC0;
pub const CONTROL_USAGE_ID: u16 = 0x0001;
pub const CONTROL_INTERFACE: i32 = 3;

/// Standard SteelSeries Nova report payload length (`steelseries_protocol.hpp:246`).
pub const MSG_SIZE: usize = 64;

/// Outbound report ID `0x00` + opcode byte.
/// Read status query (`steelseries_protocol.hpp:253-269`, line 255).
pub const QUERY_STATUS: [u8; 2] = [0x00, 0xB0];
/// Save current settings to persistent device flash (`steelseries_arctis_nova_3p_wireless.hpp:160-164`).
#[cfg(test)]
pub const CMD_SAVE_STATE: [u8; 2] = [0x00, 0x09];

/// Response opcode echoed in status reports (`steelseries_protocol.hpp:315`).
pub const STATUS_OPCODE: u8 = 0xB0;
/// `data[1]` value when headset is powered off / disconnected while dongle stays plugged in
/// (`steelseries_arctis_nova_3p_wireless.hpp:179, 182`; PR #556 notes `0x03` = online / `0x02` = off).
pub const HEADSET_OFFLINE: u8 = 0x02;
/// `data[4]` value when headset is charging (`steelseries_arctis_nova_3p_wireless.hpp:180, 187`; PR #556).
pub const HEADSET_CHARGING: u8 = 0x01;
/// `data[4]` value when headset is discharging (live Windows 11 capture in PR #556 / `9ab50318`).
pub const HEADSET_DISCHARGING: u8 = 0x03;

/// Hardware setting bounds from `steelseries_arctis_nova_3p_wireless.hpp`.
pub const SIDETONE_MIN: u8 = 0;
/// `map(level, 0, 128, 0, 0x0a)` (line 202): 0 = off, 1..=10 = active levels.
pub const SIDETONE_MAX: u8 = 10;

pub const MIC_VOLUME_MIN: u8 = 0;
/// `map(volume, 0, 128, 0, 0x0f)` (line 264, fixed in #589 / commit 29fde414).
pub const MIC_VOLUME_MAX: u8 = 15;

/// Discrete inactive auto-off minutes (`steelseries_arctis_nova_3p_wireless.hpp:222-246`).
/// `0` means never turn off.
pub const AUTO_OFF_CHOICES: &[&str] = &["0", "1", "5", "10", "15", "30", "45", "60", "75", "90"];

/// EQ band count and limits (`steelseries_arctis_nova_3p_wireless.hpp:30-45`).
/// Compiled only in tests until write commands are approved.
#[cfg(test)]
pub const EQ_BANDS: usize = 10;
/// Gain bounds in tenths of a dB (`-12.0..=+12.0 dB`, step `0.1 dB`).
#[cfg(test)]
pub const EQ_GAIN_MIN_TENTHS: i8 = -120;
#[cfg(test)]
pub const EQ_GAIN_MAX_TENTHS: i8 = 120;
/// Default peaking filter byte (`getFilterByte(Peaking) = 1`, lines 54-72).
/// Other parametric filter bytes documented for reference (not yet exposed in UI):
/// `LowPass = 2`, `HighPass = 3`, `LowShelf = 4`, `HighShelf = 5`, `Notch = 6`.
/// Unused parametric bands use frequency `20001` (`0x4E21`, line 40).
#[cfg(test)]
pub const EQ_FILTER_PEAKING: u8 = 0x01;
/// Default Q-factor: `1.414 * 1000 = 1414 = 0x0586` (little-endian `[0x86, 0x05]`, lines 336-338).
#[cfg(test)]
pub const EQ_DEFAULT_Q_LE: [u8; 2] = [0x86, 0x05];

/// Default 10-band frequencies in Hz (`steelseries_arctis_nova_3p_wireless.hpp:43-45`).
#[cfg(test)]
pub const EQ_BAND_FREQUENCIES: [u16; EQ_BANDS] =
    [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];

/// Preset gains in **exact tenths of a dB** (`steelseries_arctis_nova_3p_wireless.hpp:48-51`).
/// Integer tenths avoid the IEEE-754 `f32` truncation quirk in upstream `encodeGain()`
/// (for example `3.5f / 0.1f == 34.999996f` truncating to `34` instead of `35`).
#[cfg(test)]
pub const PRESET_FLAT_TENTHS: [i8; EQ_BANDS] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
#[cfg(test)]
pub const PRESET_BASS_TENTHS: [i8; EQ_BANDS] = [35, 55, 40, 10, -15, -15, -10, -10, -10, -10];
#[cfg(test)]
pub const PRESET_FOCUS_TENTHS: [i8; EQ_BANDS] = [-50, -35, -10, -35, -25, 40, 60, -35, 0, 0];
#[cfg(test)]
pub const PRESET_SMILEY_TENTHS: [i8; EQ_BANDS] = [30, 35, 15, -15, -40, -40, -25, 15, 30, 40];

pub const EQ_PRESET_CHOICES: &[&str] = &["flat", "bass", "focus", "smiley"];

/// Parsed response to a `0xB0` status query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusReading {
    /// Headset is powered off, asleep, or out of range while the dongle stays connected (`data[1] == 0x02`).
    Offline,
    /// Headset answered with a valid battery percentage (`0..=100`).
    /// `charging` is `Some(true)` for `0x01`, `Some(false)` for `0x03` (PR #556 / `9ab50318`),
    /// and `None` for any other byte (including `0x00`, which is not documented by upstream).
    Online { percent: u8, charging: Option<bool> },
}

/// Reason a raw status report was rejected or skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusError {
    /// Fewer than 5 payload bytes after stripping optional leading `0x00` report ID.
    TooShort(usize),
    /// First payload byte is not `0xB0` (for example an asynchronous report from another command).
    UnexpectedOpcode(u8),
    /// `data[3]` exceeded `100` (never silently clamped to avoid hiding corrupt packets).
    PercentOutOfRange(u8),
}

impl std::fmt::Display for StatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort(n) => write!(f, "status report too short ({n} bytes, need at least 5)"),
            Self::UnexpectedOpcode(op) => {
                write!(
                    f,
                    "unexpected status report opcode 0x{op:02X} (expected 0xB0)"
                )
            }
            Self::PercentOutOfRange(pct) => {
                write!(f, "battery percent out of range: {pct} (expected 0..=100)")
            }
        }
    }
}

/// Parses a raw HID interrupt IN report returned by `WinHidDevice::read` (or `hidapi`).
///
/// Windows `ReadFile` includes a leading `0x00` report ID byte for unnumbered reports, while
/// `hidapi` strips it. This function strips a single leading `0x00` if present so both forms
/// decode identically against `steelseries_arctis_nova_3p_wireless.hpp:174-198` and PR #556.
pub fn parse_status_report(raw: &[u8]) -> Result<StatusReading, StatusError> {
    let payload = raw.strip_prefix(&[0x00]).unwrap_or(raw);
    if payload.len() < 5 {
        return Err(StatusError::TooShort(payload.len()));
    }
    if payload[0] != STATUS_OPCODE {
        return Err(StatusError::UnexpectedOpcode(payload[0]));
    }
    if payload[1] == HEADSET_OFFLINE {
        return Ok(StatusReading::Offline);
    }
    let percent = payload[3];
    if percent > 100 {
        return Err(StatusError::PercentOutOfRange(percent));
    }
    let charging = match payload[4] {
        HEADSET_CHARGING => Some(true),
        HEADSET_DISCHARGING => Some(false),
        _ => None,
    };
    Ok(StatusReading::Online { percent, charging })
}

/// Encodes a native sidetone level (`0..=10`) -> `[0x00, 0x39, level]`.
/// Source: `steelseries_arctis_nova_3p_wireless.hpp:200-220`.
#[cfg(test)]
pub fn encode_sidetone(level: u8) -> Result<[u8; 3], String> {
    if level > SIDETONE_MAX {
        return Err(format!(
            "sidetone level {level} out of range ({SIDETONE_MIN}..={SIDETONE_MAX})"
        ));
    }
    Ok([0x00, 0x39, level])
}

/// Encodes a native microphone volume (`0..=15`) -> `[0x00, 0x37, volume]`.
/// Source: `steelseries_arctis_nova_3p_wireless.hpp:262-280` (commit `29fde414` / #589).
#[cfg(test)]
pub fn encode_mic_volume(volume: u8) -> Result<[u8; 3], String> {
    if volume > MIC_VOLUME_MAX {
        return Err(format!(
            "mic volume {volume} out of range ({MIC_VOLUME_MIN}..={MIC_VOLUME_MAX})"
        ));
    }
    Ok([0x00, 0x37, volume])
}

/// Encodes an exact supported auto-off timeout in minutes -> `[0x00, 0xA3, minutes]`.
/// Refuses unsupported values instead of silently rounding.
/// Source: `steelseries_arctis_nova_3p_wireless.hpp:222-260`.
#[cfg(test)]
pub fn encode_auto_off(choice: &str) -> Result<[u8; 3], String> {
    if !AUTO_OFF_CHOICES.contains(&choice) {
        return Err(format!(
            "unsupported auto_off choice {choice:?} (allowed: {AUTO_OFF_CHOICES:?})"
        ));
    }
    let minutes: u8 = choice
        .parse()
        .map_err(|_| format!("invalid auto_off minutes: {choice:?}"))?;
    Ok([0x00, 0xA3, minutes])
}

/// Looks up a named EQ preset (`flat`, `bass`, `focus`, `smiley`).
#[cfg(test)]
pub fn preset_gains_tenths(name: &str) -> Result<&'static [i8; EQ_BANDS], String> {
    match name {
        "flat" => Ok(&PRESET_FLAT_TENTHS),
        "bass" => Ok(&PRESET_BASS_TENTHS),
        "focus" => Ok(&PRESET_FOCUS_TENTHS),
        "smiley" => Ok(&PRESET_SMILEY_TENTHS),
        _ => Err(format!(
            "unsupported eq_preset {name:?} (allowed: {EQ_PRESET_CHOICES:?})"
        )),
    }
}

/// Encodes 10 peaking EQ bands (gains in exact tenths of a dB, `-120..=120`) into the 64-byte
/// `0x33` report (`[0x00, 0x33, (freq_le16, filter=1, gain_i8, q_le16=0x0586) * 10, 0x00, 0x00]`).
/// Source: `steelseries_arctis_nova_3p_wireless.hpp:314-350`.
#[cfg(test)]
pub fn encode_eq_bands(gains_tenths: &[i8; EQ_BANDS]) -> Result<[u8; MSG_SIZE], String> {
    let mut data = [0u8; MSG_SIZE];
    data[0] = 0x00;
    data[1] = 0x33;
    for (i, &gain) in gains_tenths.iter().enumerate() {
        if !(EQ_GAIN_MIN_TENTHS..=EQ_GAIN_MAX_TENTHS).contains(&gain) {
            return Err(format!(
                "EQ band {i} gain {gain} out of range ({EQ_GAIN_MIN_TENTHS}..={EQ_GAIN_MAX_TENTHS} tenths dB)"
            ));
        }
        let freq = EQ_BAND_FREQUENCIES[i].to_le_bytes();
        let base = 2 + 6 * i;
        data[base] = freq[0];
        data[base + 1] = freq[1];
        data[base + 2] = EQ_FILTER_PEAKING;
        // Two's complement encoding matches upstream `encodeGain()` for negative tenths.
        data[base + 3] = gain as u8;
        data[base + 4] = EQ_DEFAULT_Q_LE[0];
        data[base + 5] = EQ_DEFAULT_Q_LE[1];
    }
    Ok(data)
}

/// Encodes one of the 4 named EQ presets (`flat`, `bass`, `focus`, `smiley`).
#[cfg(test)]
pub fn encode_eq_preset(name: &str) -> Result<[u8; MSG_SIZE], String> {
    encode_eq_bands(preset_gains_tenths(name)?)
}
