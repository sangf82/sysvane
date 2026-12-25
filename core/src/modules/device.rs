//! Core device framework types: stable identifiers, declared capabilities, connection state,
//! logical child devices (for wireless receivers carrying paired peripherals), and capability snapshots.

use std::fmt;
use sysvane_wire::{BatteryDevice, Extra, FanHeader, LcdCard, RgbDevice};

/// Maximum length of a `StableId` in bytes.
pub const MAX_STABLE_ID_LEN: usize = 96;

/// Device identifier that stays stable across restarts, port moves, and scan-order changes.
/// Allowed characters: ASCII letters, digits, and `: _ - . #`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StableId(String);

impl StableId {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let valid = !s.is_empty()
            && s.len() <= MAX_STABLE_ID_LEN
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-' | b'.' | b'#')
            });
        if valid {
            Ok(Self(s))
        } else {
            Err(format!("invalid stable device id: {s:?}"))
        }
    }

    /// Creates a `StableId` from a validated literal or internally constructed ID.
    pub fn new(raw: &str) -> Self {
        Self::parse(raw).expect("valid stable id")
    }

    /// Returns the device identifier if this ID is valid.
    // shortcut: callers outside tests arrive with upcoming drivers and persistent config keys.
    #[allow(dead_code)]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Builds a safe ASCII segment from a display/serial string (lowercase, invalid chars become `-`).
    pub fn sanitize_segment(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut prev_dash = false;
        for b in raw.bytes() {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' {
                out.push((b as char).to_ascii_lowercase());
                prev_dash = false;
            } else if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        }
        while out.ends_with('-') {
            out.pop();
        }
        if out.is_empty() {
            "unknown".to_owned()
        } else {
            out
        }
    }

    /// Stable ID for a child logical device attached to this parent (e.g. `hid:0b05:1ace#slot1`).
    // shortcut: used by paired-device tests now; real caller will be ROG Omni driver.
    #[allow(dead_code)]
    pub fn child(&self, slot: &str) -> Self {
        let seg = Self::sanitize_segment(slot);
        let combined = format!("{}#{seg}", self.0);
        let truncated = if combined.len() > MAX_STABLE_ID_LEN {
            combined[..MAX_STABLE_ID_LEN].to_owned()
        } else {
            combined
        };
        Self::new(&truncated)
    }
}

impl fmt::Display for StableId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for StableId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Capabilities a device driver can declare (D-6). Shared services and safety gates key off these
/// rather than vendor or driver names.
#[allow(dead_code)]
// shortcut: Keyboard/Mouse/Headset/Battery used by tests now; real callers are ROG & SteelSeries drivers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CapabilityKind {
    Lighting,
    Fan,
    Display,
    Keyboard,
    Mouse,
    Headset,
    Lcd,
    Battery,
}

/// Current link/power state of a physical or paired logical device.
#[allow(dead_code)] // shortcut: Sleeping/Disconnected used by tests now; real callers are wireless drivers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConnectionState {
    #[default]
    Online,
    Sleeping,
    Disconnected,
}

/// A logical device owned by a parent `Host` thread (for example, a paired keyboard or mouse behind
/// a single ROG Omni Receiver USB handle).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogicalDevice {
    pub stable_id: StableId,
    pub parent_id: StableId,
    pub name: String,
    pub model: Option<String>,
    pub capabilities: &'static [CapabilityKind],
    pub connection: ConnectionState,
}

/// Display/monitor capability projection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayCaps {
    pub presets: Vec<u16>,
    pub extras: Vec<Extra>,
}

/// Cooler LCD capability projection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LcdCaps {
    pub cards: Vec<LcdCard>,
}

/// RGB lighting capability projection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightingCaps {
    pub devices: Vec<RgbDevice>,
}

/// Fan telemetry capability projection (read-only under D-8).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FanCaps {
    pub headers: Vec<FanHeader>,
}

/// Battery telemetry capability projection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatteryCaps {
    pub devices: Vec<BatteryDevice>,
}

/// Capability-grouped view emitted by a `DeviceDriver` after each job/tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CapabilitySnapshot {
    pub profiles: Vec<String>,
    pub modes: Vec<String>,
    pub display: Option<DisplayCaps>,
    pub lcd: Option<LcdCaps>,
    pub lighting: Option<LightingCaps>,
    pub fan: Option<FanCaps>,
    pub battery: Option<BatteryCaps>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_id_validates_and_builds_child_ids() {
        let id = StableId::parse("hid:0b05:1ace").unwrap();
        assert_eq!(id.as_str(), "hid:0b05:1ace");
        assert_eq!(id.child("Slot 1").as_str(), "hid:0b05:1ace#slot-1");
        assert_eq!(StableId::sanitize_segment("Display 2"), "display-2");
        assert_eq!(StableId::sanitize_segment("///"), "unknown");
        assert!(StableId::parse("").is_err());
        assert!(StableId::parse("bad id").is_err());
        assert!(StableId::parse("bad/id").is_err());
        assert!(StableId::parse("x".repeat(MAX_STABLE_ID_LEN + 1)).is_err());
    }
}
