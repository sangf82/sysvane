//! Multi-capability fake receiver proving the device framework handles:
//! - One USB/HID receiver (`0B05:1ACE`) owned by a single `Host` thread carrying paired keyboard + mouse
//! - Shared HID transport between battery telemetry and lighting/config commands
//! - Dynamic child states (online, sleeping, disconnected/unpaired, re-paired)
//! - Hotplug unplug & replug with a preserved `StableId`
//! - Hang isolation (watchdog reports receiver hung while other devices stay responsive)

use crate::modules::device::{
    BatteryCaps, CapabilityKind, CapabilitySnapshot, ConnectionState, LightingCaps, LogicalDevice,
    StableId,
};
use crate::modules::hid::{HidDevice, HidDeviceInfo, HidEnumerator, HidError, fake::FakeHid};
use crate::modules::registry::{DeviceSpec, DriverEntry, MatchRule, Probe};
use crate::modules::{DeviceDriver, Host};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysvane_wire::{
    BatteryDevice, BatteryKind, BatteryStatus, ConnectionKind, Control, ControlId, ControlValue,
    DeviceId, RgbDevice,
};

pub const RECEIVER_VID: u16 = 0x0B05;
pub const RECEIVER_PID: u16 = 0x1ACE;
pub const RECEIVER_PATH: &str = r"\\?\hid#vid_0b05&pid_1ace&mi_02#fake";

pub const SPECS: &[DeviceSpec] = &[DeviceSpec {
    id: "fake-rog-omni",
    vendor: "ASUS (fake)",
    model: "Fake Omni Receiver",
    match_rule: MatchRule::Hid {
        vid: RECEIVER_VID,
        pid: RECEIVER_PID,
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
}];

#[derive(Clone, Debug)]
pub struct PairedSlot {
    pub slot: &'static str,
    pub name: &'static str,
    pub model: &'static str,
    pub kind: BatteryKind,
    pub capabilities: &'static [CapabilityKind],
    pub connection: ConnectionState,
    pub battery_pct: Option<u8>,
    pub charging: Option<bool>,
    pub read_at_s: Option<u64>,
    pub color: String,
}

#[derive(Default)]
pub struct ReceiverSim {
    pub slots: Vec<PairedSlot>,
    pub hang: AtomicBool,
    pub reapply_count: u32,
}

impl ReceiverSim {
    pub fn with_keyboard_and_mouse() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            slots: vec![
                PairedSlot {
                    slot: "slot1",
                    name: "Fake Azoth",
                    model: "ROG Azoth (fake)",
                    kind: BatteryKind::Keyboard,
                    capabilities: &[
                        CapabilityKind::Keyboard,
                        CapabilityKind::Lighting,
                        CapabilityKind::Battery,
                    ],
                    connection: ConnectionState::Online,
                    battery_pct: Some(78),
                    charging: Some(false),
                    read_at_s: Some(1_766_660_000),
                    color: "3ECF8E".into(),
                },
                PairedSlot {
                    slot: "slot2",
                    name: "Fake Keris II Ace",
                    model: "ROG Keris II Ace (fake)",
                    kind: BatteryKind::Mouse,
                    capabilities: &[
                        CapabilityKind::Mouse,
                        CapabilityKind::Lighting,
                        CapabilityKind::Battery,
                    ],
                    connection: ConnectionState::Online,
                    battery_pct: Some(54),
                    charging: Some(true),
                    read_at_s: Some(1_766_660_000),
                    color: "FFFFFF".into(),
                },
            ],
            hang: AtomicBool::new(false),
            reapply_count: 0,
        }))
    }
}

pub fn sample_hid_info(serial: Option<&str>) -> HidDeviceInfo {
    HidDeviceInfo {
        path: RECEIVER_PATH.into(),
        vid: RECEIVER_VID,
        pid: RECEIVER_PID,
        version: 0x0100,
        usage_page: 0xFF00,
        usage: 0x0001,
        interface: Some(2),
        input_report_len: 65,
        output_report_len: 65,
        feature_report_len: 65,
        manufacturer: Some("ASUS (fake)".into()),
        product: Some("Fake Omni Receiver".into()),
        serial: serial.map(str::to_owned),
    }
}

pub struct FakeReceiver {
    stable_id: StableId,
    hid: Box<dyn HidDevice>,
    sim: Arc<Mutex<ReceiverSim>>,
    brightness: u8,
}

impl FakeReceiver {
    pub fn open(
        stable_id: StableId,
        bus: &FakeHid,
        path: &str,
        sim: Arc<Mutex<ReceiverSim>>,
    ) -> Result<Self, HidError> {
        let hid = bus.open(path)?;
        Ok(Self {
            stable_id,
            hid,
            sim,
            brightness: 80,
        })
    }

    pub fn driver_entry(bus: FakeHid, sim: Arc<Mutex<ReceiverSim>>) -> DriverEntry {
        DriverEntry::new("fake_receiver", SPECS, true, move |probe| {
            let Probe::Hid(info) = probe else {
                return Vec::new();
            };
            let stable = probe.stable_id();
            match Self::open(stable, &bus, &info.path, sim.clone()) {
                Ok(drv) => vec![Host::spawn(drv)],
                Err(_) => Vec::new(),
            }
        })
    }
}

impl DeviceDriver for FakeReceiver {
    fn id(&self) -> DeviceId {
        DeviceId::Fake
    }

    fn stable_id(&self) -> StableId {
        self.stable_id.clone()
    }

    fn declared_capabilities(&self) -> &'static [CapabilityKind] {
        SPECS[0].capabilities
    }

    fn name(&self) -> String {
        "Fake Omni Receiver".into()
    }

    fn model(&self) -> Option<String> {
        Some("0B05:1ACE (fake)".into())
    }

    fn controls(&self) -> Vec<Control> {
        vec![Control {
            id: ControlId::Brightness,
            value: ControlValue::Int(i64::from(self.brightness)),
        }]
    }

    fn snapshot_caps(&self) -> CapabilitySnapshot {
        let sim = self.sim.lock().unwrap();
        let lighting_devices = sim
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.connection != ConnectionState::Disconnected)
            .map(|(idx, s)| RgbDevice {
                index: idx as u8,
                name: s.name.to_owned(),
                modes: vec!["Static".into()],
                mode: "Static".into(),
                color: s.color.clone(),
                brightness: self.brightness,
                speed: None,
                direction: None,
                mode_caps: vec![],
                zones: vec![],
            })
            .collect();
        let batteries = sim
            .slots
            .iter()
            .map(|s| {
                let status = match (s.connection, s.battery_pct) {
                    (ConnectionState::Online, Some(_)) => BatteryStatus::Ok,
                    (ConnectionState::Online, None) => BatteryStatus::Unreadable,
                    (ConnectionState::Sleeping, _) => BatteryStatus::Sleeping,
                    (ConnectionState::Disconnected, _) => BatteryStatus::Disconnected,
                };
                BatteryDevice {
                    id: self.stable_id.child(s.slot).to_string(),
                    name: s.name.to_owned(),
                    kind: s.kind,
                    connection: ConnectionKind::Wireless24,
                    status,
                    percent: s.battery_pct,
                    charging: s.charging,
                    read_at_s: s.read_at_s,
                    low_threshold_pct: 20,
                }
            })
            .collect();
        CapabilitySnapshot {
            lighting: Some(LightingCaps {
                devices: lighting_devices,
            }),
            battery: Some(BatteryCaps { devices: batteries }),
            ..Default::default()
        }
    }

    fn children(&self) -> Vec<LogicalDevice> {
        let sim = self.sim.lock().unwrap();
        sim.slots
            .iter()
            .filter(|s| s.connection != ConnectionState::Disconnected)
            .map(|s| LogicalDevice {
                stable_id: self.stable_id.child(s.slot),
                parent_id: self.stable_id.clone(),
                name: s.name.to_owned(),
                model: Some(s.model.to_owned()),
                capabilities: s.capabilities,
                connection: s.connection,
            })
            .collect()
    }

    fn wake(&self) -> Option<Duration> {
        Some(Duration::from_millis(25))
    }

    fn tick(&mut self) -> Result<(), String> {
        // Polling goes through the same HID handle as `set()` — one owner, no contention.
        let mut buf = [0u8; 8];
        match self.hid.read(&mut buf, Duration::from_millis(1)) {
            Ok(_) | Err(HidError::Timeout) => Ok(()),
            Err(HidError::Disconnected) => Err("receiver disconnected".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&mut self, control: ControlId, value: ControlValue) -> Result<(), String> {
        while self.sim.lock().unwrap().hang.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        match (control, value) {
            (ControlId::Brightness, ControlValue::Int(v @ 0..=100)) => {
                let b = v as u8;
                self.hid
                    .write(&[0x00, 0xB1, b], Duration::from_millis(20))
                    .map_err(String::from)?;
                self.brightness = b;
                Ok(())
            }
            _ => Err("unsupported receiver control".into()),
        }
    }

    fn reapply(&mut self) -> Result<(), String> {
        self.sim.lock().unwrap().reapply_count += 1;
        self.hid
            .write(&[0x00, 0xB1, self.brightness], Duration::from_millis(20))
            .map_err(String::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::devices::Devices;
    use crate::modules::registry::Registry;
    use crate::modules::tests::wait;
    use sysvane_wire::{Command, DeviceStatus, PROTOCOL};

    #[test]
    fn receiver_hosts_two_paired_devices_handles_sleep_unpair_hotplug_and_hang() {
        let bus = FakeHid::default();
        let hid_state = bus.add(sample_hid_info(Some("OMNI01")));
        let sim = ReceiverSim::with_keyboard_and_mouse();

        let mut reg = Registry::new();
        reg.register(FakeReceiver::driver_entry(bus.clone(), sim.clone()));

        let devices = Devices::with(false, |_| Ok(()), vec![], Vec::new);
        devices.set_registry(reg);

        let probe = Probe::Hid(sample_hid_info(Some("OMNI01")));
        let stable = probe.stable_id();
        assert_eq!(stable.as_str(), "hid:0b05:1ace:omni01");

        // Arrival spawns one Host owning both paired devices.
        devices.reconcile_hotplug(std::slice::from_ref(&probe));
        wait("both paired children online", || {
            devices.logical_devices().len() == 2 && devices.batteries().len() == 2
        });
        assert_eq!(devices.by_capability(CapabilityKind::Battery).len(), 1);
        assert_eq!(devices.by_capability(CapabilityKind::Keyboard).len(), 1);
        assert_eq!(devices.by_capability(CapabilityKind::Mouse).len(), 1);
        assert_eq!(devices.by_capability(CapabilityKind::Lighting).len(), 1);
        assert!(devices.find_by_stable_id(&stable).is_some());

        // Brightness write uses the single shared HID handle.
        assert!(devices.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Fake,
            control: ControlId::Brightness,
            value: ControlValue::Int(45),
        }));
        wait("brightness written to HID", || {
            hid_state
                .lock()
                .unwrap()
                .writes
                .contains(&vec![0x00, 0xB1, 45])
        });

        // Mouse goes to sleep: stays in logical list as Sleeping, battery keeps last-known percent.
        sim.lock().unwrap().slots[1].connection = ConnectionState::Sleeping;
        wait("mouse sleeping", || {
            devices
                .batteries()
                .iter()
                .any(|b| b.id.ends_with("#slot2") && b.status == BatteryStatus::Sleeping)
        });
        let mouse_bat = devices
            .batteries()
            .into_iter()
            .find(|b| b.id.ends_with("#slot2"))
            .unwrap();
        assert_eq!(mouse_bat.percent, Some(54));
        assert!(
            devices
                .logical_devices()
                .iter()
                .any(|c| c.stable_id.as_str().ends_with("#slot2")
                    && c.connection == ConnectionState::Sleeping)
        );

        // Mouse disconnects/unpairs: removed from children & lighting, battery shows Disconnected.
        {
            let mut s = sim.lock().unwrap();
            s.slots[1].connection = ConnectionState::Disconnected;
            s.slots[1].battery_pct = None;
            s.slots[1].read_at_s = None;
        }
        wait("mouse disconnected", || {
            devices.logical_devices().len() == 1
                && devices
                    .batteries()
                    .iter()
                    .any(|b| b.id.ends_with("#slot2") && b.status == BatteryStatus::Disconnected)
        });
        assert_eq!(
            devices
                .find_by_stable_id(&stable)
                .unwrap()
                .rgb_devices
                .len(),
            1,
            "only keyboard remains in lighting"
        );

        // Reconciling again while still plugged keeps the same Host running (no duplicate reapply).
        let writes_before = hid_state.lock().unwrap().writes.len();
        devices.reconcile_hotplug(std::slice::from_ref(&probe));
        assert_eq!(hid_state.lock().unwrap().writes.len(), writes_before);

        // Unplug receiver: Host stops and disappears.
        bus.remove(RECEIVER_PATH);
        devices.reconcile_hotplug(&[]);
        assert!(devices.find_by_stable_id(&stable).is_none());
        assert!(devices.logical_devices().is_empty());

        // Replug receiver: spawns again with the exact same StableId.
        let hid_state_2 = bus.add(sample_hid_info(Some("OMNI01")));
        sim.lock().unwrap().slots[1].connection = ConnectionState::Online;
        sim.lock().unwrap().slots[1].battery_pct = Some(60);
        sim.lock().unwrap().slots[1].read_at_s = Some(1_766_660_100);
        devices.reconcile_hotplug(std::slice::from_ref(&probe));
        wait("replugged with same stable id", || {
            devices.find_by_stable_id(&stable).is_some() && devices.logical_devices().len() == 2
        });

        // Sleep/resume re-applies saved state on the receiver.
        devices.resume();
        wait("reapplied after resume", || {
            !hid_state_2.lock().unwrap().writes.is_empty()
        });

        // A hung receiver does not block Core commands.
        sim.lock().unwrap().hang.store(true, Ordering::SeqCst);
        assert!(devices.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Fake,
            control: ControlId::Brightness,
            value: ControlValue::Int(20),
        }));
        assert!(devices.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Core,
            control: ControlId::Autostart,
            value: ControlValue::Bool(true),
        }));
        wait("core responds while receiver hangs", || devices.autostart());
        sim.lock().unwrap().hang.store(false, Ordering::SeqCst);
        wait("receiver recovers", || {
            devices
                .find_by_stable_id(&stable)
                .is_some_and(|d| d.status == DeviceStatus::Ok)
        });
    }
}
