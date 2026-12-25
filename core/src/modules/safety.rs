//! Capability-layer safety gates enforced centrally by `Devices` and `Host` so no new driver can
//! bypass them. Protocol-specific hardware write allowlists (`monitor::vcp::write`, `lcd::frame::Guarded`)
//! remain the single bus-level gate inside their respective drivers.

use crate::modules::battery;
use crate::modules::device::CapabilityKind;
use crate::modules::fan;
use sysvane_wire::{BatteryDevice, ControlId, ControlValue, DeviceId, FanHeader, RgbDevice};

/// Returns `Err` if a command violates capability-layer safety rules before it reaches any driver.
///
/// Under D-8 (fan writes disabled):
/// - Any command targeting `DeviceId::Fan(_)` is refused.
/// - Any command targeting a device whose sole declared capability is `CapabilityKind::Fan` is refused.
/// - Any fan write control (`FanMode`, `FanCurve`, `FanSpeed(_)`) is refused on every device.
pub fn guard_command(
    id: DeviceId,
    caps: &[CapabilityKind],
    control: ControlId,
    value: &ControlValue,
) -> Result<(), String> {
    let fan_control = matches!(
        control,
        ControlId::FanMode | ControlId::FanCurve | ControlId::FanSpeed(_)
    );
    let fan_only = caps == [CapabilityKind::Fan];
    if matches!(id, DeviceId::Fan(_)) || fan_only || fan_control {
        return fan::reject_write(control, value);
    }
    Ok(())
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
    id: DeviceId,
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

/// Checks basic invariants on reported `RgbDevice` entries (`brightness <= 100`, non-empty name).
pub fn sanitize_lighting(
    id: DeviceId,
    devices: Vec<RgbDevice>,
) -> (Vec<RgbDevice>, Option<String>) {
    let mut first_err: Option<String> = None;
    let clean = devices
        .into_iter()
        .filter(|d| {
            let err = if d.name.trim().is_empty() {
                Some("RGB device name must not be empty".to_owned())
            } else if d.brightness > 100 {
                Some(format!(
                    "RGB device {} brightness {} exceeds 100",
                    d.name, d.brightness
                ))
            } else if d.zones.iter().any(|z| z.brightness > 100) {
                Some(format!("RGB device {} has zone brightness > 100", d.name))
            } else {
                None
            };
            match err {
                None => true,
                Some(e) => {
                    first_err.get_or_insert_with(|| format!("{id:?}: {e}"));
                    false
                }
            }
        })
        .collect();
    (clean, first_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysvane_wire::{
        BatteryKind, BatteryStatus, ConnectionKind, FanKind, FanTempSource, RgbZone,
    };

    #[test]
    fn guard_command_refuses_all_fan_writes_and_allows_non_fan_on_combo_device() {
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
        ] {
            let err = guard_command(id, caps, ctl, &val).unwrap_err();
            assert!(err.contains("read-only"), "{err}");
        }

        // Non-fan controls on a multi-capability device that also reports fans remain allowed.
        assert!(
            guard_command(
                DeviceId::Fake,
                &[CapabilityKind::Lighting, CapabilityKind::Fan],
                ControlId::RgbAll,
                &ControlValue::Text("static,3ECF8E,100".into()),
            )
            .is_ok()
        );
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
                min_duty_pct: 0, // driver tried to lower floor
                profile: None,
                curve: vec![],
                write_denied_reason: None, // driver tried to mark writable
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
        let (clean, err) = sanitize_batteries(DeviceId::Fake, vec![valid_zero.clone(), invalid]);
        assert_eq!(clean, vec![valid_zero]);
        assert!(err.is_some());
    }

    #[test]
    fn sanitize_lighting_drops_invalid_entries() {
        let good = RgbDevice {
            index: 0,
            name: "Board".into(),
            modes: vec!["Static".into()],
            mode: "Static".into(),
            color: "3ECF8E".into(),
            brightness: 80,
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
                brightness: 100,
            }],
        };
        let bad_bright = RgbDevice {
            index: 1,
            name: "Bad".into(),
            brightness: 120,
            ..good.clone()
        };
        let bad_zone = RgbDevice {
            index: 2,
            name: "BadZone".into(),
            zones: vec![RgbZone {
                brightness: 101,
                ..good.zones[0].clone()
            }],
            ..good.clone()
        };
        let (clean, err) =
            sanitize_lighting(DeviceId::Rgb, vec![good.clone(), bad_bright, bad_zone]);
        assert_eq!(clean, vec![good]);
        assert!(err.is_some());
    }
}
