//! Compiled-in driver registry, model specs, and device matching rules.
//! No dynamic plugins and no per-module cargo features: adding a model of an existing protocol means
//! adding a `DeviceSpec` entry; adding a new vendor means registering one `DriverEntry`.
// shortcut: dynamic matching/spawning is exercised in tests now; live callers arrive with hotplug drivers.
#![allow(dead_code)]

use crate::modules::Host;
use crate::modules::device::{CapabilityKind, StableId};
use crate::modules::hid::HidDeviceInfo;

/// How a driver identifies a physical device without running protocol commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchRule {
    /// Singleton backend always present (for example, OpenRGB CLI service).
    Always,
    /// USB device matched by vendor/product ID.
    UsbVidPid { vid: u16, pid: u16 },
    /// HID device matched by VID:PID and optional usage page, usage, or USB interface (`&mi_XX`).
    Hid {
        vid: u16,
        pid: u16,
        usage_page: Option<u16>,
        usage: Option<u16>,
        interface: Option<i32>,
    },
    /// Custom enumerator keyed by bus name (for example, `"monitor"` for DXVA2 DDC/CI or `"superio"`).
    Custom(&'static str),
}

impl MatchRule {
    pub fn matches(&self, probe: &Probe) -> bool {
        match (self, probe) {
            (Self::Always, _) => true,
            (Self::UsbVidPid { vid, pid }, Probe::Usb { vid: v, pid: p, .. }) => {
                vid == v && pid == p
            }
            (Self::Hid { .. }, Probe::Hid(info)) => info.matches(self),
            (Self::Custom(bus), Probe::Custom { bus: found, .. }) => bus == found,
            _ => false,
        }
    }
}

/// Static model data descriptor. Kept purely declarative so a new model sharing an existing protocol
/// only adds data instead of branching inside `Host`, `Devices`, or `safety`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceSpec {
    pub id: &'static str,
    pub vendor: &'static str,
    pub model: &'static str,
    pub match_rule: MatchRule,
    pub capabilities: &'static [CapabilityKind],
}

/// Device discovery record fed to `Registry::match_probe` and hotplug reconciliation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    Usb {
        vid: u16,
        pid: u16,
        serial: Option<String>,
    },
    Hid(HidDeviceInfo),
    Custom {
        bus: &'static str,
        key: String,
    },
}

impl Probe {
    /// Derives a deterministic `StableId` for hotplug tracking and restart persistence.
    pub fn stable_id(&self) -> StableId {
        match self {
            Self::Usb { vid, pid, serial } => match serial.as_deref().filter(|s| !s.is_empty()) {
                Some(s) => StableId::new(&format!(
                    "usb:{vid:04x}:{pid:04x}:{}",
                    StableId::sanitize_segment(s)
                )),
                None => StableId::new(&format!("usb:{vid:04x}:{pid:04x}")),
            },
            Self::Hid(info) => match info.serial.as_deref().filter(|s| !s.is_empty()) {
                Some(s) => StableId::new(&format!(
                    "hid:{:04x}:{:04x}:{}",
                    info.vid,
                    info.pid,
                    StableId::sanitize_segment(s)
                )),
                None => StableId::new(&format!("hid:{:04x}:{:04x}", info.vid, info.pid)),
            },
            Self::Custom { bus, key } => StableId::new(&format!(
                "{}:{}",
                StableId::sanitize_segment(bus),
                StableId::sanitize_segment(key)
            )),
        }
    }
}

type SpawnFn = Box<dyn Fn(&Probe) -> Vec<Host> + Send + Sync>;

/// One compiled-in driver registered with `Registry`.
pub struct DriverEntry {
    pub name: &'static str,
    pub specs: &'static [DeviceSpec],
    /// True when the driver handles dynamic arrival/removal probes via `Devices::reconcile_hotplug`.
    pub hotplug: bool,
    spawn: SpawnFn,
}

impl DriverEntry {
    pub fn new(
        name: &'static str,
        specs: &'static [DeviceSpec],
        hotplug: bool,
        spawn: impl Fn(&Probe) -> Vec<Host> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name,
            specs,
            hotplug,
            spawn: Box::new(spawn),
        }
    }

    pub fn matching_spec(&self, probe: &Probe) -> Option<&DeviceSpec> {
        self.specs.iter().find(|s| s.match_rule.matches(probe))
    }

    pub fn spawn(&self, probe: &Probe) -> Vec<Host> {
        (self.spawn)(probe)
    }
}

/// Registry of compiled-in device drivers.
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

    /// Returns the first registered driver + spec matching `probe`.
    pub fn match_probe(&self, probe: &Probe) -> Option<(&DriverEntry, &DeviceSpec)> {
        self.drivers
            .iter()
            .find_map(|d| d.matching_spec(probe).map(|s| (d, s)))
    }

    /// Spawns hosts for all probes matching a hotplug-enabled driver.
    pub fn spawn_for_probe(&self, probe: &Probe) -> Vec<Host> {
        self.match_probe(probe)
            .filter(|(d, _)| d.hotplug)
            .map(|(d, _)| d.spawn(probe))
            .unwrap_or_default()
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
        },
        DeviceSpec {
            id: "thermalright-levita-lcd",
            vendor: "Thermalright",
            model: "Levita Vision 360",
            match_rule: MatchRule::UsbVidPid {
                vid: 0x87AD,
                pid: 0x70DB,
            },
            capabilities: &[CapabilityKind::Lcd],
        },
    ];

    fn hid_probe(vid: u16, pid: u16, usage_page: u16, interface: Option<i32>) -> Probe {
        Probe::Hid(HidDeviceInfo {
            path: String::new(),
            vid,
            pid,
            version: 0,
            usage_page,
            usage: 1,
            interface,
            input_report_len: 64,
            output_report_len: 64,
            feature_report_len: 0,
            manufacturer: None,
            product: None,
            serial: Some("ABC123".into()),
        })
    }

    #[test]
    fn matches_hid_usb_and_generates_stable_ids() {
        let mut reg = Registry::new();
        reg.register(DriverEntry::new("test", SPECS, true, |_| Vec::new()));

        let omni = hid_probe(0x0B05, 0x1ACE, 0xFF00, Some(2));
        let (drv, spec) = reg.match_probe(&omni).unwrap();
        assert_eq!(drv.name, "test");
        assert_eq!(spec.id, "asus-rog-omni");
        assert_eq!(omni.stable_id().as_str(), "hid:0b05:1ace:abc123");

        // Wrong usage page or interface must not match.
        assert!(
            reg.match_probe(&hid_probe(0x0B05, 0x1ACE, 0x0001, Some(2)))
                .is_none()
        );
        assert!(
            reg.match_probe(&hid_probe(0x0B05, 0x1ACE, 0xFF00, Some(3)))
                .is_none()
        );

        let lcd = Probe::Usb {
            vid: 0x87AD,
            pid: 0x70DB,
            serial: None,
        };
        assert_eq!(
            reg.match_probe(&lcd).unwrap().1.id,
            "thermalright-levita-lcd"
        );
        assert_eq!(lcd.stable_id().as_str(), "usb:87ad:70db");

        let mon = Probe::Custom {
            bus: "monitor",
            key: "ACR0A4B-SN1".into(),
        };
        assert_eq!(mon.stable_id().as_str(), "monitor:acr0a4b-sn1");
    }
}
