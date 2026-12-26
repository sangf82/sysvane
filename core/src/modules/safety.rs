//! Capability-layer command validation and snapshot sanitization enforced centrally by `Devices`
//! and `Host`.
//!
//! What IS enforced by the Rust type system (cannot be bypassed by safe code):
//! - `FanWriteBackend` writes require `FanWriteToken` (no production constructor under D-8).
//! - HID outbound transfers go through `GuardedHid` bound to `DeviceSpec::allowlist` (multi-byte `prefix`).
//! - Monitor DDC writes require `vcp::WriteToken` carrying the validated `(code, value)`.
//! - LCD USB sends require `frame::SendToken` carrying the validated byte slice.
//!
//! What is enforced at runtime here:
//! - `guard_command` rejects fan writes (including `ControlId::Setting` on any target with `Fan`)
//!   and undeclared/read-only/out-of-range `ControlId::Setting`.
//! - `sanitize_fans`, `sanitize_batteries`, `sanitize_lighting` keep snapshots consistent.
//!
//! Convention / code-review only (cannot be prevented by types alone):
//! - `HidCommandRule::read_query` is declared by the driver author; reviewers MUST verify it against `source`.
//! - A driver calling `windows-sys` directly outside the shared transports, or misdeclaring capabilities.
//! - HID-controlled fans do not go through `FanWriteToken`.

use crate::modules::battery;
use crate::modules::device::CapabilityKind;
use crate::modules::fan;
use sysvane_wire::{
    BatteryDevice, ControlId, ControlValue, DeviceId, Extra, ExtraKind, FanHeader, RgbDevice,
};

/// Returns `Err` if a command violates capability-layer safety rules before it reaches any driver.
///
/// Under D-8 (fan writes disabled):
/// - Any command targeting `DeviceId::Fan(_)` is refused.
/// - Any command targeting a device whose sole declared capability is `CapabilityKind::Fan` is refused.
/// - Any fan write control (`FanMode`, `FanCurve`, `FanSpeed(_)`) is refused on every device.
/// - On a multi-capability device that includes `CapabilityKind::Fan`, only explicitly non-fan
///   controls are allowed (blocks `Profile`, `Enable`, `Level`, etc. from acting on fans indirectly).
pub fn guard_command(
    id: &DeviceId,
    caps: &[CapabilityKind],
    extras: &[Extra],
    control: &ControlId,
    value: &ControlValue,
) -> Result<(), String> {
    let fan_control = matches!(
        control,
        ControlId::FanMode | ControlId::FanCurve | ControlId::FanSpeed(_)
    );
    // The Fan page's lease: it starts reading, and writes nothing.
    if matches!(id, DeviceId::Fan(_))
        && matches!(
            (control, value),
            (ControlId::Preview, ControlValue::Bool(_))
        )
    {
        return Ok(());
    }
    let has_fan = caps.contains(&CapabilityKind::Fan);
    let fan_only = caps == [CapabilityKind::Fan];
    if matches!(id, DeviceId::Fan(_)) || fan_only || fan_control {
        return fan::reject_write(control.clone(), value);
    }
    if has_fan && !is_explicitly_non_fan_control(control) {
        return fan::reject_write(control.clone(), value);
    }
    if let ControlId::Setting(key) = control {
        guard_setting_command(extras, key.as_str(), value)?;
    }
    Ok(())
}

/// Controls known to target lighting/display state rather than fan curves or speeds.
/// `ControlId::Setting(_)` is intentionally excluded so a fan-capable device cannot receive
/// e.g. `Setting("pump_speed")` while D-8 is active (Opus 5).
fn is_explicitly_non_fan_control(control: &ControlId) -> bool {
    matches!(
        control,
        ControlId::RgbScope
            | ControlId::RgbAll
            | ControlId::RgbDevice
            | ControlId::RgbZone
            | ControlId::Brightness
            | ControlId::Contrast
    )
}

/// Validates `ControlId::Setting(key)` against the target device's declared `Device.extras`.
/// Refuses undeclared keys, read-only settings, type mismatches, out-of-range values, off-step values,
/// and unknown list choices before reaching the driver.
pub fn guard_setting_command(
    extras: &[Extra],
    key: &str,
    value: &ControlValue,
) -> Result<(), String> {
    let Some(spec) = extras
        .iter()
        .find(|e| e.key.as_ref().map(|k| k.as_str()) == Some(key))
    else {
        return Err(format!("setting {key:?} is not declared by this device"));
    };
    if spec.read_only {
        return Err(format!("setting {key:?} is read-only"));
    }
    match spec.kind {
        ExtraKind::Toggle => match value {
            ControlValue::Bool(_) => Ok(()),
            _ => Err(format!("setting {key:?} expects a boolean")),
        },
        ExtraKind::Range => {
            let ControlValue::Int(v) = *value else {
                return Err(format!("setting {key:?} expects an integer"));
            };
            let min = spec.min.unwrap_or(0);
            let max = spec.max.unwrap_or(100);
            let step = spec.step.unwrap_or(1).max(1) as u64;
            if min > max || v < min || v > max {
                return Err(format!("setting {key:?} must be between {min} and {max}"));
            }
            // `abs_diff` avoids signed overflow when `min == i64::MIN` and `v >= 0` (Neon R-N1).
            if v.abs_diff(min) % step != 0 {
                return Err(format!(
                    "setting {key:?} must advance in steps of {step} from {min}"
                ));
            }
            Ok(())
        }
        ExtraKind::List => {
            if !spec.choices.is_empty() {
                let ControlValue::Text(choice) = value else {
                    return Err(format!("setting {key:?} expects a choice string"));
                };
                if !spec.choices.iter().any(|c| c == choice) {
                    return Err(format!("choice {choice:?} is not allowed for {key:?}"));
                }
                Ok(())
            } else {
                let ControlValue::Int(v) = *value else {
                    return Err(format!("setting {key:?} expects an integer choice"));
                };
                let ok = u16::try_from(v).is_ok_and(|n| spec.values.contains(&n));
                if ok {
                    Ok(())
                } else {
                    Err(format!("value {v} is not allowed for {key:?}"))
                }
            }
        }
    }
}

/// Enforces read-only and hard duty floor invariants on every reported `FanHeader`, regardless of
/// what a driver returns.
pub fn sanitize_fans(headers: Vec<FanHeader>) -> Vec<FanHeader> {
    headers
        .into_iter()
        .map(|mut h| {
            h.min_duty_pct = h.min_duty_pct.max(fan::safety::floor_pct(h.kind));
            h.write_denied_reason = Some(fan::READ_ONLY_REASON.to_owned());
            h
        })
        .collect()
}

/// Drops invalid battery readings so `Unreadable` can never masquerade as `0%` and out-of-range
/// values never reach the snapshot.
pub fn sanitize_batteries(
    id: &DeviceId,
    batteries: Vec<BatteryDevice>,
) -> (Vec<BatteryDevice>, Option<String>) {
    let mut first_err: Option<String> = None;
    let clean = batteries
        .into_iter()
        .filter(|b| match battery::valid_reading(b) {
            Ok(()) => true,
            Err(e) => {
                first_err.get_or_insert_with(|| format!("{id:?}: {e}"));
                false
            }
        })
        .collect();
    (clean, first_err)
}

/// Normalizes reported `RgbDevice` entries: clamps `brightness` and zone brightness to `100`
/// (instead of dropping the controller from the UI — Opus N7), and drops only empty-named entries.
pub fn sanitize_lighting(
    id: &DeviceId,
    devices: Vec<RgbDevice>,
) -> (Vec<RgbDevice>, Option<String>) {
    let mut first_err: Option<String> = None;
    let clean = devices
        .into_iter()
        .filter_map(|mut d| {
            if d.name.trim().is_empty() {
                first_err
                    .get_or_insert_with(|| format!("{id:?}: RGB device name must not be empty"));
                return None;
            }
            if d.brightness > 100 {
                first_err.get_or_insert_with(|| {
                    format!(
                        "{id:?}: RGB device {} brightness {} clamped to 100",
                        d.name, d.brightness
                    )
                });
                d.brightness = 100;
            }
            for z in &mut d.zones {
                if z.brightness > 100 {
                    first_err.get_or_insert_with(|| {
                        format!(
                            "{id:?}: RGB zone {} brightness {} clamped to 100",
                            z.name, z.brightness
                        )
                    });
                    z.brightness = 100;
                }
            }
            Some(d)
        })
        .collect();
    (clean, first_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysvane_wire::{
        BatteryKind, BatteryStatus, ConnectionKind, FanKind, FanTempSource, RgbZone, SettingKey,
    };

    #[test]
    fn guard_command_refuses_all_fan_writes_and_ambiguous_combo_commands() {
        for (id, caps, ctl, val) in [
            (
                DeviceId::Fan(0),
                &[CapabilityKind::Fan][..],
                ControlId::FanSpeed(0),
                ControlValue::Int(50),
            ),
            (
                DeviceId::Fan(0),
                &[][..],
                ControlId::Profile,
                ControlValue::Text("turbo".into()),
            ),
            (
                DeviceId::Fake,
                &[CapabilityKind::Fan][..],
                ControlId::Enable,
                ControlValue::Bool(true),
            ),
            (
                DeviceId::Core,
                &[][..],
                ControlId::FanMode,
                ControlValue::Text("manual".into()),
            ),
            (
                DeviceId::Fake,
                &[CapabilityKind::Lighting, CapabilityKind::Fan][..],
                ControlId::FanCurve,
                ControlValue::Text("[]".into()),
            ),
            // Ambiguous controls like `Profile` / `Enable` on a combo Fan+Lighting device are refused (Opus N3).
            (
                DeviceId::Fake,
                &[CapabilityKind::Lighting, CapabilityKind::Fan][..],
                ControlId::Profile,
                ControlValue::Text("turbo".into()),
            ),
            (
                DeviceId::Fake,
                &[CapabilityKind::Lighting, CapabilityKind::Fan][..],
                ControlId::Enable,
                ControlValue::Bool(true),
            ),
        ] {
            let err = guard_command(&id, caps, &[], &ctl, &val).unwrap_err();
            assert!(err.contains("read-only"), "{err}");
        }

        // The Fan page's lease passes, as a `Bool` on a fan only.
        let lease = |id, value| {
            guard_command(
                &id,
                &[CapabilityKind::Fan],
                &[],
                &ControlId::Preview,
                &value,
            )
        };
        assert!(lease(DeviceId::Fan(0), ControlValue::Bool(true)).is_ok());
        assert!(lease(DeviceId::Fan(0), ControlValue::Int(1)).is_err());
        assert!(lease(DeviceId::Fake, ControlValue::Bool(true)).is_err());

        // Explicitly non-fan controls on a multi-capability device remain allowed.
        assert!(
            guard_command(
                &DeviceId::Fake,
                &[CapabilityKind::Lighting, CapabilityKind::Fan],
                &[],
                &ControlId::RgbAll,
                &ControlValue::Text("static,3ECF8E,100".into()),
            )
            .is_ok()
        );
        // `ControlId::Setting` on a target declaring `Fan` MUST be refused (Opus 5).
        let pump_key = SettingKey::new("pump_speed");
        let pump_extra = [Extra::range(
            pump_key.clone(),
            "pump_speed",
            0,
            100,
            1,
            Some("%"),
            false,
        )];
        assert!(
            guard_command(
                &DeviceId::Fake,
                &[CapabilityKind::Fan, CapabilityKind::Lighting],
                &pump_extra,
                &ControlId::Setting(pump_key),
                &ControlValue::Int(50),
            )
            .is_err()
        );
    }

    #[test]
    fn guard_setting_handles_extreme_i64_bounds_without_overflow() {
        let extras = [
            Extra::range(
                SettingKey::new("wide"),
                "wide",
                i64::MIN,
                i64::MAX,
                2,
                None,
                false,
            ),
            Extra::range(SettingKey::new("inv"), "inv", 10, 5, 1, None, false),
        ];
        assert!(guard_setting_command(&extras, "wide", &ControlValue::Int(0)).is_ok());
        assert!(guard_setting_command(&extras, "wide", &ControlValue::Int(i64::MIN)).is_ok());
        assert!(guard_setting_command(&extras, "inv", &ControlValue::Int(7)).is_err());
    }

    #[test]
    fn guard_setting_validates_toggle_range_step_list_and_read_only() {
        let extras = vec![
            Extra::toggle(SettingKey::new("sidetone_on"), "sidetone_on", false),
            Extra::range(
                SettingKey::new("dpi"),
                "dpi",
                100,
                42000,
                50,
                Some("DPI"),
                false,
            ),
            Extra::list(
                SettingKey::new("eq_preset"),
                "eq_preset",
                vec!["flat".into(), "bass".into()],
                None,
                false,
            ),
            Extra::range(
                SettingKey::new("fw_level"),
                "fw_level",
                0,
                10,
                1,
                None,
                true,
            ),
        ];

        assert!(guard_setting_command(&extras, "sidetone_on", &ControlValue::Bool(true)).is_ok());
        assert!(guard_setting_command(&extras, "sidetone_on", &ControlValue::Int(1)).is_err());
        assert!(guard_setting_command(&extras, "dpi", &ControlValue::Int(1600)).is_ok());
        assert!(guard_setting_command(&extras, "dpi", &ControlValue::Int(50)).is_err());
        assert!(guard_setting_command(&extras, "dpi", &ControlValue::Int(1625)).is_err());
        assert!(
            guard_setting_command(&extras, "eq_preset", &ControlValue::Text("flat".into())).is_ok()
        );
        assert!(
            guard_setting_command(&extras, "eq_preset", &ControlValue::Text("rock".into()))
                .is_err()
        );
        assert!(guard_setting_command(&extras, "fw_level", &ControlValue::Int(5)).is_err());
        assert!(guard_setting_command(&extras, "unknown_key", &ControlValue::Int(1)).is_err());
    }

    #[test]
    fn sanitize_fans_enforces_read_only_and_duty_floors() {
        let headers = vec![
            FanHeader {
                id: 4,
                name: "AIO_PUMP".into(),
                kind: FanKind::Pump,
                rpm: Some(2400),
                duty_pct: Some(75),
                mode: None,
                temp_source: FanTempSource::Cpu,
                min_duty_pct: 0,
                profile: None,
                curve: vec![],
                write_denied_reason: None,
            },
            FanHeader {
                id: 0,
                name: "CPU_FAN".into(),
                kind: FanKind::CpuFan,
                rpm: Some(1100),
                duty_pct: Some(40),
                mode: None,
                temp_source: FanTempSource::Cpu,
                min_duty_pct: 5,
                profile: None,
                curve: vec![],
                write_denied_reason: Some("custom".into()),
            },
        ];
        let clean = sanitize_fans(headers);
        assert_eq!(clean[0].min_duty_pct, fan::safety::PUMP_FLOOR_PCT);
        assert_eq!(clean[1].min_duty_pct, fan::safety::CPU_FAN_FLOOR_PCT);
        assert!(
            clean
                .iter()
                .all(|h| h.write_denied_reason.as_deref() == Some(fan::READ_ONLY_REASON))
        );
    }

    #[test]
    fn sanitize_batteries_drops_invalid_and_keeps_valid_zero() {
        let valid_zero = BatteryDevice {
            id: "hid:0b05:1ace#mouse".into(),
            name: "Mouse".into(),
            kind: BatteryKind::Mouse,
            connection: ConnectionKind::Wireless24,
            status: BatteryStatus::Ok,
            percent: Some(0),
            charging: Some(false),
            read_at_s: Some(1_766_660_000),
            low_threshold_pct: 20,
        };
        let invalid = BatteryDevice {
            id: "hid:bad".into(),
            status: BatteryStatus::Unreadable,
            percent: Some(0),
            ..valid_zero.clone()
        };
        let (clean, err) = sanitize_batteries(&DeviceId::Fake, vec![valid_zero.clone(), invalid]);
        assert_eq!(clean, vec![valid_zero]);
        assert!(err.is_some());
    }

    #[test]
    fn sanitize_lighting_clamps_brightness_instead_of_dropping_device() {
        let good = RgbDevice {
            index: 0,
            name: "Board".into(),
            modes: vec!["Static".into()],
            mode: "Static".into(),
            color: "3ECF8E".into(),
            brightness: 120,
            speed: None,
            direction: None,
            mode_caps: vec![],
            zones: vec![RgbZone {
                index: 0,
                name: "Z0".into(),
                led_count: 10,
                mode: "Static".into(),
                color: "3ECF8E".into(),
                speed: None,
                direction: None,
                brightness: 150,
            }],
        };
        let empty_name = RgbDevice {
            index: 1,
            name: "   ".into(),
            ..good.clone()
        };
        let (clean, err) = sanitize_lighting(&DeviceId::Rgb, vec![good, empty_name]);
        assert_eq!(clean.len(), 1, "device kept so user can adjust it");
        assert_eq!(clean[0].brightness, 100);
        assert_eq!(clean[0].zones[0].brightness, 100);
        assert!(err.is_some());
    }
}
