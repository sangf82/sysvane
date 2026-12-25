// Based on Sapd/HeadsetControl (GPL-3.0-or-later)
// Repository: https://github.com/Sapd/HeadsetControl
// Commit: 580e62d43a1f6bb9be0c2f90a589fc68a2ae6c25
// Files:
//   - lib/devices/protocols/steelseries_protocol.hpp
//   - lib/devices/steelseries_arctis_nova_3p_wireless.hpp
// License: GNU General Public License v3.0 (see COPYING in this directory).

//! SteelSeries Arctis Nova 3P Wireless (`1038:2269`) dynamic HID driver.
//!
//! Safety in production builds:
//! - Matches ONLY `MI_03` (`usage_page = 0xFFC0`, `usage = 0x0001`), never audio (`MI_00`),
//!   consumer control (`MI_04`), or `MI_05`.
//! - Uses `READ_ONLY_ALLOWLIST` (`[0x00, 0xB0]` only). Write commands are compiled and exercised
//!   only in `#[cfg(test)]` against `FakeHid`.
//! - Settings cannot be read back from this headset model; `Device::controls` omits any setting
//!   whose current value is unknown instead of reporting a guessed default.

pub mod protocol;
pub mod specs;

use crate::modules::battery;
use crate::modules::device::{CapabilityKind, CapabilitySnapshot, ConnectionState, StableId};
use crate::modules::hid::{GuardedHid, HidDeviceInfo, HidEnumerator, HidError, HidReportKind};
use crate::modules::registry::{DeviceSpec, DriverEntry};
use crate::modules::{DeviceDriver, Host};
use protocol::{
    AUTO_OFF_CHOICES, EQ_PRESET_CHOICES, MIC_VOLUME_MAX, MIC_VOLUME_MIN, QUERY_STATUS,
    SIDETONE_MAX, SIDETONE_MIN, StatusError, StatusReading, parse_status_report,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysvane_wire::{
    BatteryDevice, BatteryKind, BatteryStatus, ConnectionKind, Control, ControlId, ControlValue,
    DeviceId, Extra, SettingKey,
};

/// Single HID transfer timeout (kept short so a stalled dongle never trips the 5s Host watchdog).
const IO_TIMEOUT: Duration = Duration::from_millis(250);
/// Total budget for draining unsolicited non-`0xB0` reports after sending `0xB0`.
const STATUS_DEADLINE: Duration = Duration::from_millis(800);
/// Max queued stale IN reports flushed (non-blocking) before sending `0xB0`.
const MAX_DRAIN_REPORTS: usize = 64;
/// Max reports read while skipping non-`0xB0` packets (`steelseries_protocol.hpp:302`).
const MAX_STATUS_REPORTS: usize = 8;

/// Allowed `MI_03` report lengths validated right after opening the handle.
/// Rejects oversized output reports (like the ~1060-byte feature report documented in PR #556)
/// and input reports too short to carry the 5-byte `0xB0` status fields.
const MIN_OUTPUT_REPORT_LEN: u16 = 64;
const MAX_OUTPUT_REPORT_LEN: u16 = 65;
const MIN_INPUT_REPORT_LEN: u16 = 5;

/// Battery polling cadence.
/// Headset battery moves slowly over dozens of hours; polling every 60s online keeps the UI fresh
/// without excessive radio traffic or frequent contention with SteelSeries GG.
/// Source documents no sleep-safe passive battery read, so offline/error polls back off to stay quiet.
pub const BATTERY_POLL_ONLINE: Duration = Duration::from_secs(60);
pub const BATTERY_POLL_OFFLINE: Duration = Duration::from_secs(120);
pub const BATTERY_POLL_ERROR: Duration = Duration::from_secs(60);

const KEY_SIDETONE: &str = "sidetone";
const KEY_MIC_VOLUME: &str = "mic_volume";
const KEY_AUTO_OFF: &str = "auto_off";
const KEY_EQ_PRESET: &str = "eq_preset";

#[derive(Default)]
struct KnownSettings {
    sidetone: Option<u8>,
    mic_volume: Option<u8>,
    auto_off: Option<String>,
    eq_preset: Option<String>,
}

/// Dynamic HID driver for SteelSeries Arctis Nova 3P Wireless (`1038:2269`).
pub struct SteelSeriesDriver<B: HidEnumerator + 'static> {
    stable_id: StableId,
    is_stable: bool,
    capabilities: &'static [CapabilityKind],
    model: String,
    bus: B,
    info: HidDeviceInfo,
    spec: DeviceSpec,
    hid: Option<GuardedHid>,
    connection: ConnectionState,
    battery_status: BatteryStatus,
    battery_pct: Option<u8>,
    charging: Option<bool>,
    read_at_s: Option<u64>,
    last_settings: KnownSettings,
    next_poll: Option<Instant>,
    writes_enabled: bool,
    clock: fn() -> u64,
    healthy_after_tick: bool,
}

fn unix_now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn validate_report_lengths(info: &HidDeviceInfo) -> Result<(), String> {
    if !(MIN_OUTPUT_REPORT_LEN..=MAX_OUTPUT_REPORT_LEN).contains(&info.output_report_len) {
        return Err(format!(
            "unsupported output_report_len {} (expected {MIN_OUTPUT_REPORT_LEN}..={MAX_OUTPUT_REPORT_LEN})",
            info.output_report_len
        ));
    }
    if info.input_report_len < MIN_INPUT_REPORT_LEN {
        return Err(format!(
            "unsupported input_report_len {} (need at least {MIN_INPUT_REPORT_LEN})",
            info.input_report_len
        ));
    }
    Ok(())
}

/// Flushes stale interrupt IN packets sitting in the Windows `hidclass.sys` FIFO before sending
/// a fresh `0xB0` query. Stops on `Timeout`; propagates every other error so disconnects or I/O
/// failures are never swallowed.
fn drain_stale_reports(hid: &mut GuardedHid, buf: &mut [u8]) -> Result<(), HidError> {
    for _ in 0..MAX_DRAIN_REPORTS {
        match hid.read(buf, Duration::ZERO) {
            Ok(_) => continue,
            Err(HidError::Timeout) => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    Err(HidError::InvalidReport(format!(
        "stale IN queue did not drain within {MAX_DRAIN_REPORTS} reports"
    )))
}

/// Registers the SteelSeries dynamic HID driver in `Registry`.
/// Production builds use `READ_ONLY_ALLOWLIST` and `writes_enabled = false`.
/// The HID handle is opened inside `start()` on the driver's own thread (under the Host watchdog),
/// so transient open failures are logged and surfaced as `DeviceStatus::Failed` instead of
/// silently dropping the device.
pub fn driver_entry(bus: impl HidEnumerator + Clone + 'static) -> DriverEntry {
    DriverEntry::new("steelseries", specs::SPECS, move |collections, spec| {
        let Some(ctrl) = collections.iter().find(|c| spec.match_rule.matches_hid(c)) else {
            return Vec::new();
        };
        vec![Host::spawn(SteelSeriesDriver::new(
            bus.clone(),
            ctrl.clone(),
            *spec,
            false,
            unix_now_s,
        ))]
    })
}

impl<B: HidEnumerator + 'static> SteelSeriesDriver<B> {
    fn new(
        bus: B,
        info: HidDeviceInfo,
        spec: DeviceSpec,
        writes_enabled: bool,
        clock: fn() -> u64,
    ) -> Self {
        Self {
            stable_id: info.stable_id(),
            is_stable: info.has_stable_serial(),
            capabilities: spec.capabilities,
            model: spec.model.to_owned(),
            bus,
            info,
            spec,
            hid: None,
            connection: ConnectionState::Online,
            battery_status: BatteryStatus::Unreadable,
            battery_pct: None,
            charging: None,
            read_at_s: None,
            last_settings: KnownSettings::default(),
            next_poll: None,
            writes_enabled,
            clock,
            healthy_after_tick: false,
        }
    }

    fn declared_extras(&self) -> Vec<Extra> {
        let ro = !self.writes_enabled;
        vec![
            Extra::range(
                SettingKey::new(KEY_SIDETONE),
                KEY_SIDETONE,
                i64::from(SIDETONE_MIN),
                i64::from(SIDETONE_MAX),
                1,
                None,
                ro,
            ),
            Extra::range(
                SettingKey::new(KEY_MIC_VOLUME),
                KEY_MIC_VOLUME,
                i64::from(MIC_VOLUME_MIN),
                i64::from(MIC_VOLUME_MAX),
                1,
                None,
                ro,
            ),
            Extra::list(
                SettingKey::new(KEY_AUTO_OFF),
                KEY_AUTO_OFF,
                AUTO_OFF_CHOICES.iter().map(|&s| s.to_owned()).collect(),
                Some("min"),
                ro,
            ),
            Extra::list(
                SettingKey::new(KEY_EQ_PRESET),
                KEY_EQ_PRESET,
                EQ_PRESET_CHOICES.iter().map(|&s| s.to_owned()).collect(),
                None,
                ro,
            ),
        ]
    }

    fn mark_unreadable(&mut self, next_delay: Duration) {
        self.battery_status = BatteryStatus::Unreadable;
        self.battery_pct = None;
        self.charging = None;
        self.read_at_s = None;
        self.next_poll = Some(Instant::now() + next_delay);
        self.healthy_after_tick = false;
    }

    fn mark_disconnected(&mut self, next_delay: Duration) {
        self.connection = ConnectionState::Disconnected;
        self.battery_status = BatteryStatus::Disconnected;
        self.battery_pct = None;
        self.charging = None;
        self.read_at_s = None;
        self.next_poll = Some(Instant::now() + next_delay);
        self.healthy_after_tick = false;
    }

    fn ensure_open(&mut self) -> Result<&mut GuardedHid, HidError> {
        if self.hid.is_none() {
            let hid = self.bus.open(&self.info, &self.spec).map_err(|e| {
                crate::system::log::error(&format!(
                    "steelseries {}: open failed: {e}",
                    self.stable_id
                ));
                e
            })?;
            if let Err(msg) = validate_report_lengths(hid.info()) {
                crate::system::log::error(&format!("steelseries {}: {msg}", self.stable_id));
                return Err(HidError::InvalidReport(msg));
            }
            self.hid = Some(hid);
        }
        Ok(self.hid.as_mut().expect("handle opened above"))
    }

    fn read_status_raw(&mut self) -> Result<(Vec<u8>, StatusReading), HidError> {
        let hid = self.ensure_open()?;
        let min_buf = usize::from(hid.info().input_report_len).max(protocol::MSG_SIZE + 1);
        let mut buf = vec![0u8; min_buf];
        drain_stale_reports(hid, &mut buf)?;
        hid.query(HidReportKind::Output, &QUERY_STATUS, IO_TIMEOUT)?;
        let deadline = Instant::now() + STATUS_DEADLINE;
        for _ in 0..MAX_STATUS_REPORTS {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(HidError::Timeout);
            }
            let wait = remaining.min(IO_TIMEOUT);
            let n = hid.read(&mut buf, wait)?;
            match parse_status_report(&buf[..n]) {
                Ok(reading) => return Ok((buf[..n].to_vec(), reading)),
                // Skip unsolicited async reports arriving after we sent 0xB0.
                Err(StatusError::UnexpectedOpcode(_)) => continue,
                Err(e) => return Err(HidError::InvalidReport(e.to_string())),
            }
        }
        Err(HidError::InvalidReport(
            "no 0xB0 status response after draining reports".into(),
        ))
    }

    fn refresh_battery(&mut self) -> Result<(), String> {
        match self.read_status_raw() {
            Ok((_, StatusReading::Online { percent, charging })) => {
                self.connection = ConnectionState::Online;
                self.battery_status = BatteryStatus::Ok;
                self.battery_pct = Some(percent);
                self.charging = charging;
                self.read_at_s = Some((self.clock)());
                self.next_poll = Some(Instant::now() + BATTERY_POLL_ONLINE);
                self.healthy_after_tick = true;
                Ok(())
            }
            Ok((_, StatusReading::Offline)) => {
                self.mark_disconnected(BATTERY_POLL_OFFLINE);
                self.healthy_after_tick = true;
                Ok(())
            }
            Err(HidError::Disconnected) => {
                // Drop stale handle so the next reapply() or tick() (after backoff) reopens cleanly.
                self.hid = None;
                self.mark_disconnected(BATTERY_POLL_ERROR);
                Err("headset dongle disconnected".into())
            }
            Err(HidError::NotFound) => {
                self.hid = None;
                self.mark_disconnected(BATTERY_POLL_ERROR);
                Err("headset control interface not found".into())
            }
            Err(e) => {
                self.mark_unreadable(BATTERY_POLL_ERROR);
                Err(e.to_string())
            }
        }
    }

    #[cfg(test)]
    fn write_with_save(&mut self, payload: &[u8]) -> Result<(), String> {
        let res = (|| {
            let hid = self.ensure_open()?;
            hid.send(HidReportKind::Output, payload, IO_TIMEOUT)?;
            hid.send(HidReportKind::Output, &protocol::CMD_SAVE_STATE, IO_TIMEOUT)?;
            Ok::<(), HidError>(())
        })();
        if matches!(res, Err(HidError::Disconnected | HidError::NotFound)) {
            self.hid = None;
        }
        res.map_err(String::from)
    }

    #[cfg(test)]
    fn set_setting_test(&mut self, key: &str, value: ControlValue) -> Result<(), String> {
        match (key, value) {
            (KEY_SIDETONE, ControlValue::Int(v)) => {
                let level = u8::try_from(v).map_err(|_| format!("invalid sidetone {v}"))?;
                let pkt = protocol::encode_sidetone(level)?;
                if self.last_settings.sidetone == Some(level) {
                    return Ok(());
                }
                self.write_with_save(&pkt)?;
                self.last_settings.sidetone = Some(level);
                Ok(())
            }
            (KEY_MIC_VOLUME, ControlValue::Int(v)) => {
                let vol = u8::try_from(v).map_err(|_| format!("invalid mic_volume {v}"))?;
                let pkt = protocol::encode_mic_volume(vol)?;
                if self.last_settings.mic_volume == Some(vol) {
                    return Ok(());
                }
                self.write_with_save(&pkt)?;
                self.last_settings.mic_volume = Some(vol);
                Ok(())
            }
            (KEY_AUTO_OFF, ControlValue::Text(choice)) => {
                let pkt = protocol::encode_auto_off(&choice)?;
                if self.last_settings.auto_off.as_deref() == Some(choice.as_str()) {
                    return Ok(());
                }
                self.write_with_save(&pkt)?;
                self.last_settings.auto_off = Some(choice);
                Ok(())
            }
            (KEY_EQ_PRESET, ControlValue::Text(preset)) => {
                let pkt = protocol::encode_eq_preset(&preset)?;
                if self.last_settings.eq_preset.as_deref() == Some(preset.as_str()) {
                    return Ok(());
                }
                self.write_with_save(&pkt)?;
                self.last_settings.eq_preset = Some(preset);
                Ok(())
            }
            _ => Err(format!("unsupported setting {key:?}")),
        }
    }
}

impl<B: HidEnumerator + 'static> DeviceDriver for SteelSeriesDriver<B> {
    fn id(&self) -> DeviceId {
        DeviceId::Id(self.stable_id.clone())
    }

    fn stable_id(&self) -> StableId {
        self.stable_id.clone()
    }

    fn is_stable(&self) -> bool {
        self.is_stable
    }

    fn declared_capabilities(&self) -> &'static [CapabilityKind] {
        self.capabilities
    }

    fn name(&self) -> String {
        self.model.clone()
    }

    fn model(&self) -> Option<String> {
        Some(self.model.clone())
    }

    fn connection_state(&self) -> ConnectionState {
        self.connection
    }

    fn start(&mut self) -> Result<(), String> {
        self.refresh_battery()
    }

    fn controls(&self) -> Vec<Control> {
        // Omit unknown values: Nova 3P does not support reading back sidetone, mic volume,
        // auto-off, or EQ preset, so we never emit guessed defaults.
        let mut out = Vec::new();
        if let Some(level) = self.last_settings.sidetone {
            out.push(Control {
                id: ControlId::Setting(SettingKey::new(KEY_SIDETONE)),
                value: ControlValue::Int(i64::from(level)),
            });
        }
        if let Some(vol) = self.last_settings.mic_volume {
            out.push(Control {
                id: ControlId::Setting(SettingKey::new(KEY_MIC_VOLUME)),
                value: ControlValue::Int(i64::from(vol)),
            });
        }
        if let Some(auto_off) = &self.last_settings.auto_off {
            out.push(Control {
                id: ControlId::Setting(SettingKey::new(KEY_AUTO_OFF)),
                value: ControlValue::Text(auto_off.clone()),
            });
        }
        if let Some(eq) = &self.last_settings.eq_preset {
            out.push(Control {
                id: ControlId::Setting(SettingKey::new(KEY_EQ_PRESET)),
                value: ControlValue::Text(eq.clone()),
            });
        }
        out
    }

    fn snapshot_caps(&self) -> CapabilitySnapshot {
        CapabilitySnapshot {
            extras: self.declared_extras(),
            batteries: vec![BatteryDevice {
                id: self.stable_id.as_str().to_owned(),
                name: self.model.clone(),
                kind: BatteryKind::Headset,
                connection: ConnectionKind::Wireless24,
                status: self.battery_status,
                percent: self.battery_pct,
                charging: self.charging,
                read_at_s: self.read_at_s,
                low_threshold_pct: battery::DEFAULT_LOW_THRESHOLD_PCT,
            }],
            ..Default::default()
        }
    }

    fn clear_error(&self) -> bool {
        self.healthy_after_tick
    }

    fn wake(&self) -> Option<Duration> {
        self.next_poll
            .map(|t| t.saturating_duration_since(Instant::now()))
    }

    fn tick(&mut self) -> Result<(), String> {
        self.refresh_battery()
    }

    fn set(&mut self, control: ControlId, value: ControlValue) -> Result<(), String> {
        if !self.writes_enabled {
            return Err("SteelSeries writes are disabled until approved".into());
        }
        #[cfg(test)]
        {
            let ControlId::Setting(key) = control else {
                return Err("unsupported SteelSeries control".into());
            };
            self.set_setting_test(key.as_str(), value)
        }
        #[cfg(not(test))]
        {
            let _ = (control, value);
            Err("SteelSeries writes are disabled in production builds".into())
        }
    }

    fn reapply(&mut self) -> Result<(), String> {
        // Never resend write commands or flash-save (0x09) on resume: settings cannot be read back
        // to verify whether a write is needed, and writes are disabled in production.
        // Drop any handle kept across sleep so the first read opens a fresh handle instead of
        // failing once and waiting 60s for the next tick.
        self.hid = None;
        self.refresh_battery()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::devices::Devices;
    use crate::modules::hid::fake::FakeHid;
    use crate::modules::registry::Registry;
    use crate::modules::tests::wait;
    use std::sync::Arc;
    use sysvane_wire::{Command, DeviceStatus, PROTOCOL};

    const FAKE_TS: u64 = 1_766_660_000;
    const PATH_AUDIO: &str = r"\\?\hid#vid_1038&pid_2269&mi_00#a&00000001&0&0000#{g}";
    const PATH_MI03: &str = r"\\?\hid#vid_1038&pid_2269&mi_03#a&00000003&0&0000#{g}";
    const PATH_MI04: &str = r"\\?\hid#vid_1038&pid_2269&mi_04#a&00000004&0&0000#{g}";
    const PATH_MI05: &str = r"\\?\hid#vid_1038&pid_2269&mi_05#a&00000005&0&0000#{g}";
    // Synthetic test ContainerId GUID (not from any real machine).
    const FAKE_CID: &str = "00000000-0000-4000-8000-000000002269";

    fn fake_clock() -> u64 {
        FAKE_TS
    }

    fn sample_collections() -> Vec<HidDeviceInfo> {
        let base = |path: &str, iface: i32, usage_page: u16, usage: u16| HidDeviceInfo {
            path: path.into(),
            vid: protocol::VENDOR_ID,
            pid: protocol::PRODUCT_ID_NOVA_3P,
            version: 0x0100,
            usage_page,
            usage,
            interface: Some(iface),
            input_report_len: 65,
            output_report_len: 65,
            feature_report_len: 1060, // Matches upstream #556 note (~1060 bytes on Windows)
            manufacturer: Some("SteelSeries".into()),
            product: Some("Arctis Nova 3P Wireless".into()),
            serial: None,
            container_id: Some(FAKE_CID.into()),
        };
        vec![
            base(PATH_AUDIO, 0, 0x0001, 0x0000),
            base(PATH_MI03, 3, 0xFFC0, 0x0001),
            base(PATH_MI04, 4, 0x000C, 0x0001),
            base(PATH_MI05, 5, 0xFFC1, 0x0001),
        ]
    }

    fn status_report_win(conn: u8, b2: u8, pct: u8, charging: u8) -> Vec<u8> {
        let mut r = vec![0u8; 65];
        r[0] = 0x00; // Windows ReadFile leading report ID for unnumbered report
        r[1] = 0xB0;
        r[2] = conn;
        r[3] = b2;
        r[4] = pct;
        r[5] = charging;
        r
    }

    fn test_write_entry(bus: FakeHid) -> DriverEntry {
        DriverEntry::new(
            "steelseries-test",
            specs::TEST_WRITE_SPECS,
            move |cols, spec| {
                let Some(ctrl) = cols.iter().find(|c| spec.match_rule.matches_hid(c)) else {
                    return Vec::new();
                };
                vec![Host::spawn(SteelSeriesDriver::new(
                    bus.clone(),
                    ctrl.clone(),
                    *spec,
                    true,
                    fake_clock,
                ))]
            },
        )
    }

    /// Regression for review finding #2: PR #556 documents `0x01` = charging, `0x03` = discharging;
    /// `0x00` is undocumented and must decode as `None` (never guessed as `Some(false)`).
    #[test]
    fn parse_status_report_matches_pr556_charging_bytes_and_rejects_bad_packets() {
        // Windows ReadFile frame (leading 0x00): online (0x03), 78%, discharging (0x03).
        let win_discharging = status_report_win(0x03, 0x00, 78, 0x03);
        assert_eq!(
            parse_status_report(&win_discharging),
            Ok(StatusReading::Online {
                percent: 78,
                charging: Some(false),
            })
        );
        // hidapi frame (no leading 0x00): online (0x03), 100%, charging (0x01).
        assert_eq!(
            parse_status_report(&[0xB0, 0x03, 0x00, 100, 0x01]),
            Ok(StatusReading::Online {
                percent: 100,
                charging: Some(true),
            })
        );
        // Genuine 0% battery discharging must parse as Ok(0, Some(false)).
        assert_eq!(
            parse_status_report(&[0xB0, 0x03, 0x00, 0, 0x03]),
            Ok(StatusReading::Online {
                percent: 0,
                charging: Some(false),
            })
        );
        // Undocumented charging bytes (including 0x00 and 0xFF) -> charging is None.
        assert_eq!(
            parse_status_report(&[0xB0, 0x03, 0x00, 50, 0x00]),
            Ok(StatusReading::Online {
                percent: 50,
                charging: None,
            })
        );
        assert_eq!(
            parse_status_report(&[0xB0, 0x03, 0x00, 50, 0xFF]),
            Ok(StatusReading::Online {
                percent: 50,
                charging: None,
            })
        );
        // Headset powered off while dongle stays plugged in (data[1] == 0x02).
        assert_eq!(
            parse_status_report(&[0x00, 0xB0, 0x02, 0x00, 0x00, 0x00]),
            Ok(StatusReading::Offline)
        );
        // Short / empty / wrong opcode / out-of-range percentage must fail.
        assert_eq!(parse_status_report(&[]), Err(StatusError::TooShort(0)));
        assert_eq!(
            parse_status_report(&[0x00, 0xB0, 0x03, 0x00]),
            Err(StatusError::TooShort(3))
        );
        assert_eq!(
            parse_status_report(&[0xB0, 0x03, 0x00, 50]),
            Err(StatusError::TooShort(4))
        );
        assert_eq!(
            parse_status_report(&[0x20, 0x07, 0x01, 0x01, 0x00]),
            Err(StatusError::UnexpectedOpcode(0x20))
        );
        assert_eq!(
            parse_status_report(&[0xB0, 0x03, 0x00, 101, 0x03]),
            Err(StatusError::PercentOutOfRange(101))
        );
        assert_eq!(
            parse_status_report(&[0xB0, 0x03, 0x00, 255, 0x03]),
            Err(StatusError::PercentOutOfRange(255))
        );
    }

    #[test]
    fn encoders_match_headsetcontrol_byte_layouts_and_reject_out_of_range() {
        assert_eq!(protocol::encode_sidetone(0), Ok([0x00, 0x39, 0]));
        assert_eq!(protocol::encode_sidetone(10), Ok([0x00, 0x39, 10]));
        assert!(protocol::encode_sidetone(11).is_err());

        // Commit 29fde414 (#589): mic volume hardware levels 0..=15.
        assert_eq!(protocol::encode_mic_volume(0), Ok([0x00, 0x37, 0]));
        assert_eq!(protocol::encode_mic_volume(7), Ok([0x00, 0x37, 7]));
        assert_eq!(protocol::encode_mic_volume(14), Ok([0x00, 0x37, 14]));
        assert_eq!(protocol::encode_mic_volume(15), Ok([0x00, 0x37, 15]));
        assert!(protocol::encode_mic_volume(16).is_err());

        assert_eq!(protocol::encode_auto_off("0"), Ok([0x00, 0xA3, 0]));
        assert_eq!(protocol::encode_auto_off("30"), Ok([0x00, 0xA3, 30]));
        assert_eq!(protocol::encode_auto_off("90"), Ok([0x00, 0xA3, 90]));
        assert!(protocol::encode_auto_off("12").is_err());
        assert!(protocol::encode_auto_off("120").is_err());

        let bass = protocol::encode_eq_preset("bass").unwrap();
        assert_eq!(bass.len(), 64);
        assert_eq!(&bass[..2], &[0x00, 0x33]);
        // Band 0: 32 Hz (0x0020 LE), peaking (0x01), +3.5 dB (+35 tenths = 0x23), Q=1414 (0x0586 LE).
        assert_eq!(&bass[2..8], &[0x20, 0x00, 0x01, 0x23, 0x86, 0x05]);
        // Band 4: 500 Hz (0x01F4 LE), peaking (0x01), -1.5 dB (-15 tenths = 0xF1), Q=1414.
        assert_eq!(&bass[26..32], &[0xF4, 0x01, 0x01, 0xF1, 0x86, 0x05]);
        // Band 9: 16000 Hz (0x3E80 LE), peaking (0x01), -1.0 dB (-10 tenths = 0xF6), Q=1414.
        assert_eq!(&bass[56..62], &[0x80, 0x3E, 0x01, 0xF6, 0x86, 0x05]);
        assert_eq!(&bass[62..64], &[0x00, 0x00]);
        assert!(protocol::encode_eq_preset("custom").is_err());

        // Bounds check on raw band encoder.
        let mut bad = [0i8; protocol::EQ_BANDS];
        bad[0] = 121;
        assert!(protocol::encode_eq_bands(&bad).is_err());
        bad[0] = -121;
        assert!(protocol::encode_eq_bands(&bad).is_err());

        // Test rule for 0x33 strictly requires 64 bytes.
        assert!(
            specs::FULL_TEST_ALLOWLIST
                .check(HidReportKind::Output, &bass[..63], false)
                .is_err()
        );
        assert!(
            specs::FULL_TEST_ALLOWLIST
                .check(HidReportKind::Output, &bass, false)
                .is_ok()
        );
    }

    #[test]
    fn production_spec_matches_only_mi03_and_blocks_all_writes() {
        let cols = sample_collections();
        let spec = &specs::SPECS[0];
        assert!(!spec.match_rule.matches_hid(&cols[0])); // MI_00 audio
        assert!(spec.match_rule.matches_hid(&cols[1])); // MI_03 control
        assert!(!spec.match_rule.matches_hid(&cols[2])); // MI_04 consumer
        assert!(!spec.match_rule.matches_hid(&cols[3])); // MI_05 vendor

        // Allowlist contains strictly [0x00, 0xB0] as read_query.
        assert_eq!(specs::READ_ONLY_RULES.len(), 1);
        assert!(
            specs::READ_ONLY_ALLOWLIST
                .check(HidReportKind::Output, &[0x00, 0xB0], true)
                .is_ok()
        );
        assert!(
            specs::READ_ONLY_ALLOWLIST
                .check(HidReportKind::Output, &[0x00, 0xB0], false)
                .is_err()
        );
        for blocked in [
            &[0x00, 0x09][..],
            &[0x00, 0x39, 5],
            &[0x00, 0x37, 5],
            &[0x00, 0xA3, 15],
            &[0x00, 0x33],
        ] {
            assert!(
                specs::READ_ONLY_ALLOWLIST
                    .check(HidReportKind::Output, blocked, false)
                    .is_err()
            );
        }

        // End-to-end with production `driver_entry`: reads battery, marks all 4 settings read-only
        // with unknown (omitted) values, and refuses any write command.
        let bus = FakeHid::default();
        bus.add(cols[0].clone());
        let mi03_state = bus.add(cols[1].clone());
        bus.add(cols[2].clone());
        bus.add(cols[3].clone());
        {
            let mut s = mi03_state.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 64, 0x01)));
        }

        let mut reg = Registry::new();
        reg.register(driver_entry(bus));
        let devices = Devices::with_registry(false, |_| Ok(()), vec![], Vec::new, Arc::new(reg));
        assert!(devices.submit_hid_snapshot(cols.clone()));
        wait("headset battery online", || {
            devices
                .batteries()
                .iter()
                .any(|b| b.status == BatteryStatus::Ok && b.percent == Some(64))
        });

        let bat = devices.batteries().into_iter().next().unwrap();
        assert_eq!(bat.charging, Some(true));
        assert_eq!(bat.kind, BatteryKind::Headset);
        assert_eq!(bat.connection, ConnectionKind::Wireless24);

        let dev_id = DeviceId::Id(cols[1].stable_id());
        let dev = devices
            .snapshot()
            .into_iter()
            .find(|d| d.id == dev_id)
            .unwrap();
        assert_eq!(dev.extras.len(), 4);
        assert!(dev.extras.iter().all(|e| e.read_only));
        assert!(dev.controls.is_empty(), "unknown values must be omitted");
        assert!(
            !dev.stable,
            "serial-less ContainerId device is not hardware-stable"
        );

        // Write command refused by safety layer and never reaches HID writes.
        assert!(devices.submit(Command {
            protocol: PROTOCOL,
            device: dev_id.clone(),
            control: ControlId::Setting(SettingKey::new(KEY_SIDETONE)),
            value: ControlValue::Int(5),
        }));
        wait("write refused on read-only setting", || {
            devices
                .snapshot()
                .into_iter()
                .find(|d| d.id == dev_id)
                .is_some_and(|d| d.status == DeviceStatus::Failed)
        });
        assert_eq!(mi03_state.lock().unwrap().writes.len(), 1);
        assert_eq!(&mi03_state.lock().unwrap().writes[0][..2], &[0x00, 0xB0]);
        devices.shutdown();
    }

    /// Regression for review finding #3: stale `0xB0` and >=8 async reports queued before a poll
    /// must be drained non-blocking before sending `[0x00, 0xB0]`, and non-`Timeout` drain errors
    /// must propagate rather than being swallowed.
    #[test]
    fn drains_stale_in_queue_before_query_and_propagates_drain_errors() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let state = bus.add(cols[1].clone());
        let mut drv = SteelSeriesDriver::new(
            bus.clone(),
            cols[1].clone(),
            specs::SPECS[0],
            false,
            fake_clock,
        );

        // Queue 1 stale 0xB0 (80%, charging) + 8 stale async packets, then EOF (Timeout) for drain,
        // and simulate a fresh 0xB0 reply (65%, discharging) arriving right after the query write.
        let mut fresh_reply = Some(status_report_win(0x03, 0x00, 65, 0x03));
        // Without a write hook in FakeHid, test stale drain + non-0xB0 queue directly:
        {
            let mut s = state.lock().unwrap();
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 80, 0x01)));
            for _ in 0..8 {
                s.reads.push_back(Ok(vec![0x20, 0x07, 0x01, 0x01, 0x00]));
            }
            s.reads.push_back(Err(HidError::Timeout));
            s.reads.push_back(Ok(fresh_reply.take().unwrap()));
        }
        assert!(drv.start().is_ok());
        assert_eq!(drv.battery_status, BatteryStatus::Ok);
        assert_eq!(
            drv.battery_pct,
            Some(65),
            "must read fresh reply after drain"
        );
        assert_eq!(drv.charging, Some(false), "PR #556 0x03 = discharging");
        assert_eq!(state.lock().unwrap().writes.len(), 1);

        // Non-Timeout error during drain MUST propagate and drop handle on Disconnected.
        state
            .lock()
            .unwrap()
            .reads
            .push_back(Err(HidError::Io("bus error".into())));
        assert!(drv.tick().is_err());
        assert_eq!(drv.battery_status, BatteryStatus::Unreadable);
        assert!(drv.hid.is_some());

        state
            .lock()
            .unwrap()
            .reads
            .push_back(Err(HidError::Disconnected));
        assert!(drv.tick().is_err());
        assert_eq!(drv.battery_status, BatteryStatus::Disconnected);
        assert!(drv.hid.is_none(), "handle must be dropped on Disconnected");

        // Overflowing queue (>64 packets without Timeout) must fail instead of reading stale data.
        let state2 = bus.add(HidDeviceInfo {
            path: r"\\?\hid#vid_1038&pid_2269&mi_03#a&00000009&0&0000#{g}".into(),
            ..cols[1].clone()
        });
        let mut drv2 = SteelSeriesDriver::new(
            bus,
            state2.lock().unwrap().info.clone(),
            specs::SPECS[0],
            false,
            fake_clock,
        );
        {
            let mut s = state2.lock().unwrap();
            for _ in 0..=MAX_DRAIN_REPORTS {
                s.reads.push_back(Ok(vec![0x20, 0x07, 0x01, 0x01, 0x00]));
            }
        }
        assert!(drv2.start().is_err());
        assert_eq!(drv2.battery_status, BatteryStatus::Unreadable);
        assert_eq!(
            state2.lock().unwrap().writes.len(),
            0,
            "query must not be sent when stale queue cannot be drained"
        );
    }

    /// Regression for review finding #4: open errors surface as visible failed devices (never
    /// silently dropped), and dropping a dead handle on `Disconnected` allows `reapply()` or a
    /// later `tick()` to reopen cleanly without tight retry loops.
    #[test]
    fn surfaces_open_failure_and_reopens_handle_after_disconnect_or_sleep() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        // Do NOT add MI_03 yet -> open() returns NotFound, device must still be visible & Failed.
        let mut reg = Registry::new();
        reg.register(driver_entry(bus.clone()));
        let devices = Devices::with_registry(false, |_| Ok(()), vec![], Vec::new, Arc::new(reg));
        assert!(devices.submit_hid_snapshot(cols.clone()));
        let dev_id = DeviceId::Id(cols[1].stable_id());
        wait("failed device surfaced when initial open fails", || {
            devices
                .snapshot()
                .into_iter()
                .find(|d| d.id == dev_id)
                .is_some_and(|d| d.status == DeviceStatus::Failed && d.error.is_some())
        });
        assert_eq!(devices.batteries()[0].status, BatteryStatus::Disconnected);

        // Now MI_03 appears -> reapply() opens handle and reads battery cleanly.
        let state = bus.add(cols[1].clone());
        {
            let mut s = state.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 72, 0x03)));
        }
        devices.resume();
        wait("recovered after open succeeds on reapply", || {
            devices
                .batteries()
                .iter()
                .any(|b| b.status == BatteryStatus::Ok && b.percent == Some(72))
        });

        // Simulate sleep/USB reset (<250ms bounce) invalidating the old handle while same key remains.
        state
            .lock()
            .unwrap()
            .reads
            .push_back(Err(HidError::Disconnected));
        devices.resume();
        wait("marked disconnected after stale handle error", || {
            devices
                .snapshot()
                .into_iter()
                .find(|d| d.id == dev_id)
                .is_some_and(|d| {
                    d.status == DeviceStatus::Failed
                        && d.connection == ConnectionState::Disconnected
                })
        });

        // Next reapply reopens a fresh handle and recovers.
        {
            let mut s = state.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 71, 0x01)));
        }
        devices.resume();
        wait("reopened fresh handle on reapply", || {
            devices.batteries().iter().any(|b| {
                b.status == BatteryStatus::Ok && b.percent == Some(71) && b.charging == Some(true)
            })
        });
        devices.shutdown();

        // Also verify tick() respects backoff and reopens after Disconnected directly.
        let bus2 = FakeHid::default();
        let st2 = bus2.add(cols[1].clone());
        let mut drv =
            SteelSeriesDriver::new(bus2, cols[1].clone(), specs::SPECS[0], false, fake_clock);
        st2.lock()
            .unwrap()
            .reads
            .push_back(Err(HidError::Disconnected));
        assert!(drv.start().is_err());
        assert!(drv.hid.is_none());
        assert!(
            drv.wake().unwrap() > Duration::from_secs(30),
            "must back off instead of retrying rapidly"
        );
        {
            let mut s = st2.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 55, 0x03)));
        }
        assert!(drv.tick().is_ok());
        assert!(drv.hid.is_some());
        assert_eq!(drv.battery_pct, Some(55));
    }

    #[test]
    fn rejects_invalid_report_lengths_on_open() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        for (out_len, in_len) in [(63, 65), (66, 65), (1060, 65), (65, 4)] {
            let bad_info = HidDeviceInfo {
                output_report_len: out_len,
                input_report_len: in_len,
                ..cols[1].clone()
            };
            bus.add(bad_info.clone());
            let mut drv =
                SteelSeriesDriver::new(bus.clone(), bad_info, specs::SPECS[0], false, fake_clock);
            let err = drv.start().unwrap_err();
            assert!(
                err.contains("report_len"),
                "expected report_len error, got {err}"
            );
            assert!(drv.hid.is_none());
            bus.remove(PATH_MI03);
        }
    }

    #[test]
    fn skips_async_reports_handles_offline_corrupt_timeout_and_unplug() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let state = bus.add(cols[1].clone());
        let mut drv = SteelSeriesDriver::new(
            bus.clone(),
            cols[1].clone(),
            specs::SPECS[0],
            false,
            fake_clock,
        );

        // Drain returns Timeout (empty queue), then after 0xB0 query an async 0x20 report arrives
        // followed by a valid 0xB0 online discharging report (0x03).
        {
            let mut s = state.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads.push_back(Ok(vec![0x20, 0x07, 0x01, 0x01, 0x00]));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 42, 0x03)));
        }
        assert!(drv.start().is_ok());
        assert_eq!(drv.battery_status, BatteryStatus::Ok);
        assert_eq!(drv.battery_pct, Some(42));
        assert_eq!(drv.charging, Some(false));
        assert!(drv.wake().unwrap() <= BATTERY_POLL_ONLINE);

        // Headset turned off while dongle stays plugged in (0x02).
        {
            let mut s = state.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x02, 0x00, 0, 0x00)));
        }
        assert!(drv.tick().is_ok());
        assert_eq!(drv.connection_state(), ConnectionState::Disconnected);
        assert_eq!(drv.battery_status, BatteryStatus::Disconnected);
        assert_eq!(drv.battery_pct, None);
        assert!(drv.wake().unwrap() > BATTERY_POLL_ONLINE);

        // Short packet -> Unreadable (never 0%).
        {
            let mut s = state.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads.push_back(Ok(vec![0x00, 0xB0, 0x03]));
        }
        assert!(drv.tick().is_err());
        assert_eq!(drv.battery_status, BatteryStatus::Unreadable);
        assert_eq!(drv.battery_pct, None);

        // Timeout (no queued read) -> Unreadable.
        assert!(drv.tick().is_err());
        assert_eq!(drv.battery_status, BatteryStatus::Unreadable);

        // Dongle unplugged mid-read -> Disconnected error and handle dropped.
        bus.remove(PATH_MI03);
        assert!(drv.tick().is_err());
        assert_eq!(drv.battery_status, BatteryStatus::Disconnected);
        assert!(drv.hid.is_none());
    }

    #[test]
    fn write_commands_save_to_flash_dedup_repeats_and_skip_resave_on_resume() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let state = bus.add(cols[1].clone());
        {
            let mut s = state.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 80, 0x03)));
        }

        let mut reg = Registry::new();
        reg.register(test_write_entry(bus));
        let devices = Devices::with_registry(false, |_| Ok(()), vec![], Vec::new, Arc::new(reg));
        assert!(devices.submit_hid_snapshot(cols.clone()));
        let dev_id = DeviceId::Id(cols[1].stable_id());
        wait("initial battery read", || {
            devices.batteries().iter().any(|b| b.percent == Some(80))
        });

        let send = |key: &str, val: ControlValue| {
            devices.submit(Command {
                protocol: PROTOCOL,
                device: dev_id.clone(),
                control: ControlId::Setting(SettingKey::new(key)),
                value: val,
            })
        };

        assert!(send(KEY_SIDETONE, ControlValue::Int(6)));
        wait("sidetone recorded", || {
            devices.snapshot().into_iter().any(|d| {
                d.id == dev_id
                    && d.controls.iter().any(|c| {
                        c.id == ControlId::Setting(SettingKey::new(KEY_SIDETONE))
                            && c.value == ControlValue::Int(6)
                    })
            })
        });
        assert_eq!(state.lock().unwrap().writes.len(), 3); // 0xB0, 0x39, 0x09
        assert_eq!(&state.lock().unwrap().writes[1][..3], &[0x00, 0x39, 6]);
        assert_eq!(&state.lock().unwrap().writes[2][..2], &[0x00, 0x09]);

        // Repeating the exact same sidetone value MUST NOT trigger another flash write.
        assert!(send(KEY_SIDETONE, ControlValue::Int(6)));
        assert!(send(KEY_MIC_VOLUME, ControlValue::Int(15)));
        wait("mic_volume recorded", || {
            devices.snapshot().into_iter().any(|d| {
                d.id == dev_id
                    && d.controls.iter().any(|c| {
                        c.id == ControlId::Setting(SettingKey::new(KEY_MIC_VOLUME))
                            && c.value == ControlValue::Int(15)
                    })
            })
        });
        assert_eq!(state.lock().unwrap().writes.len(), 5); // +0x37, +0x09 only
        assert_eq!(&state.lock().unwrap().writes[3][..3], &[0x00, 0x37, 15]);
        assert_eq!(&state.lock().unwrap().writes[4][..2], &[0x00, 0x09]);

        assert!(send(KEY_AUTO_OFF, ControlValue::Text("30".into())));
        assert!(send(KEY_EQ_PRESET, ControlValue::Text("focus".into())));
        wait("auto_off and eq_preset recorded", || {
            devices
                .snapshot()
                .into_iter()
                .any(|d| d.id == dev_id && d.controls.len() == 4)
        });
        {
            let writes = &state.lock().unwrap().writes;
            assert_eq!(writes.len(), 9);
            assert_eq!(&writes[5][..3], &[0x00, 0xA3, 30]);
            assert_eq!(&writes[6][..2], &[0x00, 0x09]);
            assert_eq!(&writes[7][..2], &[0x00, 0x33]);
            assert_eq!(&writes[8][..2], &[0x00, 0x09]);
        }

        // Out-of-range value refused by framework before reaching driver.
        assert!(send(KEY_MIC_VOLUME, ControlValue::Int(16)));
        wait("invalid mic volume rejected", || {
            devices
                .snapshot()
                .into_iter()
                .find(|d| d.id == dev_id)
                .is_some_and(|d| d.status == DeviceStatus::Failed)
        });
        assert_eq!(state.lock().unwrap().writes.len(), 9);

        // Resume (`reapply`) only queries battery (0xB0), never replays flash writes (0x09).
        {
            let mut s = state.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 79, 0x03)));
        }
        devices.resume();
        wait("battery refreshed on resume", || {
            devices.batteries().iter().any(|b| b.percent == Some(79))
        });
        {
            let writes = &state.lock().unwrap().writes;
            assert_eq!(writes.len(), 10);
            assert_eq!(&writes[9][..2], &[0x00, 0xB0]);
        }
        devices.shutdown();
    }

    #[test]
    fn reapply_drops_stale_handle_and_reads_on_first_call() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Clone)]
        struct SleepyBus {
            first: FakeHid,
            second: FakeHid,
            opens: Arc<AtomicUsize>,
        }

        impl HidEnumerator for SleepyBus {
            fn list_filtered(
                &self,
                vid_pids: &[(u16, u16)],
            ) -> Result<Vec<HidDeviceInfo>, HidError> {
                self.second.list_filtered(vid_pids)
            }

            fn open(
                &self,
                info: &HidDeviceInfo,
                spec: &DeviceSpec,
            ) -> Result<GuardedHid, HidError> {
                let n = self.opens.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    self.first.open(info, spec)
                } else {
                    self.second.open(info, spec)
                }
            }
        }

        let cols = sample_collections();
        let first = FakeHid::default();
        let st1 = first.add(cols[1].clone());
        {
            let mut s = st1.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 80, 0x03)));
        }
        let second = FakeHid::default();
        let st2 = second.add(cols[1].clone());
        {
            let mut s = st2.lock().unwrap();
            s.reads.push_back(Err(HidError::Timeout));
            s.reads
                .push_back(Ok(status_report_win(0x03, 0x00, 77, 0x01)));
        }
        let opens = Arc::new(AtomicUsize::new(0));
        let mut drv = SteelSeriesDriver::new(
            SleepyBus {
                first,
                second,
                opens: opens.clone(),
            },
            cols[1].clone(),
            specs::SPECS[0],
            false,
            fake_clock,
        );

        assert!(drv.start().is_ok());
        assert_eq!(drv.battery_pct, Some(80));
        assert_eq!(opens.load(Ordering::SeqCst), 1);

        // Simulate OS invalidating handle #1 during sleep.
        st1.lock().unwrap().connected = false;

        // ONE reapply() must drop handle #1, open handle #2, and read immediately without waiting 60s.
        assert!(drv.reapply().is_ok());
        assert_eq!(opens.load(Ordering::SeqCst), 2);
        assert_eq!(drv.battery_status, BatteryStatus::Ok);
        assert_eq!(drv.battery_pct, Some(77));
        assert_eq!(drv.charging, Some(true));
    }

    /// Manual read-only hardware probe for SteelSeries Arctis Nova 3P Wireless (`1038:2269`).
    /// Never runs unless `SYSVANE_HW_READ=1` is set explicitly.
    ///
    /// Step 0 (metadata only, access 0, 0 bytes sent):
    /// ```powershell
    /// $env:SYSVANE_HW_READ='1'; $env:SYSVANE_HW_STEP='0'; cargo test -p sysvane-core steelseries::tests::hw_probe_read_only -- --ignored --nocapture
    /// ```
    ///
    /// Step 1 (drains stale IN queue, sends `[0x00, 0xB0]` ONCE through `SPECS` + `GuardedHid`):
    /// ```powershell
    /// $env:SYSVANE_HW_READ='1'; $env:SYSVANE_HW_STEP='1'; cargo test -p sysvane-core steelseries::tests::hw_probe_read_only -- --ignored --nocapture
    /// ```
    #[cfg(windows)]
    #[test]
    #[ignore = "reads real SteelSeries 1038:2269 metadata/battery when SYSVANE_HW_READ=1"]
    fn hw_probe_read_only() {
        if std::env::var("SYSVANE_HW_READ").as_deref() != Ok("1") {
            eprintln!("skipped: set SYSVANE_HW_READ=1 to run");
            return;
        }
        let step = std::env::var("SYSVANE_HW_STEP").unwrap_or_else(|_| "0".into());
        if step != "0" && step != "1" {
            panic!("invalid SYSVANE_HW_STEP={step:?} (expected \"0\" or \"1\")");
        }

        let spec = specs::SPECS[0];
        let found = crate::modules::hid::WinHid
            .list_filtered(&[spec.match_rule.vid_pid()])
            .expect("list_filtered failed");
        let matching: Vec<_> = found
            .into_iter()
            .filter(|c| spec.match_rule.matches_hid(c))
            .collect();
        println!("matching_interfaces={}", matching.len());
        for c in &matching {
            println!(
                "interface={:?} usage_page=0x{:04X} usage=0x{:04X} input_report_len={} output_report_len={} feature_report_len={}",
                c.interface,
                c.usage_page,
                c.usage,
                c.input_report_len,
                c.output_report_len,
                c.feature_report_len
            );
        }
        assert_eq!(
            matching.len(),
            1,
            "expected exactly 1 matching MI_03 interface"
        );
        let info = matching[0].clone();
        validate_report_lengths(&info).expect("report lengths out of driver bounds");

        if step == "0" {
            println!("step=0 complete (0 bytes sent)");
            return;
        }

        let mut drv =
            SteelSeriesDriver::new(crate::modules::hid::WinHid, info, spec, false, unix_now_s);
        let (raw, reading) = drv
            .read_status_raw()
            .expect("single 0xB0 status query failed");
        let hex: Vec<String> = raw.iter().take(6).map(|b| format!("{b:02X}")).collect();
        println!("raw_first_6=[{}] reading={reading:?}", hex.join(" "));
    }
}
