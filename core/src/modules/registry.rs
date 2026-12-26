//! Compiled-in registry for dynamic HID device drivers.
//! Fixed/singleton backends (OpenRGB, DDC/CI monitors, Levita WinUSB LCD) are spawned directly in
//! `main.rs` and never participate in HID probe matching (prevents shadowing — Neon B-1).
//!
//! No dynamic plugins and no per-module cargo features: adding a model of an existing protocol adds
//! a `DeviceSpec` entry; adding a new vendor registers one `DriverEntry`.

// shortcut: no real dynamic HID driver registered yet (next: ROG Omni, SteelSeries, Aura HID).
#![allow(dead_code)]

use crate::modules::Host;
use crate::modules::device::CapabilityKind;
use crate::modules::hid::{HidAllowlist, HidDeviceInfo};

/// How a dynamic HID driver identifies a physical device without running protocol commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchRule {
    /// HID device matched by VID:PID and optional usage page, usage, or USB interface (`&mi_XX`).
    Hid {
        vid: u16,
        pid: u16,
        usage_page: Option<u16>,
        usage: Option<u16>,
        interface: Option<i32>,
    },
}

impl MatchRule {
    pub fn vid_pid(&self) -> (u16, u16) {
        match *self {
            Self::Hid { vid, pid, .. } => (vid, pid),
        }
    }

    pub fn matches_hid(&self, info: &HidDeviceInfo) -> bool {
        info.matches(self)
    }
}

/// Static model data descriptor. Kept purely declarative so a new model sharing an existing protocol
/// only adds data instead of branching inside `Host`, `Devices`, or `safety`.
/// `allowlist` binds outbound HID command rules directly to the matched model spec (Opus 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceSpec {
    pub id: &'static str,
    pub vendor: &'static str,
    pub model: &'static str,
    pub match_rule: MatchRule,
    pub capabilities: &'static [CapabilityKind],
    pub allowlist: HidAllowlist,
}

/// Spawns one or more `Host`s for a physical HID device, receiving ALL sibling HID collections
/// belonging to that device plus the matched `DeviceSpec` (so the driver never matches `SPECS` twice).
type SpawnFn = Box<dyn Fn(&[HidDeviceInfo], &DeviceSpec) -> Vec<Host> + Send + Sync>;

/// One compiled-in dynamic HID driver registered with `Registry`.
pub struct DriverEntry {
    pub name: &'static str,
    pub specs: &'static [DeviceSpec],
    spawn: SpawnFn,
}

impl DriverEntry {
    pub fn new(
        name: &'static str,
        specs: &'static [DeviceSpec],
        spawn: impl Fn(&[HidDeviceInfo], &DeviceSpec) -> Vec<Host> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name,
            specs,
            spawn: Box::new(spawn),
        }
    }

    pub fn matching_spec(&self, collections: &[HidDeviceInfo]) -> Option<&DeviceSpec> {
        self.specs.iter().find(|spec| {
            collections
                .iter()
                .any(|info| spec.match_rule.matches_hid(info))
        })
    }

    pub fn spawn(&self, collections: &[HidDeviceInfo], spec: &DeviceSpec) -> Vec<Host> {
        (self.spawn)(collections, spec)
    }
}

/// Registry of compiled-in dynamic HID drivers. Immutable once handed to `Devices` inside `Arc`.
#[derive(Default)]
pub struct Registry {
    drivers: Vec<DriverEntry>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, entry: DriverEntry) {
        self.drivers.push(entry);
    }

    pub fn is_empty(&self) -> bool {
        self.drivers.is_empty()
    }

    /// Deduplicated `(VID, PID)` list used by `WinHid::list_filtered` so unrelated HID devices are
    /// never opened or queried.
    pub fn known_vid_pids(&self) -> Vec<(u16, u16)> {
        let mut out = Vec::new();
        for d in &self.drivers {
            for s in d.specs {
                let vp = s.match_rule.vid_pid();
                if !out.contains(&vp) {
                    out.push(vp);
                }
            }
        }
        out
    }

    /// Finds the first driver and spec matching any collection of a physical HID device.
    pub fn match_group(
        &self,
        collections: &[HidDeviceInfo],
    ) -> Option<(&DriverEntry, &DeviceSpec)> {
        self.drivers
            .iter()
            .find_map(|d| d.matching_spec(collections).map(|s| (d, s)))
    }

    /// Spawns hosts for a physical HID device group using its matched driver and spec.
    pub fn spawn_for_group(&self, collections: &[HidDeviceInfo]) -> Vec<Host> {
        match self.match_group(collections) {
            Some((driver, spec)) => driver.spawn(collections, spec),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPECS: &[DeviceSpec] = &[
        DeviceSpec {
            id: "asus-rog-omni",
            vendor: "ASUS",
            model: "ROG Omni Receiver",
            match_rule: MatchRule::Hid {
                vid: 0x0B05,
                pid: 0x1ACE,
                usage_page: Some(0xFF00),
                usage: None,
                interface: Some(2),
            },
            capabilities: &[
                CapabilityKind::Keyboard,
                CapabilityKind::Mouse,
                CapabilityKind::Lighting,
                CapabilityKind::Battery,
            ],
            allowlist: HidAllowlist::READ_ONLY,
        },
        DeviceSpec {
            id: "steelseries-nova-3p",
            vendor: "SteelSeries",
            model: "Arctis Nova 3P",
            match_rule: MatchRule::Hid {
                vid: 0x1038,
                pid: 0x2269,
                usage_page: Some(0xFFC0),
                usage: None,
                interface: Some(3),
            },
            capabilities: &[CapabilityKind::Headset, CapabilityKind::Battery],
            allowlist: HidAllowlist::READ_ONLY,
        },
    ];

    fn hid_info(vid: u16, pid: u16, usage_page: u16, interface: Option<i32>) -> HidDeviceInfo {
        HidDeviceInfo {
            path: format!(
                r"\\?\hid#vid_{vid:04x}&pid_{pid:04x}&mi_{:02x}#7&123&0&0000#{{g}}",
                interface.unwrap_or(0)
            ),
            vid,
            pid,
            version: 0,
            usage_page,
            usage: 1,
            interface,
            input_report_len: 65,
            output_report_len: 65,
            feature_report_len: 65,
            manufacturer: None,
            product: None,
            serial: Some("ABC123".into()),
            container_id: None,
        }
    }

    #[test]
    fn matches_hid_group_and_filters_vid_pids_without_shadowing() {
        let mut reg = Registry::new();
        reg.register(DriverEntry::new("test", SPECS, |_, _| Vec::new()));

        assert_eq!(
            reg.known_vid_pids(),
            vec![(0x0B05, 0x1ACE), (0x1038, 0x2269)]
        );

        // Composite device with multiple collections matches once on its control collection.
        let group = [
            hid_info(0x0B05, 0x1ACE, 0x0001, Some(0)),
            hid_info(0x0B05, 0x1ACE, 0xFF00, Some(2)),
        ];
        let (drv, spec) = reg.match_group(&group).unwrap();
        assert_eq!(drv.name, "test");
        assert_eq!(spec.id, "asus-rog-omni");

        // Wrong usage page / interface must not match.
        assert!(
            reg.match_group(&[hid_info(0x0B05, 0x1ACE, 0x0001, Some(2))])
                .is_none()
        );
        assert!(
            reg.match_group(&[hid_info(0x0B05, 0x1ACE, 0xFF00, Some(3))])
                .is_none()
        );
        // Empty registry never matches anything (Neon B-1).
        let empty = Registry::new();
        assert!(empty.is_empty());
        assert!(empty.known_vid_pids().is_empty());
        assert!(empty.match_group(&group).is_none());
    }
}
