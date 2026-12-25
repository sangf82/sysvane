//! Everything the UI can change goes through here: one owner thread applies commands and hotplug
//! reconciliations one at a time, so the command pipe and OS device watcher never race or touch hardware
//! concurrently. Results show in the next snapshot (`snapshot()`); there is no reply.

use crate::modules::hid::HidDeviceInfo;
use crate::modules::registry::Registry;
use crate::modules::{Host, battery};
use std::collections::{BTreeMap, BTreeSet};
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

enum Msg {
    Command(Command),
    ReconcileHid(Vec<HidDeviceInfo>),
}

/// Shared state held by the owner thread without holding `tx`, so dropping `Devices` closes the channel
/// and ends the owner thread cleanly (fixes the `Arc` cycle — Neon N-1).
struct Inner {
    autostart: AtomicBool,
    low_battery_pct: AtomicU8,
    battery_cfg_path: Option<PathBuf>,
    error: Mutex<Option<String>>,
    register: fn(bool) -> Result<(), String>,
    modules: Mutex<Vec<Host>>,
    /// Hotplug hosts keyed strictly by `HidDeviceInfo::physical_key()`, never by driver-reported `stable_id()` (Opus N2).
    hotplug_keys: Mutex<BTreeMap<String, Vec<Host>>>,
    /// Keys whose previous `Host::stop` timed out; refused from respawning until `exited` turns true (Opus N1 / Neon S-4).
    stuck_keys: Mutex<BTreeMap<String, Vec<Arc<AtomicBool>>>>,
    registry: Arc<Registry>,
    /// Detects monitors again, for `ControlId::Scan`.
    scan: fn() -> Vec<Host>,
}

pub struct Devices {
    inner: Arc<Inner>,
    tx: SyncSender<Msg>,
}

impl Devices {
    /// Starts the owner thread. `initial` is what the scheduled task holds now. `scan` lists the monitors;
    /// it runs once here and again on every `ControlId::Scan`.
    pub fn start(
        initial: bool,
        mut modules: Vec<Host>,
        scan: fn() -> Vec<Host>,
        registry: Arc<Registry>,
    ) -> Arc<Self> {
        let mut all = scan();
        all.append(&mut modules);
        Self::with_battery_path(
            initial,
            crate::system::install::register,
            all,
            scan,
            Some(battery::config_path()),
            registry,
        )
    }

    #[cfg(test)]
    pub(crate) fn with(
        initial: bool,
        register: fn(bool) -> Result<(), String>,
        modules: Vec<Host>,
        scan: fn() -> Vec<Host>,
    ) -> Arc<Self> {
        Self::with_battery_path(
            initial,
            register,
            modules,
            scan,
            None,
            Arc::new(Registry::new()),
        )
    }

    #[cfg(test)]
    pub(crate) fn with_registry(
        initial: bool,
        register: fn(bool) -> Result<(), String>,
        modules: Vec<Host>,
        scan: fn() -> Vec<Host>,
        registry: Arc<Registry>,
    ) -> Arc<Self> {
        Self::with_battery_path(initial, register, modules, scan, None, registry)
    }

    fn with_battery_path(
        initial: bool,
        register: fn(bool) -> Result<(), String>,
        modules: Vec<Host>,
        scan: fn() -> Vec<Host>,
        battery_cfg_path: Option<PathBuf>,
        registry: Arc<Registry>,
    ) -> Arc<Self> {
        let initial_low = battery_cfg_path.as_deref().map_or(
            battery::DEFAULT_LOW_THRESHOLD_PCT,
            battery::load_low_threshold,
        );
        let (tx, rx) = sync_channel(QUEUE);
        let inner = Arc::new(Inner {
            autostart: AtomicBool::new(initial),
            low_battery_pct: AtomicU8::new(initial_low),
            battery_cfg_path,
            error: Mutex::new(None),
            register,
            modules: Mutex::new(modules),
            hotplug_keys: Mutex::new(BTreeMap::new()),
            stuck_keys: Mutex::new(BTreeMap::new()),
            registry,
            scan,
        });
        let worker = inner.clone();
        std::thread::spawn(move || worker.run(rx));
        Arc::new(Self { inner, tx })
    }

    /// Called from the pipe thread: checks the protocol and queues. Never blocks.
    pub fn submit(&self, command: Command) -> bool {
        if command.protocol != PROTOCOL {
            crate::system::log::error(&format!("command refused: protocol {}", command.protocol));
            return false;
        }
        self.tx.try_send(Msg::Command(command)).is_ok()
    }

    /// Called from startup scan or the debounced OS hotplug watcher: queues reconciliation on the
    /// owner thread, serialized with `ControlId::Scan` (Opus N1 / Neon S-3). Never blocks.
    pub fn submit_hid_snapshot(&self, infos: Vec<HidDeviceInfo>) -> bool {
        self.tx.try_send(Msg::ReconcileHid(infos)).is_ok()
    }

    /// The tray menu calls this directly; the command pipe reaches it through `apply`.
    pub fn set_autostart(&self, on: bool) -> Result<(), String> {
        self.inner.set_autostart(on)
    }

    /// Stops every module (fixed and hotplug), so their `Drop` runs before the core exits.
    pub fn shutdown(&self) {
        let mut all = {
            let mut m = self.inner.modules.lock().unwrap();
            std::mem::take(&mut *m)
        };
        let hotplug: Vec<Host> = {
            let mut hp = self.inner.hotplug_keys.lock().unwrap();
            std::mem::take(&mut *hp).into_values().flatten().collect()
        };
        all.extend(hotplug);
        let _stuck = stop_all(all);
    }

    pub fn low_battery_pct(&self) -> u8 {
        self.inner.low_battery_pct.load(Ordering::Relaxed)
    }

    pub fn batteries(&self) -> Vec<BatteryDevice> {
        let threshold = self.low_battery_pct();
        let mut out = Vec::new();
        for m in self.inner.modules.lock().unwrap().iter() {
            out.extend(m.batteries());
        }
        for hosts in self.inner.hotplug_keys.lock().unwrap().values() {
            for m in hosts {
                out.extend(m.batteries());
            }
        }
        out.into_iter()
            .map(|mut b| {
                b.low_threshold_pct = threshold;
                b
            })
            .collect()
    }

    pub fn autostart(&self) -> bool {
        self.inner.autostart.load(Ordering::Relaxed)
    }

    /// After sleep or a device change: every active host writes its saved state again.
    pub fn resume(&self) {
        for m in self.inner.modules.lock().unwrap().iter() {
            if !m.reapply() {
                crate::system::log::error(&format!("re-apply dropped: {:?} is busy", m.id()));
            }
        }
        for hosts in self.inner.hotplug_keys.lock().unwrap().values() {
            for m in hosts {
                if !m.reapply() {
                    crate::system::log::error(&format!("re-apply dropped: {:?} is busy", m.id()));
                }
            }
        }
    }

    pub fn snapshot(&self) -> Vec<Device> {
        let error = self.inner.error.lock().unwrap().clone();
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
            stable: true,
            parent: None,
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
        let mut out = vec![core];
        for m in self.inner.modules.lock().unwrap().iter() {
            out.extend(m.devices());
        }
        for hosts in self.inner.hotplug_keys.lock().unwrap().values() {
            for m in hosts {
                out.extend(m.devices());
            }
        }
        out
    }
}

impl Inner {
    fn run(&self, rx: Receiver<Msg>) {
        while let Ok(msg) = rx.recv() {
            match msg {
                Msg::Command(cmd) => self.apply(cmd),
                Msg::ReconcileHid(infos) => self.reconcile_hid(&infos),
            }
        }
    }

    fn apply(&self, command: Command) {
        // Fan writes are refused right here (even for `DeviceId::Core` or missing targets).
        // Per-device `ControlId::Setting` validation runs inside `Host` against the exact target's `extras`.
        if matches!(command.device, DeviceId::Fan(_))
            || matches!(
                command.control,
                ControlId::FanMode | ControlId::FanCurve | ControlId::FanSpeed(_)
            )
        {
            let msg =
                crate::modules::fan::reject_write(command.control, &command.value).unwrap_err();
            crate::system::log::error(&format!("command failed: {msg}"));
            *self.error.lock().unwrap() = Some(msg);
            return;
        }
        if command.device != DeviceId::Core {
            // Route to whichever host owns the target (parent or paired logical child).
            let sent = self
                .modules
                .lock()
                .unwrap()
                .iter()
                .find(|m| m.owns(&command.device))
                .is_some_and(|m| {
                    m.set_target(
                        command.device.clone(),
                        command.control.clone(),
                        command.value.clone(),
                    )
                })
                || self
                    .hotplug_keys
                    .lock()
                    .unwrap()
                    .values()
                    .flatten()
                    .find(|m| m.owns(&command.device))
                    .is_some_and(|m| {
                        m.set_target(
                            command.device.clone(),
                            command.control.clone(),
                            command.value.clone(),
                        )
                    });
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

    fn set_autostart(&self, on: bool) -> Result<(), String> {
        (self.register)(on)?;
        self.autostart.store(on, Ordering::Relaxed);
        Ok(())
    }

    fn set_low_battery_pct(&self, pct: i64) -> Result<(), String> {
        let valid = battery::valid_low_threshold(pct)?;
        if let Some(path) = &self.battery_cfg_path {
            battery::save_low_threshold(path, valid)?;
        }
        self.low_battery_pct.store(valid, Ordering::Relaxed);
        Ok(())
    }

    /// Replaces every monitor with what `scan` finds now. The old monitor threads are stopped first, so a
    /// monitor never has two owners and a display-mode trial is reverted before the new module reads the mode.
    fn rescan(&self) {
        let old = self.take(|id| matches!(id, DeviceId::Monitor(_)));
        let _stuck = stop_all(old);
        let mut found = (self.scan)();
        crate::system::log::info(&format!("scan: {} monitor(s)", found.len()));
        let mut modules = self.modules.lock().unwrap();
        found.append(&mut modules);
        *modules = found;
    }

    fn take(&self, which: impl Fn(&DeviceId) -> bool) -> Vec<Host> {
        let mut modules = self.modules.lock().unwrap();
        let (taken, kept) = std::mem::take(&mut *modules)
            .into_iter()
            .partition(|m| which(m.id()));
        *modules = kept;
        taken
    }

    /// Reconciles grouped HID collections strictly on the owner thread:
    /// - Groups sibling collections (`col01`, `col02`, `mi_XX`) by `physical_key()` so one physical
    ///   device spawns at most ONE `Host`.
    /// - Tracks hosts by `probe_key`, never by driver-reported `stable_id()` (Opus N2).
    /// - Retains stuck threads in `stuck_keys` and refuses to respawn that key until the old thread exits (Opus N1).
    /// - Never holds any mutex across `registry.spawn_for_group(...)` (Neon S-3).
    fn reconcile_hid(&self, infos: &[HidDeviceInfo]) {
        if self.registry.is_empty() {
            return;
        }
        // Group all HID collections of each physical device together.
        let mut groups: BTreeMap<String, Vec<HidDeviceInfo>> = BTreeMap::new();
        for info in infos {
            groups
                .entry(info.physical_key())
                .or_default()
                .push(info.clone());
        }
        let present_keys: BTreeSet<String> = groups.keys().cloned().collect();

        // 1. Stop hosts for physical keys that disappeared.
        let removed: Vec<(String, Vec<Host>)> = {
            let mut active = self.hotplug_keys.lock().unwrap();
            let gone_keys: Vec<String> = active
                .keys()
                .filter(|k| !present_keys.contains(*k))
                .cloned()
                .collect();
            gone_keys
                .into_iter()
                .filter_map(|k| active.remove(&k).map(|hosts| (k, hosts)))
                .collect()
        };
        for (key, hosts) in removed {
            let stuck = stop_all(hosts);
            if !stuck.is_empty() {
                crate::system::log::error(&format!(
                    "hotplug {key}: {} thread(s) still stuck; refusing respawn until exited",
                    stuck.len()
                ));
                self.stuck_keys.lock().unwrap().insert(key, stuck);
            }
        }

        // 2. Prune stuck entries whose threads have finally exited.
        {
            let mut stuck = self.stuck_keys.lock().unwrap();
            stuck.retain(|_, flags| {
                flags.retain(|f| !f.load(Ordering::Acquire));
                !flags.is_empty()
            });
        }

        // 3. Determine newly arrived keys (skipping already-active and still-stuck keys).
        let to_spawn: Vec<(String, Vec<HidDeviceInfo>)> = {
            let active = self.hotplug_keys.lock().unwrap();
            let stuck = self.stuck_keys.lock().unwrap();
            groups
                .into_iter()
                .filter(|(k, _)| !active.contains_key(k) && !stuck.contains_key(k))
                .collect()
        };

        // 4. Spawn WITHOUT holding any lock (Neon S-3).
        for (key, collections) in to_spawn {
            let spawned = self.registry.spawn_for_group(&collections);
            if !spawned.is_empty() {
                self.hotplug_keys.lock().unwrap().insert(key, spawned);
            }
        }
    }
}

/// Stops hosts side by side, each with the watchdog's time. Returns `exited` flags for any threads
/// that did not finish inside `DEADLINE`, so hotplug refuses to spawn duplicate owners until they exit.
fn stop_all(hosts: Vec<Host>) -> Vec<Arc<AtomicBool>> {
    let results: Vec<(DeviceId, Arc<AtomicBool>, bool)> = std::thread::scope(|s| {
        let waits: Vec<_> = hosts
            .into_iter()
            .map(|h| {
                let id = h.id().clone();
                let exited = h.exited_flag();
                s.spawn(move || (id, exited, h.stop(crate::modules::DEADLINE)))
            })
            .collect();
        waits.into_iter().map(|w| w.join().unwrap()).collect()
    });
    let mut stuck = Vec::new();
    for (id, exited, ok) in results {
        if !ok {
            crate::system::log::error(&format!("{id:?} did not stop; left behind"));
            stuck.push(exited);
        }
    }
    stuck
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
    use crate::modules::device::{CapabilityKind, StableId};
    use crate::modules::registry::{DeviceSpec, DriverEntry, MatchRule};
    use crate::modules::tests::{Probe, wait};
    use std::sync::atomic::AtomicU32;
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
        d.shutdown();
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
                    batteries: battery::sample_batteries(battery::DEFAULT_LOW_THRESHOLD_PCT),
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
        d.shutdown();
    }

    #[test]
    fn battery_threshold_persists_across_restart_and_ignores_corrupt_file() {
        let dir = std::env::temp_dir().join(format!("sysvane-bat-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("battery.toml");
        let d = Devices::with_battery_path(
            false,
            |_| Ok(()),
            vec![],
            Vec::new,
            Some(path.clone()),
            Arc::new(Registry::new()),
        );
        assert_eq!(d.low_battery_pct(), battery::DEFAULT_LOW_THRESHOLD_PCT);
        assert!(d.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Core,
            control: ControlId::BatteryLowThreshold,
            value: ControlValue::Int(35),
        }));
        wait("threshold saved", || d.low_battery_pct() == 35);
        drop(d);
        let d2 = Devices::with_battery_path(
            false,
            |_| Ok(()),
            vec![],
            Vec::new,
            Some(path.clone()),
            Arc::new(Registry::new()),
        );
        assert_eq!(d2.low_battery_pct(), 35);
        std::fs::write(&path, "low_threshold_pct = 99").unwrap();
        let d3 = Devices::with_battery_path(
            false,
            |_| Ok(()),
            vec![],
            Vec::new,
            Some(path.clone()),
            Arc::new(Registry::new()),
        );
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
        d.shutdown();
    }

    #[test]
    fn hotplug_groups_sibling_collections_and_tracks_by_probe_key() {
        const SPECS: &[DeviceSpec] = &[DeviceSpec {
            id: "test-omni",
            vendor: "ASUS",
            model: "Test Omni",
            match_rule: MatchRule::Hid {
                vid: 0x0B05,
                pid: 0x1ACE,
                usage_page: Some(0xFF00),
                usage: None,
                interface: Some(2),
            },
            capabilities: &[CapabilityKind::Keyboard],
        }];

        struct MismatchIdDriver {
            seen_collections: usize,
        }
        impl crate::modules::DeviceDriver for MismatchIdDriver {
            fn id(&self) -> DeviceId {
                DeviceId::Id(StableId::new("hid:0b05:1ace"))
            }
            // Deliberately differs from `Probe::stable_id` to verify Opus N2 (tracking by probe key).
            fn stable_id(&self) -> StableId {
                StableId::new("driver-custom-id-without-serial")
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[CapabilityKind::Keyboard]
            }
            fn name(&self) -> String {
                format!("cols={}", self.seen_collections)
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn set(&mut self, _: ControlId, _: ControlValue) -> Result<(), String> {
                Ok(())
            }
            fn reapply(&mut self) -> Result<(), String> {
                Ok(())
            }
        }

        let spawns = Arc::new(AtomicU32::new(0));
        let spawns_c = spawns.clone();
        let mut reg = Registry::new();
        reg.register(DriverEntry::new("omni", SPECS, move |collections, spec| {
            assert_eq!(spec.id, "test-omni");
            spawns_c.fetch_add(1, Ordering::SeqCst);
            vec![Host::spawn(MismatchIdDriver {
                seen_collections: collections.len(),
            })]
        }));
        let d = Devices::with_registry(false, |_| Ok(()), vec![], Vec::new, Arc::new(reg));

        let col1 = HidDeviceInfo {
            path: r"\\?\hid#vid_0b05&pid_1ace&mi_02&col01#7&abc&0&0000#{g}".into(),
            vid: 0x0B05,
            pid: 0x1ACE,
            usage_page: 0xFF00,
            interface: Some(2),
            serial: Some("OMNI99".into()),
            ..Default::default()
        };
        let col2 = HidDeviceInfo {
            path: r"\\?\hid#vid_0b05&pid_1ace&mi_02&col02#7&abc&0&0001#{g}".into(),
            usage_page: 0xFF00,
            ..col1.clone()
        };

        // Two matching collections in one batch must spawn EXACTLY ONE host (Neon B-6 / Opus N1).
        d.inner.reconcile_hid(&[col1.clone(), col2.clone()]);
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        wait("driver sees both collections", || {
            d.snapshot().iter().any(|dev| dev.name == "cols=2")
        });

        // Reconciling again must NOT restart the host even though driver `stable_id` != probe key (Opus N2).
        d.inner.reconcile_hid(&[col1, col2]);
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        d.shutdown();
    }

    #[test]
    fn hotplug_refuses_respawn_while_stuck_thread_is_still_alive() {
        const SPECS: &[DeviceSpec] = &[DeviceSpec {
            id: "stuck-hid",
            vendor: "Test",
            model: "Stuck",
            match_rule: MatchRule::Hid {
                vid: 0x1234,
                pid: 0x5678,
                usage_page: None,
                usage: None,
                interface: None,
            },
            capabilities: &[],
        }];

        struct StuckDriver(Arc<AtomicBool>);
        impl crate::modules::DeviceDriver for StuckDriver {
            fn id(&self) -> DeviceId {
                DeviceId::Id(StableId::new("hid:1234:5678:s1"))
            }
            fn stable_id(&self) -> StableId {
                StableId::new("hid:1234:5678:s1")
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[]
            }
            fn start(&mut self) -> Result<(), String> {
                while self.0.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(())
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn set(&mut self, _: ControlId, _: ControlValue) -> Result<(), String> {
                Ok(())
            }
            fn reapply(&mut self) -> Result<(), String> {
                Ok(())
            }
        }

        let stuck = Arc::new(AtomicBool::new(true));
        let spawns = Arc::new(AtomicU32::new(0));
        let stuck_c = stuck.clone();
        let spawns_c = spawns.clone();
        let mut reg = Registry::new();
        reg.register(DriverEntry::new("stuck", SPECS, move |_, _| {
            spawns_c.fetch_add(1, Ordering::SeqCst);
            vec![Host::with_deadline(
                StuckDriver(stuck_c.clone()),
                Duration::from_millis(30),
            )]
        }));

        // Override deadline via inner test directly: insert a short-deadline host manually.
        let d = Devices::with_registry(false, |_| Ok(()), vec![], Vec::new, Arc::new(reg));
        let info = HidDeviceInfo {
            path: r"\\?\hid#vid_1234&pid_5678#7&1&0&0000#{g}".into(),
            vid: 0x1234,
            pid: 0x5678,
            serial: Some("S1".into()),
            ..Default::default()
        };
        let key = info.physical_key();
        let h = Host::with_deadline(StuckDriver(stuck.clone()), Duration::from_millis(30));
        let exited = h.exited_flag();
        d.inner
            .hotplug_keys
            .lock()
            .unwrap()
            .insert(key.clone(), vec![h]);
        // Simulate unplug where stop timed out: move into `stuck_keys`.
        let old = d.inner.hotplug_keys.lock().unwrap().remove(&key).unwrap();
        let old_h = old.into_iter().next().unwrap();
        assert!(!old_h.stop(Duration::from_millis(30)));
        d.inner
            .stuck_keys
            .lock()
            .unwrap()
            .insert(key.clone(), vec![exited.clone()]);

        // Replug while stuck thread is alive MUST NOT spawn a second owner (Opus N1.1 / Neon S-4.2).
        d.inner.reconcile_hid(std::slice::from_ref(&info));
        assert_eq!(spawns.load(Ordering::SeqCst), 0);

        // Once the old thread exits, replug is allowed again.
        stuck.store(false, Ordering::SeqCst);
        wait("stuck thread exits", || exited.load(Ordering::Acquire));
        d.inner.reconcile_hid(std::slice::from_ref(&info));
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        d.shutdown();
    }
}
