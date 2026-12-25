//! Wireless peripheral battery validation and test fixtures. Pure logic; no hardware access.
//! Real HID battery reading (e.g. for ROG Omni Receiver `0B05:1ACE`) is not implemented yet.

use crate::modules::config as store;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use sysvane_wire::{BatteryDevice, BatteryStatus};

pub const DEFAULT_LOW_THRESHOLD_PCT: u8 = 20;
pub const MIN_LOW_THRESHOLD_PCT: u8 = 1;
pub const MAX_LOW_THRESHOLD_PCT: u8 = 50;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct BatteryConfig {
    pub low_threshold_pct: u8,
}

impl Default for BatteryConfig {
    fn default() -> Self {
        Self {
            low_threshold_pct: DEFAULT_LOW_THRESHOLD_PCT,
        }
    }
}

pub fn config_path() -> PathBuf {
    store::dir().join("battery.toml")
}

/// Loads `battery.toml`, falling back to `DEFAULT_LOW_THRESHOLD_PCT` if malformed or out of range.
pub fn load_low_threshold(path: &Path) -> u8 {
    let cfg: BatteryConfig = store::load(path);
    valid_low_threshold(i64::from(cfg.low_threshold_pct)).unwrap_or_else(|e| {
        crate::system::log::error(&format!("{}: {e}; using default", path.display()));
        DEFAULT_LOW_THRESHOLD_PCT
    })
}

pub fn save_low_threshold(path: &Path, pct: u8) -> Result<(), String> {
    let valid = valid_low_threshold(i64::from(pct))?;
    store::save(
        path,
        &BatteryConfig {
            low_threshold_pct: valid,
        },
    )
}

pub fn valid_percent(v: i64) -> Result<u8, String> {
    match u8::try_from(v) {
        Ok(p @ 0..=100) => Ok(p),
        _ => Err(format!("battery percent is 0 to 100, not {v}")),
    }
}

pub fn valid_low_threshold(v: i64) -> Result<u8, String> {
    match u8::try_from(v) {
        Ok(p @ MIN_LOW_THRESHOLD_PCT..=MAX_LOW_THRESHOLD_PCT) => Ok(p),
        _ => Err(format!(
            "low battery threshold is {MIN_LOW_THRESHOLD_PCT} to {MAX_LOW_THRESHOLD_PCT}, not {v}"
        )),
    }
}

/// Checks invariants for one battery entry: `percent` is in `0..=100`, `Ok` always carries a reading
/// (including genuine `Some(0)`), and `Unreadable` carries `None` so it can never masquerade as `0%`.
pub fn valid_reading(d: &BatteryDevice) -> Result<(), String> {
    if d.id.trim().is_empty() {
        return Err("battery device id must not be empty".to_owned());
    }
    if d.name.trim().is_empty() {
        return Err("battery device name must not be empty".to_owned());
    }
    if let Some(p) = d.percent {
        valid_percent(i64::from(p))?;
    }
    if d.percent.is_some() && d.read_at_s.is_none() {
        return Err("battery percent requires read_at_s".to_owned());
    }
    valid_low_threshold(i64::from(d.low_threshold_pct))?;
    match (d.status, d.percent) {
        (BatteryStatus::Ok, None) => Err("battery status ok requires a percent reading".to_owned()),
        (BatteryStatus::Unreadable, Some(_)) => {
            Err("battery status unreadable must not carry a percent reading".to_owned())
        }
        _ => Ok(()),
    }
}

/// Sample wireless batteries for tests only; never used as real hardware readings.
#[cfg(test)]
pub fn sample_batteries(low_threshold_pct: u8) -> Vec<BatteryDevice> {
    use sysvane_wire::{BatteryKind, ConnectionKind};
    vec![
        BatteryDevice {
            id: "fake:azoth".into(),
            name: "ROG Azoth (fake)".into(),
            kind: BatteryKind::Keyboard,
            connection: ConnectionKind::Wireless24,
            status: BatteryStatus::Ok,
            percent: Some(78),
            charging: Some(false),
            read_at_s: Some(1_766_660_000),
            low_threshold_pct,
        },
        BatteryDevice {
            id: "fake:keris".into(),
            name: "ROG Keris II Ace (fake)".into(),
            kind: BatteryKind::Mouse,
            connection: ConnectionKind::Wireless24,
            status: BatteryStatus::Ok,
            percent: Some(0),
            charging: Some(false),
            read_at_s: Some(1_766_660_000),
            low_threshold_pct,
        },
        BatteryDevice {
            id: "fake:unreadable".into(),
            name: "Unreadable Device (fake)".into(),
            kind: BatteryKind::Headset,
            connection: ConnectionKind::Bluetooth,
            status: BatteryStatus::Unreadable,
            percent: None,
            charging: None,
            read_at_s: None,
            low_threshold_pct,
        },
        BatteryDevice {
            id: "fake:sleeping".into(),
            name: "Sleeping Mouse (fake)".into(),
            kind: BatteryKind::Mouse,
            connection: ConnectionKind::Wireless24,
            status: BatteryStatus::Sleeping,
            percent: Some(45),
            charging: Some(false),
            read_at_s: Some(1_766_659_000),
            low_threshold_pct,
        },
        BatteryDevice {
            id: "fake:disconnected".into(),
            name: "Disconnected Keyboard (fake)".into(),
            kind: BatteryKind::Keyboard,
            connection: ConnectionKind::Wireless24,
            status: BatteryStatus::Disconnected,
            percent: None,
            charging: None,
            read_at_s: None,
            low_threshold_pct,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysvane_wire::{BatteryKind, ConnectionKind};

    fn base() -> BatteryDevice {
        BatteryDevice {
            id: "fake:dev".into(),
            name: "Sample".into(),
            kind: BatteryKind::Mouse,
            connection: ConnectionKind::Wireless24,
            status: BatteryStatus::Ok,
            percent: Some(50),
            charging: Some(false),
            read_at_s: Some(1_766_660_000),
            low_threshold_pct: DEFAULT_LOW_THRESHOLD_PCT,
        }
    }

    #[test]
    fn sample_entries_are_valid_and_distinguish_zero_from_unreadable() {
        let samples = sample_batteries(DEFAULT_LOW_THRESHOLD_PCT);
        for d in &samples {
            assert!(valid_reading(d).is_ok(), "{d:?}");
        }
        let zero = samples.iter().find(|d| d.id == "fake:keris").unwrap();
        let unread = samples.iter().find(|d| d.id == "fake:unreadable").unwrap();
        assert_eq!((zero.status, zero.percent), (BatteryStatus::Ok, Some(0)));
        assert_eq!(
            (unread.status, unread.percent),
            (BatteryStatus::Unreadable, None)
        );
    }

    #[test]
    fn rejects_out_of_range_and_inconsistent_readings() {
        assert_eq!(valid_percent(0), Ok(0));
        assert_eq!(valid_percent(100), Ok(100));
        assert!(valid_percent(-1).is_err());
        assert!(valid_percent(101).is_err());

        assert_eq!(valid_low_threshold(1), Ok(1));
        assert_eq!(valid_low_threshold(50), Ok(50));
        assert!(valid_low_threshold(0).is_err());
        assert!(valid_low_threshold(-5).is_err());
        assert!(valid_low_threshold(51).is_err());

        let mut bad = base();
        bad.percent = Some(101);
        assert!(valid_reading(&bad).is_err());

        let mut ok_none = base();
        ok_none.percent = None;
        assert!(valid_reading(&ok_none).is_err());

        let mut unread_some = base();
        unread_some.status = BatteryStatus::Unreadable;
        unread_some.percent = Some(0);
        assert!(valid_reading(&unread_some).is_err());

        let mut bad_threshold = base();
        bad_threshold.low_threshold_pct = 0;
        assert!(valid_reading(&bad_threshold).is_err());

        let mut ok_no_ts = base();
        ok_no_ts.read_at_s = None;
        assert!(valid_reading(&ok_no_ts).is_err());

        let mut sleeping_no_ts = base();
        sleeping_no_ts.status = BatteryStatus::Sleeping;
        sleeping_no_ts.read_at_s = None;
        assert!(valid_reading(&sleeping_no_ts).is_err());
    }
}
