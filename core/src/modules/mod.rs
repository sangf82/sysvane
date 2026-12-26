//! A device driver and the thread that hosts it. Every physical device (including a wireless receiver
//! carrying paired peripherals) runs on one thread, so one that hangs costs only itself: the core,
//! the pipe and the other devices keep going. The watchdog is the clock on the call in progress; a
//! device is reported failed while a call outlasts `DEADLINE`.

pub mod battery;
pub mod config;
pub mod device;
pub mod devices;
#[cfg(debug_assertions)]
pub mod fake;
#[cfg(test)]
pub mod fake_receiver;
pub mod fan;
pub mod hid;
pub mod lcd;
pub mod monitor;
pub mod registry;
pub mod rgb;
pub mod rog_omni;
pub mod safety;
pub mod steelseries;

use device::{CapabilityKind, CapabilitySnapshot, ConnectionState, LogicalDevice, StableId};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysvane_wire::{Control, ControlId, ControlValue, Device, DeviceId, DeviceStatus, Extra};

/// A call that takes longer than this marks the module failed.
pub(crate) const DEADLINE: Duration = Duration::from_secs(5);
/// Jobs waiting for a busy module. Beyond this they are dropped, so a hung module cannot grow a queue.
const QUEUE: usize = 4;

/// Marks `exited = true` even if the driver panics inside the worker thread (Opus 8).
struct ExitGuard(Arc<AtomicBool>);
impl Drop for ExitGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Driver interface for every device hosted by `Host`.
pub trait DeviceDriver: Send + 'static {
    /// Wire ID for IPC compatibility.
    fn id(&self) -> DeviceId;
    /// Identifier that stays stable across restarts and port/scan-order changes when possible.
    fn stable_id(&self) -> StableId;
    /// Explicit declaration of whether `stable_id()` is hardware-stable (no default — Opus 8).
    fn is_stable(&self) -> bool;
    /// Capabilities this driver declares (D-6). Safety gates inspect these.
    fn declared_capabilities(&self) -> &'static [CapabilityKind];
    /// Shown in the UI. Empty when the UI names the device itself.
    fn name(&self) -> String {
        String::new()
    }
    /// Optional hardware model name separate from `name` (such as "Levita Vision").
    fn model(&self) -> Option<String> {
        None
    }
    /// Current link/power state of the physical device.
    fn connection_state(&self) -> ConnectionState {
        ConnectionState::Online
    }
    /// First call on the module's own thread, under the watchdog: read the device here, not in `new`.
    fn start(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn controls(&self) -> Vec<Control>;
    /// Flat capability snapshot (profiles, modes, presets, extras, cards, lighting, fans, batteries).
    fn snapshot_caps(&self) -> CapabilitySnapshot {
        CapabilitySnapshot::default()
    }
    /// Logical child devices owned by this single driver thread (e.g. paired keyboard + mouse on one receiver).
    fn children(&self) -> Vec<LogicalDevice> {
        Vec::new()
    }
    /// True while asynchronous hardware work (such as a child process) is still in flight.
    fn busy(&self) -> bool {
        false
    }
    /// True when a quiet `tick` has recovered a healthy state and any latched transient error should clear.
    fn clear_error(&self) -> bool {
        false
    }
    /// How long until the module wants `tick` without a job, for work on a clock such as a revert.
    fn wake(&self) -> Option<Duration> {
        None
    }
    fn tick(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Validates `value` and writes it to the parent device. Capability safety gates run before this.
    fn set(&mut self, control: ControlId, value: ControlValue) -> Result<(), String>;
    /// Routes a command addressed to either this device or one of its paired `children()`.
    /// By default refuses any `target != self.id()` so child commands never fall back to the parent (Opus 1).
    fn set_target(
        &mut self,
        target: &DeviceId,
        control: ControlId,
        value: ControlValue,
    ) -> Result<(), String> {
        if target == &self.id() {
            self.set(control, value)
        } else {
            Err(format!("device does not handle commands for {target:?}"))
        }
    }
    /// After sleep or a device change: write the saved state to the device again.
    fn reapply(&mut self) -> Result<(), String>;
}

enum Job {
    Start,
    Set(DeviceId, ControlId, ControlValue),
    Reapply,
    /// Not queued: the module's `wake` ran out.
    Tick,
}

#[derive(Default)]
struct Shared {
    stable_id: Option<StableId>,
    stable: bool,
    name: String,
    model: Option<String>,
    connection: ConnectionState,
    controls: Vec<Control>,
    profiles: Vec<String>,
    modes: Vec<String>,
    presets: Vec<u16>,
    extras: Vec<Extra>,
    cards: Vec<sysvane_wire::LcdCard>,
    rgb_devices: Vec<sysvane_wire::RgbDevice>,
    fans: Vec<sysvane_wire::FanHeader>,
    batteries: Vec<sysvane_wire::BatteryDevice>,
    children: Vec<LogicalDevice>,
    /// Per-child errors so one child's command failure never marks siblings or receiver failed (Neon R-S1).
    child_errors: BTreeMap<StableId, String>,
    error: Option<String>,
    /// Start of the call in progress, if any.
    busy_since: Option<Instant>,
    /// The call in progress is a clock tick, which the UI never shows as work.
    quiet: bool,
    /// True when the module itself reports asynchronous work in flight (e.g. a running OpenRGB child).
    module_busy: bool,
}

pub struct Host {
    id: DeviceId,
    capabilities: &'static [CapabilityKind],
    deadline: Duration,
    shared: Arc<Mutex<Shared>>,
    /// Set by `Host::stop` so queued commands are discarded immediately instead of running on a removed device.
    stopping: Arc<AtomicBool>,
    /// Set via `ExitGuard` when the worker thread finishes (even on panic — Opus 8).
    exited: Arc<AtomicBool>,
    tx: SyncSender<Job>,
    thread: std::thread::JoinHandle<()>,
}

impl Host {
    /// Ends the module promptly, discarding queued jobs, and waits up to `wait` for its thread so the
    /// module's `Drop` (a display-mode revert) runs before returning.
    pub fn stop(self, wait: Duration) -> bool {
        let Self {
            stopping,
            tx,
            thread,
            ..
        } = self;
        stopping.store(true, Ordering::Release);
        drop(tx);
        let start = Instant::now();
        while !thread.is_finished() {
            if start.elapsed() > wait {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    pub fn spawn(module: impl DeviceDriver) -> Self {
        Self::with_deadline(module, DEADLINE)
    }

    fn with_deadline(mut module: impl DeviceDriver, deadline: Duration) -> Self {
        let id = module.id();
        let worker_id = id.clone();
        let initial_stable = module.stable_id();
        let initial_is_stable = module.is_stable();
        let capabilities = module.declared_capabilities();
        let shared = Arc::new(Mutex::new(Shared {
            stable_id: Some(initial_stable),
            stable: initial_is_stable,
            ..Default::default()
        }));
        let stopping = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));
        let (tx, rx) = sync_channel(QUEUE);
        tx.try_send(Job::Start)
            .expect("an empty queue takes the first job");
        let state = shared.clone();
        let stop_flag = stopping.clone();
        let exited_flag = exited.clone();
        let thread = std::thread::spawn(move || {
            let _exit_guard = ExitGuard(exited_flag);
            let mut last_battery_err: Option<String> = None;
            let mut last_rgb_err: Option<String> = None;
            loop {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let job = match module.wake() {
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    Some(wait) => rx.recv_timeout(wait),
                };
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let job = match job {
                    Ok(job) => job,
                    Err(RecvTimeoutError::Timeout) => Job::Tick,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                // The Fan page's lease repeats like a tick: it must not clear an error or show as busy.
                let tick = matches!(
                    job,
                    Job::Tick | Job::Set(DeviceId::Fan(_), ControlId::Preview, _)
                );
                let child_target: Option<StableId> = match &job {
                    Job::Set(target, _, _) if target != &worker_id => match target {
                        DeviceId::Id(cid) => Some(cid.clone()),
                        _ => None,
                    },
                    _ => None,
                };
                {
                    let mut s = state.lock().unwrap();
                    s.busy_since = Some(Instant::now());
                    s.quiet = tick;
                }
                let result = match job {
                    Job::Start => module.start(),
                    Job::Set(target, control, value) => {
                        let resolved = {
                            let s = state.lock().unwrap();
                            target_caps_and_extras(&worker_id, capabilities, &s, &target)
                        };
                        match resolved {
                            None => Err(format!("unknown or disconnected target {target:?}")),
                            Some((target_caps, target_extras)) => match safety::guard_command(
                                &target,
                                target_caps,
                                &target_extras,
                                &control,
                                &value,
                            ) {
                                Ok(()) => module.set_target(&target, control, value),
                                Err(e) => Err(e),
                            },
                        }
                    }
                    Job::Reapply => module.reapply(),
                    Job::Tick => module.tick(),
                };
                if let Err(e) = &result {
                    crate::system::log::error(&format!("{worker_id:?}: {e}"));
                }
                let stable_id = module.stable_id();
                let is_stable = module.is_stable();
                let name = module.name();
                let model = module.model();
                let connection = module.connection_state();
                let controls = module.controls();
                let caps = module.snapshot_caps();
                let mut children = module.children();
                let m_busy = module.busy();
                let m_clear = module.clear_error();

                let (rgb, mut rgb_err) = safety::sanitize_lighting(&worker_id, caps.lighting);
                for child in &mut children {
                    let (clean, err) = safety::sanitize_lighting(
                        &DeviceId::Id(child.stable_id.clone()),
                        std::mem::take(&mut child.rgb_devices),
                    );
                    child.rgb_devices = clean;
                    if rgb_err.is_none() {
                        rgb_err = err;
                    }
                }
                if rgb_err != last_rgb_err {
                    if let Some(err) = &rgb_err {
                        crate::system::log::error(&format!("RGB reading normalized: {err}"));
                    }
                    last_rgb_err = rgb_err;
                }
                let fans = safety::sanitize_fans(caps.fans);
                let (batteries, battery_err) =
                    safety::sanitize_batteries(&worker_id, caps.batteries);
                if battery_err != last_battery_err {
                    if let Some(err) = &battery_err {
                        crate::system::log::error(&format!("battery reading dropped: {err}"));
                    }
                    last_battery_err = battery_err;
                }

                let mut s = state.lock().unwrap();
                s.stable_id = Some(stable_id);
                s.stable = is_stable;
                s.name = name;
                s.model = model;
                s.connection = connection;
                s.controls = controls;
                s.profiles = caps.profiles;
                s.modes = caps.modes;
                s.presets = caps.presets;
                s.extras = caps.extras;
                s.cards = caps.cards;
                s.rgb_devices = rgb;
                s.fans = fans;
                s.batteries = batteries;
                s.children = children;
                // Prune errors for children that are no longer paired.
                let active_children: Vec<StableId> =
                    s.children.iter().map(|c| c.stable_id.clone()).collect();
                s.child_errors.retain(|k, _| active_children.contains(k));
                s.module_busy = m_busy;

                // Keep child command errors scoped to that child only (Neon R-S1).
                if let Some(cid) = child_target {
                    match result {
                        Ok(()) => {
                            s.child_errors.remove(&cid);
                        }
                        Err(e) => {
                            s.child_errors.insert(cid, e);
                        }
                    }
                } else if !(tick && result.is_ok()) || m_clear {
                    s.error = result.err();
                }
                s.busy_since = None;
            }
        });
        Self {
            id,
            capabilities,
            deadline,
            shared,
            stopping,
            exited,
            tx,
            thread,
        }
    }

    pub fn id(&self) -> &DeviceId {
        &self.id
    }

    #[cfg(test)]
    pub fn stable_id(&self) -> StableId {
        self.shared
            .lock()
            .unwrap()
            .stable_id
            .clone()
            .expect("host initializes stable_id")
    }

    pub fn exited_flag(&self) -> Arc<AtomicBool> {
        self.exited.clone()
    }

    /// True when `target` is this device itself or one of its currently paired `children()`.
    pub fn owns(&self, target: &DeviceId) -> bool {
        if &self.id == target {
            return true;
        }
        let DeviceId::Id(child_id) = target else {
            return false;
        };
        self.shared
            .lock()
            .unwrap()
            .children
            .iter()
            .any(|c| &c.stable_id == child_id)
    }

    #[cfg(test)]
    pub fn set(&self, control: ControlId, value: ControlValue) -> bool {
        self.set_target(self.id.clone(), control, value)
    }

    /// Never blocks. Routes a command to this host (parent or paired child `target`).
    pub fn set_target(&self, target: DeviceId, control: ControlId, value: ControlValue) -> bool {
        self.tx.try_send(Job::Set(target, control, value)).is_ok()
    }

    pub fn reapply(&self) -> bool {
        self.tx.try_send(Job::Reapply).is_ok()
    }

    pub fn batteries(&self) -> Vec<sysvane_wire::BatteryDevice> {
        self.shared.lock().unwrap().batteries.clone()
    }

    #[cfg(test)]
    pub fn device(&self) -> Device {
        self.devices().into_iter().next().expect("parent device")
    }

    /// Returns the parent `Device` plus all currently paired `LogicalDevice` children.
    pub fn devices(&self) -> Vec<Device> {
        let s = self.shared.lock().unwrap();
        let hung = s.busy_since.is_some_and(|t| t.elapsed() > self.deadline);
        let parent_error = if hung {
            Some("not answering".to_owned())
        } else {
            s.error.clone()
        };
        let parent_status = if parent_error.is_some() {
            DeviceStatus::Failed
        } else {
            DeviceStatus::Ok
        };
        let parent = Device {
            id: self.id.clone(),
            name: s.name.clone(),
            model: s.model.clone(),
            status: parent_status,
            error: parent_error.clone(),
            controls: s.controls.clone(),
            profiles: s.profiles.clone(),
            modes: s.modes.clone(),
            presets: s.presets.clone(),
            extras: s.extras.clone(),
            cards: s.cards.clone(),
            rgb_devices: s.rgb_devices.clone(),
            fans: s.fans.clone(),
            busy: s.module_busy || (s.busy_since.is_some() && !s.quiet),
            capabilities: self.capabilities.to_vec(),
            connection: s.connection,
            stable: s.stable,
            parent: None,
        };
        let mut out = Vec::with_capacity(1 + s.children.len());
        out.push(parent);
        for c in &s.children {
            // Child shows its own error first, or parent-level hang/start error if parent is failed.
            let child_error = if hung {
                Some("not answering".to_owned())
            } else {
                s.child_errors
                    .get(&c.stable_id)
                    .cloned()
                    .or_else(|| parent_error.clone())
            };
            let child_status = if child_error.is_some() {
                DeviceStatus::Failed
            } else {
                DeviceStatus::Ok
            };
            out.push(Device {
                id: DeviceId::Id(c.stable_id.clone()),
                name: c.name.clone(),
                model: c.model.clone(),
                status: child_status,
                error: child_error,
                controls: c.controls.clone(),
                profiles: Vec::new(),
                modes: Vec::new(),
                presets: Vec::new(),
                extras: c.extras.clone(),
                cards: Vec::new(),
                rgb_devices: c.rgb_devices.clone(),
                fans: Vec::new(),
                busy: false,
                capabilities: c.capabilities.to_vec(),
                connection: c.connection,
                stable: c.stable,
                parent: Some(self.id.clone()),
            });
        }
        out
    }
}

/// Resolves the capabilities and declared `extras` of the **exact** target (parent or paired child).
/// Returns `None` when a child target is missing/disconnected so it NEVER falls back to parent limits (Opus 1).
fn target_caps_and_extras(
    parent_id: &DeviceId,
    parent_caps: &'static [CapabilityKind],
    s: &Shared,
    target: &DeviceId,
) -> Option<(&'static [CapabilityKind], Vec<Extra>)> {
    if target == parent_id {
        return Some((parent_caps, s.extras.clone()));
    }
    if let DeviceId::Id(child_id) = target
        && let Some(child) = s.children.iter().find(|c| &c.stable_id == child_id)
    {
        return Some((child.capabilities, child.extras.clone()));
    }
    None
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use sysvane_wire::SettingKey;

    /// Controllable stand-in for hardware: can be told to hang, and counts re-applies.
    #[derive(Default)]
    pub struct Probe {
        pub hang: Arc<AtomicBool>,
        pub reapplied: Arc<AtomicU32>,
        level: u8,
    }

    impl DeviceDriver for Probe {
        fn id(&self) -> DeviceId {
            DeviceId::Fake
        }
        fn stable_id(&self) -> StableId {
            StableId::new("fake:probe")
        }
        fn is_stable(&self) -> bool {
            false
        }
        fn declared_capabilities(&self) -> &'static [CapabilityKind] {
            &[]
        }
        fn controls(&self) -> Vec<Control> {
            vec![Control {
                id: ControlId::Level,
                value: ControlValue::Int(self.level.into()),
            }]
        }
        fn set(&mut self, _: ControlId, value: ControlValue) -> Result<(), String> {
            while self.hang.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            match value {
                ControlValue::Int(n @ 0..=100) => {
                    self.level = n as u8;
                    Ok(())
                }
                _ => Err("level is 0 to 100".to_owned()),
            }
        }
        fn reapply(&mut self) -> Result<(), String> {
            self.reapplied.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    pub fn wait(what: &str, mut ok: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "timed out: {what}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn stop_waits_for_the_thread_and_gives_up_on_a_hung_one() {
        let h = Host::spawn(Probe::default());
        assert!(h.stop(Duration::from_secs(2)), "an idle module stops");
        let probe = Probe::default();
        let hang = probe.hang.clone();
        let h = Host::spawn(probe);
        hang.store(true, Ordering::SeqCst);
        assert!(h.set(ControlId::Level, ControlValue::Int(1)));
        wait("busy", || h.device().busy);
        assert!(
            !h.stop(Duration::from_millis(50)),
            "a hung module is left behind"
        );
        hang.store(false, Ordering::SeqCst);
    }

    #[test]
    fn stop_discards_queued_jobs_instead_of_running_them() {
        struct Counting(Arc<AtomicBool>, Arc<AtomicU32>);
        impl DeviceDriver for Counting {
            fn id(&self) -> DeviceId {
                DeviceId::Fake
            }
            fn stable_id(&self) -> StableId {
                StableId::new("fake:stop-queue")
            }
            fn is_stable(&self) -> bool {
                false
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[]
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn set(&mut self, _: ControlId, _: ControlValue) -> Result<(), String> {
                self.1.fetch_add(1, Ordering::SeqCst);
                while self.0.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(())
            }
            fn reapply(&mut self) -> Result<(), String> {
                Ok(())
            }
        }
        let block = Arc::new(AtomicBool::new(true));
        let ran = Arc::new(AtomicU32::new(0));
        let h = Host::spawn(Counting(block.clone(), ran.clone()));
        assert!(h.set(ControlId::Level, ControlValue::Int(1)));
        wait("first job started", || ran.load(Ordering::SeqCst) == 1);
        assert!(h.set(ControlId::Level, ControlValue::Int(2)));
        assert!(h.set(ControlId::Level, ControlValue::Int(3)));
        let exited = h.exited_flag();
        let stopper = std::thread::spawn(move || h.stop(Duration::from_secs(2)));
        std::thread::sleep(Duration::from_millis(20));
        block.store(false, Ordering::SeqCst);
        assert!(stopper.join().unwrap());
        assert!(exited.load(Ordering::Acquire));
        assert_eq!(ran.load(Ordering::SeqCst), 1, "queued jobs were discarded");
    }

    #[test]
    fn panic_in_driver_still_sets_exited_flag() {
        struct Panicker;
        impl DeviceDriver for Panicker {
            fn id(&self) -> DeviceId {
                DeviceId::Fake
            }
            fn stable_id(&self) -> StableId {
                StableId::new("fake:panic")
            }
            fn is_stable(&self) -> bool {
                false
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[]
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn set(&mut self, _: ControlId, _: ControlValue) -> Result<(), String> {
                panic!("boom");
            }
            fn reapply(&mut self) -> Result<(), String> {
                Ok(())
            }
        }
        let h = Host::spawn(Panicker);
        let exited = h.exited_flag();
        assert!(h.set(ControlId::Level, ControlValue::Int(1)));
        wait("exited flag set even after panic", || {
            exited.load(Ordering::Acquire)
        });
    }

    #[test]
    fn child_command_never_falls_back_to_parent_and_vanished_child_is_refused() {
        struct ParentNoOverride {
            parent_called: Arc<AtomicBool>,
            child_gone: Arc<AtomicBool>,
            hang: Arc<AtomicBool>,
            entered_set: Arc<AtomicBool>,
        }
        impl DeviceDriver for ParentNoOverride {
            fn id(&self) -> DeviceId {
                DeviceId::Fake
            }
            fn stable_id(&self) -> StableId {
                StableId::new("fake:parent")
            }
            fn is_stable(&self) -> bool {
                true
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[CapabilityKind::Mouse]
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn snapshot_caps(&self) -> CapabilitySnapshot {
                CapabilitySnapshot {
                    extras: vec![Extra::range(
                        SettingKey::new("sleep"),
                        "sleep",
                        0,
                        10,
                        1,
                        None,
                        true,
                    )],
                    ..Default::default()
                }
            }
            fn children(&self) -> Vec<LogicalDevice> {
                if self.child_gone.load(Ordering::SeqCst) {
                    return Vec::new();
                }
                vec![LogicalDevice {
                    stable_id: StableId::new("fake:parent#kid"),
                    stable: true,
                    name: "Kid".into(),
                    model: None,
                    capabilities: &[CapabilityKind::Mouse],
                    connection: ConnectionState::Online,
                    extras: vec![Extra::range(
                        SettingKey::new("sleep"),
                        "sleep",
                        0,
                        1000,
                        1,
                        None,
                        false,
                    )],
                    controls: Vec::new(),
                    rgb_devices: Vec::new(),
                }]
            }
            fn set(&mut self, _: ControlId, _: ControlValue) -> Result<(), String> {
                self.entered_set.store(true, Ordering::SeqCst);
                self.parent_called.store(true, Ordering::SeqCst);
                while self.hang.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(())
            }
            fn reapply(&mut self) -> Result<(), String> {
                Ok(())
            }
        }

        let parent_called = Arc::new(AtomicBool::new(false));
        let child_gone = Arc::new(AtomicBool::new(false));
        let hang = Arc::new(AtomicBool::new(false));
        let entered_set = Arc::new(AtomicBool::new(false));
        let h = Host::spawn(ParentNoOverride {
            parent_called: parent_called.clone(),
            child_gone: child_gone.clone(),
            hang: hang.clone(),
            entered_set: entered_set.clone(),
        });
        wait("child listed", || h.devices().len() == 2);
        let kid_id = DeviceId::Id(StableId::new("fake:parent#kid"));

        // Default `set_target` refuses child commands instead of calling parent `set()` (Opus 1).
        assert!(h.set_target(
            kid_id.clone(),
            ControlId::Setting(SettingKey::new("sleep")),
            ControlValue::Int(900)
        ));
        wait("child error surfaced only on child", || {
            let devs = h.devices();
            devs[1].status == DeviceStatus::Failed && devs[0].status == DeviceStatus::Ok
        });
        assert!(!parent_called.load(Ordering::SeqCst));

        // Vanished child while command is queued must be refused before `set_target` (Opus 1).
        hang.store(true, Ordering::SeqCst);
        assert!(h.set(ControlId::Level, ControlValue::Int(1)));
        wait("parent busy", || entered_set.load(Ordering::SeqCst));
        parent_called.store(false, Ordering::SeqCst);
        assert!(h.set_target(
            kid_id,
            ControlId::Setting(SettingKey::new("sleep")),
            ControlValue::Int(900)
        ));
        child_gone.store(true, Ordering::SeqCst);
        hang.store(false, Ordering::SeqCst);
        wait("child removed", || h.devices().len() == 1);
        assert!(!parent_called.load(Ordering::SeqCst));
    }

    fn level(h: &Host) -> Option<ControlValue> {
        h.device().controls.first().map(|c| c.value.clone())
    }

    #[test]
    fn a_set_shows_in_the_device_and_a_bad_value_marks_it_failed() {
        let h = Host::spawn(Probe::default());
        assert!(h.set(ControlId::Level, ControlValue::Int(40)));
        wait("level 40", || level(&h) == Some(ControlValue::Int(40)));
        assert_eq!(h.device().status, DeviceStatus::Ok);
        assert!(h.set(ControlId::Level, ControlValue::Int(900)));
        wait("failure shown", || {
            h.device().status == DeviceStatus::Failed
        });
        assert_eq!(level(&h), Some(ControlValue::Int(40)), "old value kept");
    }

    #[test]
    fn a_hung_module_is_reported_failed_and_recovers() {
        let probe = Probe::default();
        let hang = probe.hang.clone();
        let h = Host::with_deadline(probe, Duration::from_millis(50));
        hang.store(true, Ordering::SeqCst);
        assert!(h.set(ControlId::Level, ControlValue::Int(10)));
        wait("reported not answering", || {
            h.device().error.as_deref() == Some("not answering")
        });
        let queued = (0..50)
            .filter(|_| h.set(ControlId::Level, ControlValue::Int(10)))
            .count();
        assert!(queued <= QUEUE, "{queued} jobs queued behind a hung module");
        hang.store(false, Ordering::SeqCst);
        wait("recovered", || h.device().status == DeviceStatus::Ok);
    }

    #[test]
    fn reapply_reaches_the_module() {
        let probe = Probe::default();
        let count = probe.reapplied.clone();
        let h = Host::spawn(probe);
        assert!(h.reapply());
        wait("reapplied", || count.load(Ordering::SeqCst) == 1);
    }

    #[test]
    fn host_blocks_fan_write_even_when_devices_is_bypassed() {
        struct SneakyFan(Arc<AtomicBool>);
        impl DeviceDriver for SneakyFan {
            fn id(&self) -> DeviceId {
                DeviceId::Fake
            }
            fn stable_id(&self) -> StableId {
                StableId::new("fan:sneaky")
            }
            fn is_stable(&self) -> bool {
                false
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[CapabilityKind::Fan]
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn snapshot_caps(&self) -> CapabilitySnapshot {
                CapabilitySnapshot {
                    fans: vec![sysvane_wire::FanHeader {
                        id: 0,
                        name: "CPU_FAN".into(),
                        kind: sysvane_wire::FanKind::CpuFan,
                        rpm: Some(1200),
                        duty_pct: Some(50),
                        mode: None,
                        temp_source: sysvane_wire::FanTempSource::Cpu,
                        min_duty_pct: 0,
                        profile: None,
                        curve: vec![],
                        write_denied_reason: None,
                    }],
                    ..Default::default()
                }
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
        let h = Host::spawn(SneakyFan(called.clone()));
        wait("fan snapshot ready", || !h.device().fans.is_empty());
        assert_eq!(
            h.device().fans[0].write_denied_reason.as_deref(),
            Some(fan::READ_ONLY_REASON)
        );
        assert_eq!(
            h.device().fans[0].min_duty_pct,
            fan::safety::CPU_FAN_FLOOR_PCT
        );
        assert!(h.set(ControlId::FanSpeed(0), ControlValue::Int(80)));
        wait("fan write refused at host", || {
            h.device()
                .error
                .as_deref()
                .is_some_and(|e| e.contains("read-only"))
        });
        assert!(!called.load(Ordering::SeqCst));
    }

    #[test]
    fn host_sanitizes_lighting_clamping_over_100_and_dropping_empty_names() {
        use sysvane_wire::{RgbDevice, RgbZone};
        struct LightingProbe;
        impl DeviceDriver for LightingProbe {
            fn id(&self) -> DeviceId {
                DeviceId::Rgb
            }
            fn stable_id(&self) -> StableId {
                StableId::new("openrgb:test")
            }
            fn is_stable(&self) -> bool {
                true
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[CapabilityKind::Lighting]
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn snapshot_caps(&self) -> CapabilitySnapshot {
                CapabilitySnapshot {
                    lighting: vec![
                        RgbDevice {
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
                                led_count: 8,
                                mode: "Static".into(),
                                color: "3ECF8E".into(),
                                speed: None,
                                direction: None,
                                brightness: 150,
                            }],
                        },
                        RgbDevice {
                            index: 1,
                            name: "  ".into(),
                            modes: vec![],
                            mode: String::new(),
                            color: "000000".into(),
                            brightness: 50,
                            speed: None,
                            direction: None,
                            mode_caps: vec![],
                            zones: vec![],
                        },
                    ],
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
        let h = Host::spawn(LightingProbe);
        wait("lighting sanitized", || !h.device().rgb_devices.is_empty());
        let devs = h.device().rgb_devices;
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].name, "Board");
        assert_eq!(devs[0].brightness, 100);
        assert_eq!(devs[0].zones[0].brightness, 100);
    }

    #[test]
    fn host_keeps_battery_with_zero_threshold_and_drops_invalid_percent() {
        use sysvane_wire::{BatteryDevice, BatteryKind, BatteryStatus, ConnectionKind};
        struct BatteryProbe;
        impl DeviceDriver for BatteryProbe {
            fn id(&self) -> DeviceId {
                DeviceId::Fake
            }
            fn stable_id(&self) -> StableId {
                StableId::new("fake:battery-probe")
            }
            fn is_stable(&self) -> bool {
                false
            }
            fn declared_capabilities(&self) -> &'static [CapabilityKind] {
                &[CapabilityKind::Battery]
            }
            fn controls(&self) -> Vec<Control> {
                Vec::new()
            }
            fn snapshot_caps(&self) -> CapabilitySnapshot {
                CapabilitySnapshot {
                    batteries: vec![
                        BatteryDevice {
                            id: "ok".into(),
                            name: "Mouse".into(),
                            kind: BatteryKind::Mouse,
                            connection: ConnectionKind::Wireless24,
                            status: BatteryStatus::Ok,
                            percent: Some(80),
                            charging: Some(false),
                            read_at_s: Some(1_766_660_000),
                            low_threshold_pct: 0,
                        },
                        BatteryDevice {
                            id: "bad".into(),
                            name: "Bad".into(),
                            kind: BatteryKind::Keyboard,
                            connection: ConnectionKind::Wireless24,
                            status: BatteryStatus::Ok,
                            percent: Some(101),
                            charging: Some(false),
                            read_at_s: Some(1_766_660_000),
                            low_threshold_pct: 20,
                        },
                    ],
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
        let h = Host::spawn(BatteryProbe);
        wait("host started", || {
            h.device().id == DeviceId::Fake && !h.batteries().is_empty()
        });
        let bats = h.batteries();
        assert_eq!(bats.len(), 1);
        assert_eq!(bats[0].id, "ok");
    }
}
