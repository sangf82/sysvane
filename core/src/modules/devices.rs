//! Everything the UI can change goes through here: one owner thread applies commands one at a time, so
//! the command pipe never touches a device and two commands never run together. The result shows in the
//! next snapshot (`snapshot()`); there is no reply.

use crate::modules::device::{CapabilityKind, LogicalDevice, StableId};
use crate::modules::registry::{Probe, Registry};
use crate::modules::{Host, battery, safety};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use sysvane_wire::{
    BatteryDevice, Command, Control, ControlId, ControlValue, Device, DeviceId, DeviceStatus,
    PROTOCOL,
};

/// A client that floods the pipe loses its commands instead of growing a queue.
const QUEUE: usize = 16;

pub struct Devices {
    autostart: AtomicBool,
    low_battery_pct: AtomicU8,
    battery_cfg_path: Option<PathBuf>,
    error: Mutex<Option<String>>,
    register: fn(bool) -> Result<(), String>,
    modules: Mutex<Vec<Host>>,
    /// Stable IDs of hosts managed by hotplug reconciliation (arrival/removal via `Registry`).
    #[allow(dead_code)] // shortcut: used by tests until OS WM_DEVICECHANGE listener is wired.
    hotplug_ids: Mutex<BTreeSet<StableId>>,
    registry: Mutex<Registry>,
    /// Detects monitors again, for `ControlId::Scan`.
    scan: fn() -> Vec<Host>,
    tx: SyncSender<Command>,
}

impl Devices {
    /// Starts the owner thread. `initial` is what the scheduled task holds now. `scan` lists the monitors;
    /// it runs once here and again on every `ControlId::Scan`.
    pub fn start(initial: bool, mut modules: Vec<Host>, scan: fn() -> Vec<Host>) -> Arc<Self> {
        let mut all = scan();
        all.append(&mut modules);
        Self::with_battery_path(
            initial,
            crate::system::install::register,
            all,
            scan,
            Some(battery::config_path()),
        )
    }

    #[cfg(test)]
    pub(crate) fn with(
        initial: bool,
        register: fn(bool) -> Result<(), String>,
        modules: Vec<Host>,
        scan: fn() -> Vec<Host>,
    ) -> Arc<Self> {
        Self::with_battery_path(initial, register, modules, scan, None)
    }

    fn with_battery_path(
        initial: bool,
        register: fn(bool) -> Result<(), String>,
        modules: Vec<Host>,
        scan: fn() -> Vec<Host>,
        battery_cfg_path: Option<PathBuf>,
    ) -> Arc<Self> {
        let initial_low = battery_cfg_path.as_deref().map_or(
            battery::DEFAULT_LOW_THRESHOLD_PCT,
            battery::load_low_threshold,
        );
        let (tx, rx) = sync_channel(QUEUE);
        let devices = Arc::new(Self {
            autostart: AtomicBool::new(initial),
            low_battery_pct: AtomicU8::new(initial_low),
            battery_cfg_path,
            error: Mutex::new(None),
            register,
            modules: Mutex::new(modules),
            hotplug_ids: Mutex::new(BTreeSet::new()),
            registry: Mutex::new(Registry::new()),
            scan,
            tx,
        });
        let owner = devices.clone();
        std::thread::spawn(move || owner.run(rx));
        devices
    }

    /// Registers compiled-in drivers used for matching and hotplug reconciliation.
    pub fn set_registry(&self, registry: Registry) {
        *self.registry.lock().unwrap() = registry;
    }

    /// Reconciles currently present dynamic probes against running hotplug-managed hosts:
    /// - Hosts whose `StableId` disappeared are stopped and removed.
    /// - Already-running hosts matching a present `StableId` stay untouched (no reconnect flicker).
    /// - Newly arrived probes matching a hotplug-enabled driver in `Registry` are spawned.
    #[allow(dead_code)] // shortcut: used by tests until OS WM_DEVICECHANGE listener is wired.
    pub fn reconcile_hotplug(&self, present: &[Probe]) {
        let present_ids: BTreeSet<StableId> = present.iter().map(Probe::stable_id).collect();
        let removed_ids: BTreeSet<StableId> = {
            let mut managed = self.hotplug_ids.lock().unwrap();
            let removed: BTreeSet<StableId> = managed.difference(&present_ids).cloned().collect();
            for id in &removed {
                managed.remove(id);
            }
            removed
        };
        if !removed_ids.is_empty() {
            let stopped = {
                let mut modules = self.modules.lock().unwrap();
                let (taken, kept) = std::mem::take(&mut *modules)
                    .into_iter()
                    .partition(|m| removed_ids.contains(m.stable_id()));
                *modules = kept;
                taken
            };
            stop_all(stopped);
        }

        let active_ids: BTreeSet<StableId> = self
            .modules
            .lock()
            .unwrap()
            .iter()
            .map(|m| m.stable_id().clone())
            .collect();
        let spawned: Vec<Host> = {
            let registry = self.registry.lock().unwrap();
            present
                .iter()
                .filter(|p| !active_ids.contains(&p.stable_id()))
                .flat_map(|p| registry.spawn_for_probe(p))
                .collect()
        };
        if !spawned.is_empty() {
            let mut managed = self.hotplug_ids.lock().unwrap();
            let mut modules = self.modules.lock().unwrap();
            for host in spawned {
                managed.insert(host.stable_id().clone());
                modules.push(host);
            }
        }
    }

    /// Returns snapshot entries for devices declaring `cap` (shared services query by capability).
    #[allow(dead_code)] // shortcut: used by tests and upcoming shared services (RGB sync, battery center).
    pub fn by_capability(&self, cap: CapabilityKind) -> Vec<Device> {
        self.modules
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.has_capability(cap))
            .map(Host::device)
            .collect()
    }

    /// Lists all logical child devices reported across active hosts (e.g. paired peripherals on a receiver).
    #[allow(dead_code)] // shortcut: used by tests and upcoming receiver/paired-device views.
    pub fn logical_devices(&self) -> Vec<LogicalDevice> {
        self.modules
            .lock()
            .unwrap()
            .iter()
            .flat_map(Host::children)
            .collect()
    }

    /// Looks up a running host's device snapshot by its `StableId`.
    #[allow(dead_code)] // shortcut: used by tests and upcoming profile/scenario lookup.
    pub fn find_by_stable_id(&self, stable_id: &StableId) -> Option<Device> {
        self.modules
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.stable_id() == stable_id)
            .map(Host::device)
    }

    fn run(&self, rx: Receiver<Command>) {
        while let Ok(command) = rx.recv() {
            self.apply(command);
        }
    }

    /// Called from the pipe thread: checks the protocol and queues. Never blocks.
    pub fn submit(&self, command: Command) -> bool {
        if command.protocol != PROTOCOL {
            crate::system::log::error(&format!("command refused: protocol {}", command.protocol));
            return false;
        }
        self.tx.try_send(command).is_ok()
    }

    fn apply(&self, command: Command) {
        let caps = self
            .modules
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.id() == command.device)
            .map(Host::capabilities)
            .unwrap_or(&[]);
        if let Err(msg) =
            safety::guard_command(command.device, caps, command.control, &command.value)
        {
            crate::system::log::error(&format!("command failed: {msg}"));
            *self.error.lock().unwrap() = Some(msg);
            return;
        }
        if command.device != DeviceId::Core {
            // A module reports its own failure in its own device entry.
            let sent = self
                .modules
                .lock()
                .unwrap()
                .iter()
                .find(|m| m.id() == command.device)
                .is_some_and(|m| m.set(command.control, command.value));
            if !sent {
                crate::system::log::error(&format!(
                    "command dropped: {:?} is missing or busy",
                    command.device
                ));
            }
            return;
        }
        let result = match (command.device, command.control, command.value) {
            (DeviceId::Core, ControlId::Autostart, ControlValue::Bool(on)) => {
                self.set_autostart(on)
            }
            (DeviceId::Core, ControlId::Scan, ControlValue::Bool(true)) => {
                self.rescan();
                Ok(())
            }
            (DeviceId::Core, ControlId::BatteryLowThreshold, ControlValue::Int(pct)) => {
                self.set_low_battery_pct(pct)
            }
            _ => Err("that control does not take this value".to_owned()),
        };
        let error = result.err();
        if let Some(e) = &error {
            crate::system::log::error(&format!("command failed: {e}"));
        }
        *self.error.lock().unwrap() = error;
    }

    /// The tray menu calls this directly; the command pipe reaches it through `apply`.
    pub fn set_autostart(&self, on: bool) -> Result<(), String> {
        (self.register)(on)?;
        self.autostart.store(on, Ordering::Relaxed);
        Ok(())
    }

    /// Replaces every monitor with what `scan` finds now. The old monitor threads are stopped first, so a
    /// monitor never has two owners and a display-mode trial is reverted before the new module reads the
    /// mode; numbers follow the new order.
    fn rescan(&self) {
        let old = self.take(|id| matches!(id, DeviceId::Monitor(_)));
        stop_all(old);
        let mut found = (self.scan)();
        crate::system::log::info(&format!("scan: {} monitor(s)", found.len()));
        let mut modules = self.modules.lock().unwrap();
        found.append(&mut modules);
        *modules = found;
    }

    /// Stops every module, so their `Drop` runs (a display-mode trial is reverted) before the core exits.
    pub fn shutdown(&self) {
        stop_all(self.take(|_| true));
    }

    fn take(&self, which: impl Fn(DeviceId) -> bool) -> Vec<Host> {
        let mut modules = self.modules.lock().unwrap();
        let (taken, kept) = std::mem::take(&mut *modules)
            .into_iter()
            .partition(|m| which(m.id()));
        *modules = kept;
        taken
    }

    pub fn set_low_battery_pct(&self, pct: i64) -> Result<(), String> {
        let valid = battery::valid_low_threshold(pct)?;
        if let Some(path) = &self.battery_cfg_path {
            battery::save_low_threshold(path, valid)?;
        }
        self.low_battery_pct.store(valid, Ordering::Relaxed);
        Ok(())
    }

    pub fn low_battery_pct(&self) -> u8 {
        self.low_battery_pct.load(Ordering::Relaxed)
    }

    pub fn batteries(&self) -> Vec<BatteryDevice> {
        let threshold = self.low_battery_pct();
        self.modules
            .lock()
            .unwrap()
            .iter()
            .flat_map(Host::batteries)
            .map(|mut b| {
                b.low_threshold_pct = threshold;
                b
            })
            .collect()
    }

    pub fn autostart(&self) -> bool {
        self.autostart.load(Ordering::Relaxed)
    }

    /// After sleep or a device change: every module writes its saved state again.
    pub fn resume(&self) {
        for m in self.modules.lock().unwrap().iter() {
            if !m.reapply() {
                crate::system::log::error(&format!("re-apply dropped: {:?} is busy", m.id()));
            }
        }
    }

    pub fn snapshot(&self) -> Vec<Device> {
        let error = self.error.lock().unwrap().clone();
        let core = Device {
            id: DeviceId::Core,
            name: String::new(),
            model: None,
            profiles: Vec::new(),
            modes: Vec::new(),
            presets: Vec::new(),
            extras: Vec::new(),
            cards: Vec::new(),
            rgb_devices: Vec::new(),
            fans: Vec::new(),
            busy: false,
            status: if error.is_some() {
                DeviceStatus::Failed
            } else {
                DeviceStatus::Ok
            },
            error,
            controls: vec![
                Control {
                    id: ControlId::Autostart,
                    value: ControlValue::Bool(self.autostart()),
                },
                Control {
                    id: ControlId::BatteryLowThreshold,
                    value: ControlValue::Int(self.low_battery_pct().into()),
                },
            ],
        };
        std::iter::once(core)
            .chain(self.modules.lock().unwrap().iter().map(Host::device))
            .collect()
    }
}

/// Stops the modules side by side, each with the watchdog's time; one that is hung is logged and left behind.
fn stop_all(hosts: Vec<Host>) {
    let ids: Vec<DeviceId> = hosts.iter().map(Host::id).collect();
    let stopped: Vec<bool> = std::thread::scope(|s| {
        let waits: Vec<_> = hosts
            .into_iter()
            .map(|h| s.spawn(move || h.stop(crate::modules::DEADLINE)))
            .collect();
        waits
            .into_iter()
            .map(|w| w.join().unwrap_or(false))
            .collect()
    });
    for (id, ok) in ids.into_iter().zip(stopped) {
        if !ok {
            crate::system::log::error(&format!("{id:?} did not stop; left behind"));
        }
    }
}

#[cfg(test)]
fn cmd(on: bool) -> Command {
    Command {
        protocol: PROTOCOL,
        device: DeviceId::Core,
        control: ControlId::Autostart,
        value: ControlValue::Bool(on),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::tests::{Probe, wait};
    use std::time::Duration;

    #[test]
    fn a_command_changes_the_control_and_shows_in_the_snapshot() {
        let d = Devices::with(false, |_| Ok(()), vec![], Vec::new);
        assert!(d.submit(cmd(true)));
        wait("autostart on", || d.autostart());
        assert_eq!(d.snapshot()[0].status, DeviceStatus::Ok);
    }

    #[test]
    fn a_failed_command_marks_the_device_failed_and_keeps_the_old_value() {
        let d = Devices::with(false, |_| Err("no rights".into()), vec![], Vec::new);
        assert!(d.submit(cmd(true)));
        wait("failure shown", || {
            d.snapshot()[0].status == DeviceStatus::Failed
        });
        assert!(!d.autostart());
        assert_eq!(d.snapshot()[0].error.as_deref(), Some("no rights"));
    }

    #[test]
    fn another_protocol_is_refused_and_a_flood_is_bounded() {
        let d = Devices::with(
            false,
            |_| {
                std::thread::sleep(Duration::from_millis(50));
                Ok(())
            },
            vec![],
            Vec::new,
        );
        let mut old = cmd(true);
        old.protocol = PROTOCOL - 1;
        assert!(!d.submit(old));
        let queued = (0..100).filter(|_| d.submit(cmd(true))).count();
        assert!(queued <= QUEUE + 1, "{queued} commands queued");
    }

    fn fake_cmd(level: i64) -> Command {
        Command {
            protocol: PROTOCOL,
            device: DeviceId::Fake,
            control: ControlId::Level,
            value: ControlValue::Int(level),
        }
    }

    #[test]
    fn a_hung_module_does_not_stop_the_core_and_resume_reaches_every_module() {
        let probe = Probe::default();
        let (hang, reapplied) = (probe.hang.clone(), probe.reapplied.clone());
        let d = Devices::with(false, |_| Ok(()), vec![Host::spawn(probe)], Vec::new);
        hang.store(true, Ordering::SeqCst);
        assert!(d.submit(fake_cmd(20)));
        assert!(d.submit(cmd(true)));
        wait("core command done while the module hangs", || d.autostart());
        hang.store(false, Ordering::SeqCst);
        wait("module answers again", || {
            d.snapshot()[1].controls[0].value == ControlValue::Int(20)
        });
        d.resume();
        wait("re-applied after resume", || {
            reapplied.load(Ordering::SeqCst) == 1
        });
    }

    #[test]
    fn battery_threshold_is_validated() {
        let d = Devices::with(false, |_| Ok(()), vec![], Vec::new);
        assert_eq!(d.low_battery_pct(), battery::DEFAULT_LOW_THRESHOLD_PCT);
        assert!(d.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Core,
            control: ControlId::BatteryLowThreshold,
            value: ControlValue::Int(15),
        }));
        wait("threshold updated", || d.low_battery_pct() == 15);
        for bad in [0, -1, 51, 100] {
            assert!(d.submit(Command {
                protocol: PROTOCOL,
                device: DeviceId::Core,
                control: ControlId::BatteryLowThreshold,
                value: ControlValue::Int(bad),
            }));
            wait("bad threshold refused", || {
                d.snapshot()[0].status == DeviceStatus::Failed
            });
            assert_eq!(d.low_battery_pct(), 15);
        }
    }

    #[test]
    fn battery_threshold_overrides_entries_returned_by_modules() {
        struct SampleBatteries;
        impl crate::modules::DeviceDriver for SampleBatteries {
            fn id(&self) -> DeviceId {
                DeviceId::Fake
            }
            fn stable_id(&self) -> StableId {
                StableId::new("fake:batteries")
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[CapabilityKind::Battery]
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn snapshot_caps(&self) -> crate::modules::device::CapabilitySnapshot {
                crate::modules::device::CapabilitySnapshot {
                    battery: Some(crate::modules::device::BatteryCaps {
                        devices: battery::sample_batteries(battery::DEFAULT_LOW_THRESHOLD_PCT),
                    }),
                    ..Default::default()
                }
            }
            fn set(&mut self, _: ControlId, _: ControlValue) -> Result<(), String> {
                Ok(())
            }
            fn reapply(&mut self) -> Result<(), String> {
                Ok(())
            }
        }
        let d = Devices::with(
            false,
            |_| Ok(()),
            vec![Host::spawn(SampleBatteries)],
            Vec::new,
        );
        wait("batteries populated", || !d.batteries().is_empty());
        assert!(d.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Core,
            control: ControlId::BatteryLowThreshold,
            value: ControlValue::Int(40),
        }));
        wait("threshold updated to 40", || d.low_battery_pct() == 40);
        assert!(
            d.batteries().iter().all(|b| b.low_threshold_pct == 40),
            "got: {:?}",
            d.batteries()
                .iter()
                .map(|b| b.low_threshold_pct)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn battery_threshold_persists_across_restart_and_ignores_corrupt_file() {
        let dir = std::env::temp_dir().join(format!("sysvane-bat-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("battery.toml");
        let d = Devices::with_battery_path(false, |_| Ok(()), vec![], Vec::new, Some(path.clone()));
        assert_eq!(d.low_battery_pct(), battery::DEFAULT_LOW_THRESHOLD_PCT);
        assert!(d.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Core,
            control: ControlId::BatteryLowThreshold,
            value: ControlValue::Int(35),
        }));
        wait("threshold saved", || d.low_battery_pct() == 35);
        drop(d);
        let d2 =
            Devices::with_battery_path(false, |_| Ok(()), vec![], Vec::new, Some(path.clone()));
        assert_eq!(d2.low_battery_pct(), 35);
        std::fs::write(&path, "low_threshold_pct = 99").unwrap();
        let d3 =
            Devices::with_battery_path(false, |_| Ok(()), vec![], Vec::new, Some(path.clone()));
        assert_eq!(d3.low_battery_pct(), battery::DEFAULT_LOW_THRESHOLD_PCT);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fan_writes_are_refused_before_reaching_any_module() {
        struct RecordingFan(Arc<AtomicBool>);
        impl crate::modules::DeviceDriver for RecordingFan {
            fn id(&self) -> DeviceId {
                DeviceId::Fan(0)
            }
            fn stable_id(&self) -> StableId {
                StableId::new("fan:recording:0")
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[CapabilityKind::Fan]
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn set(&mut self, _: ControlId, _: ControlValue) -> Result<(), String> {
                self.0.store(true, Ordering::SeqCst);
                Ok(())
            }
            fn reapply(&mut self) -> Result<(), String> {
                Ok(())
            }
        }
        let called = Arc::new(AtomicBool::new(false));
        let d = Devices::with(
            false,
            |_| Ok(()),
            vec![Host::spawn(RecordingFan(called.clone()))],
            Vec::new,
        );
        for (device, control, value) in [
            (
                DeviceId::Fan(0),
                ControlId::FanSpeed(0),
                ControlValue::Int(80),
            ),
            (
                DeviceId::Fan(0),
                ControlId::FanMode,
                ControlValue::Text("manual".into()),
            ),
            (
                DeviceId::Fan(0),
                ControlId::FanCurve,
                ControlValue::Text("[]".into()),
            ),
            (
                DeviceId::Fan(0),
                ControlId::Profile,
                ControlValue::Text("turbo".into()),
            ),
            (
                DeviceId::Core,
                ControlId::FanSpeed(0),
                ControlValue::Int(80),
            ),
        ] {
            assert!(d.submit(Command {
                protocol: PROTOCOL,
                device,
                control,
                value,
            }));
            wait("fan write refused", || {
                d.snapshot()[0]
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("read-only"))
            });
        }
        assert!(
            !called.load(Ordering::SeqCst),
            "fan module set() must never be called"
        );
    }
}
