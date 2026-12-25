//! Multi-capability fake receiver proving the device framework handles:
//! - One physical USB/HID receiver (`0B05:1ACE`) with multiple collections -> ONE `Host` thread
//! - `GuardedHid` + `HidAllowlist` with full 65-byte Windows report lengths
//! - Paired keyboard + mouse identified by **device PID/UID** (not slot number!)
//! - Child devices surfaced in `Snapshot.devices` (`parent: Some(receiver_id)`) and addressed via `DeviceId::Id(...)`
//! - Generic peripheral settings (`ControlId::Setting`) validated before reaching the driver
//! - Sleep, disconnect/unpair, re-pair, hotplug unplug/replug (open count checked!), resume, and hang isolation

use crate::modules::device::{CapabilityKind, CapabilitySnapshot, ConnectionState, LogicalDevice};
use crate::modules::hid::{
    GuardedHid, HidAllowlist, HidCommandRule, HidDeviceInfo, HidEnumerator, HidError,
    HidReportKind, fake::FakeHid,
};
use crate::modules::registry::{DeviceSpec, DriverEntry, MatchRule};
use crate::modules::{DeviceDriver, Host};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysvane_wire::{
    BatteryDevice, BatteryKind, BatteryStatus, ConnectionKind, Control, ControlId, ControlValue,
    DeviceId, Extra, SettingKey, StableId,
};

pub const RECEIVER_VID: u16 = 0x0B05;
pub const RECEIVER_PID: u16 = 0x1ACE;
pub const RECEIVER_PATH_COL1: &str = r"\\?\hid#vid_0b05&pid_1ace&mi_02&col01#7&omni&0&0000#{g}";
pub const RECEIVER_PATH_COL2: &str = r"\\?\hid#vid_0b05&pid_1ace&mi_02&col02#7&omni&0&0001#{g}";

const RECEIVER_ALLOWLIST: HidAllowlist = HidAllowlist::new(&[
    HidCommandRule {
        kind: HidReportKind::Output,
        report_id: 0x00,
        cmd_offset: Some(1),
        cmd_byte: Some(0xB0), // read-only battery query
        min_len: 2,
        max_len: 65,
        read_query: true,
    },
    HidCommandRule {
        kind: HidReportKind::Output,
        report_id: 0x00,
        cmd_offset: Some(1),
        cmd_byte: Some(0xB1), // brightness / DPI write
        min_len: 3,
        max_len: 65,
        read_query: false,
    },
]);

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
pub struct PairedDevice {
    /// Own device identifier (PID/MAC/UID), NOT slot index (Neon section 5.3).
    pub device_key: &'static str,
    pub name: &'static str,
    pub model: &'static str,
    pub kind: BatteryKind,
    pub capabilities: &'static [CapabilityKind],
    pub connection: ConnectionState,
    pub battery_pct: Option<u8>,
    pub charging: Option<bool>,
    pub read_at_s: Option<u64>,
    pub dpi: i64,
}

#[derive(Default)]
pub struct ReceiverSim {
    pub paired: Vec<PairedDevice>,
    pub hang: AtomicBool,
    pub reapply_count: u32,
}

impl ReceiverSim {
    pub fn with_keyboard_and_mouse() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            paired: vec![
                PairedDevice {
                    device_key: "pid-1b16",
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
                    dpi: 0,
                },
                PairedDevice {
                    device_key: "pid-1b1a",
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
                    dpi: 1600,
                },
            ],
            hang: AtomicBool::new(false),
            reapply_count: 0,
        }))
    }
}

pub fn sample_collections(serial: Option<&str>) -> Vec<HidDeviceInfo> {
    let base = HidDeviceInfo {
        path: RECEIVER_PATH_COL1.into(),
        vid: RECEIVER_VID,
        pid: RECEIVER_PID,
        version: 0x0100,
        usage_page: 0x0001, // generic desktop collection
        usage: 0x0006,
        interface: Some(2),
        input_report_len: 65,
        output_report_len: 65,
        feature_report_len: 65,
        manufacturer: Some("ASUS (fake)".into()),
        product: Some("Fake Omni Receiver".into()),
        serial: serial.map(str::to_owned),
    };
    let control = HidDeviceInfo {
        path: RECEIVER_PATH_COL2.into(),
        usage_page: 0xFF00, // vendor control collection
        usage: 0x0001,
        ..base.clone()
    };
    vec![base, control]
}

pub struct FakeReceiver {
    stable_id: StableId,
    hid: GuardedHid,
    sim: Arc<Mutex<ReceiverSim>>,
    brightness: u8,
}

impl FakeReceiver {
    pub fn driver_entry(
        bus: FakeHid,
        sim: Arc<Mutex<ReceiverSim>>,
        open_count: Arc<AtomicU32>,
    ) -> DriverEntry {
        DriverEntry::new("fake_receiver", SPECS, move |collections, spec| {
            let Some(ctrl) = collections.iter().find(|c| spec.match_rule.matches_hid(c)) else {
                return Vec::new();
            };
            let Ok(hid) = bus.open(&ctrl.path, RECEIVER_ALLOWLIST) else {
                return Vec::new();
            };
            open_count.fetch_add(1, Ordering::SeqCst);
            vec![Host::spawn(Self {
                stable_id: ctrl.stable_id(),
                hid,
                sim: sim.clone(),
                brightness: 80,
            })]
        })
    }
}

impl DeviceDriver for FakeReceiver {
    fn id(&self) -> DeviceId {
        DeviceId::Id(self.stable_id.clone())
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
        let batteries = sim
            .paired
            .iter()
            .map(|p| {
                let status = match (p.connection, p.battery_pct) {
                    (ConnectionState::Online, Some(_)) => BatteryStatus::Ok,
                    (ConnectionState::Online, None) => BatteryStatus::Unreadable,
                    (ConnectionState::Sleeping, _) => BatteryStatus::Sleeping,
                    (ConnectionState::Disconnected, _) => BatteryStatus::Disconnected,
                };
                BatteryDevice {
                    id: self.stable_id.child(p.device_key).to_string(),
                    name: p.name.to_owned(),
                    kind: p.kind,
                    connection: ConnectionKind::Wireless24,
                    status,
                    percent: p.battery_pct,
                    charging: p.charging,
                    read_at_s: p.read_at_s,
                    low_threshold_pct: 20,
                }
            })
            .collect();
        CapabilitySnapshot {
            batteries,
            ..Default::default()
        }
    }

    fn children(&self) -> Vec<LogicalDevice> {
        let sim = self.sim.lock().unwrap();
        sim.paired
            .iter()
            .filter(|p| p.connection != ConnectionState::Disconnected)
            .map(|p| {
                let is_mouse = p.kind == BatteryKind::Mouse;
                let (extras, controls) = if is_mouse {
                    let dpi_key = SettingKey::new("dpi");
                    (
                        vec![Extra::range(
                            dpi_key.clone(),
                            "dpi",
                            100,
                            42000,
                            50,
                            Some("DPI"),
                            false,
                        )],
                        vec![Control {
                            id: ControlId::Setting(dpi_key),
                            value: ControlValue::Int(p.dpi),
                        }],
                    )
                } else {
                    (Vec::new(), Vec::new())
                };
                LogicalDevice {
                    stable_id: self.stable_id.child(p.device_key),
                    stable: true,
                    name: p.name.to_owned(),
                    model: Some(p.model.to_owned()),
                    capabilities: p.capabilities,
                    connection: p.connection,
                    extras,
                    controls,
                }
            })
            .collect()
    }

    fn wake(&self) -> Option<Duration> {
        Some(Duration::from_millis(25))
    }

    fn tick(&mut self) -> Result<(), String> {
        // Proper 65-byte buffer matching `input_report_len` (Neon B-4).
        let mut buf = [0u8; 65];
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
                    .send(
                        HidReportKind::Output,
                        &[0x00, 0xB1, b],
                        Duration::from_millis(20),
                    )
                    .map_err(String::from)?;
                self.brightness = b;
                Ok(())
            }
            _ => Err("unsupported receiver control".into()),
        }
    }

    fn set_target(
        &mut self,
        target: &DeviceId,
        control: ControlId,
        value: ControlValue,
    ) -> Result<(), String> {
        if target == &self.id() {
            return self.set(control, value);
        }
        let DeviceId::Id(child_id) = target else {
            return Err("unknown target device".into());
        };
        let mouse_id = self.stable_id.child("pid-1b1a");
        if child_id == &mouse_id
            && let (ControlId::Setting(key), ControlValue::Int(dpi)) = (&control, &value)
            && key.as_str() == "dpi"
        {
            self.hid
                .send(
                    HidReportKind::Output,
                    &[0x00, 0xB1, (*dpi / 200).min(255) as u8],
                    Duration::from_millis(20),
                )
                .map_err(String::from)?;
            self.sim.lock().unwrap().paired[1].dpi = *dpi;
            return Ok(());
        }
        Err("unsupported child control".into())
    }

    fn reapply(&mut self) -> Result<(), String> {
        self.sim.lock().unwrap().reapply_count += 1;
        self.hid
            .send(
                HidReportKind::Output,
                &[0x00, 0xB1, self.brightness],
                Duration::from_millis(20),
            )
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
    fn receiver_hosts_paired_children_routes_settings_handles_sleep_hotplug_and_hang() {
        let bus = FakeHid::default();
        let cols = sample_collections(Some("OMNI01"));
        bus.add(cols[0].clone());
        let hid_state = bus.add(cols[1].clone());
        let sim = ReceiverSim::with_keyboard_and_mouse();
        let open_count = Arc::new(AtomicU32::new(0));

        let mut reg = Registry::new();
        reg.register(FakeReceiver::driver_entry(
            bus.clone(),
            sim.clone(),
            open_count.clone(),
        ));
        let devices = Devices::with_registry(false, |_| Ok(()), vec![], Vec::new, Arc::new(reg));

        let recv_id = cols[1].stable_id();
        let mouse_id = recv_id.child("pid-1b1a");
        assert_eq!(recv_id.as_str(), "hid:0b05:1ace:omni01");
        assert_eq!(mouse_id.as_str(), "hid:0b05:1ace:omni01#pid-1b1a");

        // Arrival with 2 sibling collections spawns EXACTLY ONE Host (Neon B-6 / Opus N1).
        assert!(devices.submit_hid_snapshot(cols.clone()));
        wait("receiver and both paired children in snapshot", || {
            devices.snapshot().len() == 4 && devices.batteries().len() == 2
        });
        assert_eq!(open_count.load(Ordering::SeqCst), 1);

        // Mouse child appears with `parent: Some(receiver_id)` and accepts validated `ControlId::Setting("dpi")`.
        let mouse_dev = devices
            .snapshot()
            .into_iter()
            .find(|d| d.id == DeviceId::Id(mouse_id.clone()))
            .unwrap();
        assert_eq!(mouse_dev.parent, Some(DeviceId::Id(recv_id.clone())));
        assert!(mouse_dev.stable);
        assert!(devices.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Id(mouse_id.clone()),
            control: ControlId::Setting(SettingKey::new("dpi")),
            value: ControlValue::Int(3200),
        }));
        wait("mouse DPI updated", || {
            sim.lock().unwrap().paired[1].dpi == 3200
        });

        // Out-of-range DPI is refused by `safety::guard_setting_command` before reaching driver.
        assert!(devices.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Id(mouse_id.clone()),
            control: ControlId::Setting(SettingKey::new("dpi")),
            value: ControlValue::Int(50),
        }));
        wait("out-of-range DPI refused", || {
            devices
                .snapshot()
                .iter()
                .find(|d| d.id == DeviceId::Id(mouse_id.clone()))
                .is_some_and(|d| d.error.as_deref().is_some_and(|e| e.contains("100")))
        });
        assert_eq!(sim.lock().unwrap().paired[1].dpi, 3200);

        // Reconciling again while plugged must NOT re-open or duplicate the Host (Neon S-5 / mutation M5).
        assert!(devices.submit_hid_snapshot(cols.clone()));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(open_count.load(Ordering::SeqCst), 1);

        // Mouse goes to sleep: battery keeps last-known percent with status Sleeping.
        sim.lock().unwrap().paired[1].connection = ConnectionState::Sleeping;
        wait("mouse sleeping", || {
            devices
                .batteries()
                .iter()
                .any(|b| b.id == mouse_id.as_str() && b.status == BatteryStatus::Sleeping)
        });
        assert_eq!(
            devices
                .batteries()
                .into_iter()
                .find(|b| b.id == mouse_id.as_str())
                .unwrap()
                .percent,
            Some(54)
        );

        // Mouse unpairs: disappears from snapshot children, battery becomes Disconnected.
        {
            let mut s = sim.lock().unwrap();
            s.paired[1].connection = ConnectionState::Disconnected;
            s.paired[1].battery_pct = None;
            s.paired[1].read_at_s = None;
        }
        wait("mouse unpaired", || {
            devices.snapshot().len() == 3
                && devices
                    .batteries()
                    .iter()
                    .any(|b| b.id == mouse_id.as_str() && b.status == BatteryStatus::Disconnected)
        });

        // Unplug receiver: Host stops and vanishes from snapshot.
        bus.remove(RECEIVER_PATH_COL1);
        bus.remove(RECEIVER_PATH_COL2);
        assert!(devices.submit_hid_snapshot(vec![]));
        wait("receiver removed", || devices.snapshot().len() == 1);

        // Replug receiver: spawns again cleanly with same StableId (`open_count == 2`).
        bus.add(cols[0].clone());
        let hid_state_2 = bus.add(cols[1].clone());
        sim.lock().unwrap().paired[1].connection = ConnectionState::Online;
        sim.lock().unwrap().paired[1].battery_pct = Some(60);
        sim.lock().unwrap().paired[1].read_at_s = Some(1_766_660_100);
        assert!(devices.submit_hid_snapshot(cols));
        wait("receiver replugged", || devices.snapshot().len() == 4);
        assert_eq!(open_count.load(Ordering::SeqCst), 2);

        // Resume triggers reapply over the padded 65-byte HID write path.
        devices.resume();
        wait("reapplied after resume", || {
            hid_state_2
                .lock()
                .unwrap()
                .writes
                .iter()
                .any(|w| w.len() == 65 && w[..2] == [0x00, 0xB1])
        });
        assert!(
            hid_state
                .lock()
                .unwrap()
                .writes
                .iter()
                .all(|w| w.len() == 65)
        );

        // Hung receiver does not block Core commands.
        sim.lock().unwrap().hang.store(true, Ordering::SeqCst);
        assert!(devices.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Id(recv_id.clone()),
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
                .snapshot()
                .iter()
                .find(|d| d.id == DeviceId::Id(recv_id.clone()))
                .is_some_and(|d| d.status == DeviceStatus::Ok)
        });
        devices.shutdown();
    }
}
