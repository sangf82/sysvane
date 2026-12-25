//! Lighting through the external OpenRGB program (`openrgb.exe`, GPL-2.0, run as its own process; nothing of
//! it is copied). Off until the owner turns it on (`rgb.toml`, `enabled = false`): while off nothing is applied.
//! What is applied follows the scope: one colour for all devices, each controller's own setting, or a `.orp`
//! profile. It is applied when chosen, on start, and again after sleep.
//!
//! Every launch goes through `Rgb::apply_current`, which checks, in order: enabled, no OpenRGB still running,
//! the data folder is trusted, no competing RGB owner holds the buses (`conflicts`), then builds the action from
//! the scope. Profile names come from `profiles/`, which the owner fills; the UI never sends a path.
//!
//! "Take control" stops the competing services and turns Windows Dynamic Lighting off for this session; the
//! saved list (`rgb.toml`) lets "Revert" put them back after a restart. The child is polled from `tick` and
//! never killed (`backend`). A child past `OVERRUN` is reported once. Controllers are listed (`Scan`) only when
//! no conflict holds the lights.

pub mod backend;
pub mod config;
pub mod conflicts;

use crate::modules::DeviceDriver;
use crate::modules::device::{CapabilityKind, CapabilitySnapshot, StableId};
use crate::system::trust;
use backend::{Backend, DetectedDevice, DeviceApply, NOT_INSTALLED, RgbAction, Run};
use config::{Config, SavedDevice, Scope};
use conflicts::{Conflicts, DynamicLightingState, Report};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use sysvane_wire::{Control, ControlId, ControlValue, DeviceId, RgbDevice};

/// How often a running child is checked.
const POLL: Duration = Duration::from_millis(200);
/// A child still running after this is reported once; it is left running.
const OVERRUN: Duration = Duration::from_secs(30);

pub struct Rgb<B: Backend, C: Conflicts> {
    id: DeviceId,
    backend: B,
    conflicts: C,
    config_path: PathBuf,
    folder: PathBuf,
    cfg: Config,
    /// Profile names in `folder`, read at start and on `Scan`. `profiles()` returns this cache, so the
    /// host's per-job snapshot never touches the disk.
    stems: Vec<String>,
    /// The names holding the lights now, read at start, on `Scan`, after Take control or Revert, and before
    /// each run. Cached so `modes()` never touches the services.
    blockers: Vec<String>,
    run: Option<Box<dyn Run>>,
    started: Instant,
    reported: bool,
    /// True only right after a child run finishes cleanly, so `Host` clears any prior overrun error on that tick.
    just_succeeded: bool,
    overrun: Duration,
}

impl<B: Backend, C: Conflicts> Rgb<B, C> {
    pub fn new(
        id: DeviceId,
        backend: B,
        conflicts: C,
        config_path: PathBuf,
        folder: PathBuf,
    ) -> Self {
        let cfg = crate::modules::config::load(&config_path);
        Self {
            id,
            backend,
            conflicts,
            config_path,
            folder,
            cfg,
            stems: Vec::new(),
            blockers: Vec::new(),
            run: None,
            started: Instant::now(),
            reported: false,
            just_succeeded: false,
            overrun: OVERRUN,
        }
    }

    fn save(&self) -> Result<(), String> {
        crate::modules::config::save(&self.config_path, &self.cfg)
    }

    /// Reads the competing owners now and caches their names. A failed read leaves none cached.
    fn refresh_blockers(&mut self) -> Result<Report, String> {
        let report = self.conflicts.scan();
        self.blockers = report.as_ref().map_or_else(|_| Vec::new(), Report::active);
        report
    }

    fn resume(&mut self) -> Result<(), String> {
        self.apply_current()
    }

    /// The one place OpenRGB is launched. See the module doc for the order of checks.
    fn apply_current(&mut self) -> Result<(), String> {
        if !self.cfg.enabled {
            return Ok(());
        }
        if self.run.is_some() {
            return Err("OpenRGB is still running".to_owned());
        }
        if let Some(why) = trust::refusal() {
            return Err(format!("the data folder is not trusted: {why}"));
        }
        let report = self
            .refresh_blockers()
            .map_err(|e| format!("refused: {e}"))?;
        if let Some(why) = conflicts::blocker_from(&report) {
            return Err(format!("refused: {why}"));
        }
        let action = match self.cfg.scope {
            Scope::All => {
                let mode = config::valid_mode(&self.cfg.all_mode)?;
                let color = config::valid_hex_color(&self.cfg.all_color)?;
                let brightness = config::valid_brightness(i64::from(self.cfg.all_brightness))?;
                // Auto-scan once when controllers or their mode lists are missing (e.g. fresh install or
                // upgrade from an older rgb.toml), so All devices always maps each controller to a mode it supports.
                if self.cfg.devices.is_empty()
                    || self.cfg.devices.iter().any(|d| d.modes.is_empty())
                {
                    self.refresh_devices()?;
                }
                if !self.cfg.devices.is_empty()
                    && self.cfg.devices.iter().all(|d| !d.modes.is_empty())
                {
                    RgbAction::PerDevice(
                        self.cfg
                            .devices
                            .iter()
                            .map(|d| resolve_all_device(d, &mode, &color, brightness))
                            .collect::<Result<_, _>>()?,
                    )
                } else {
                    RgbAction::All {
                        mode,
                        color,
                        brightness,
                    }
                }
            }
            Scope::PerDevice => {
                if self.cfg.devices.is_empty() {
                    return Err("no RGB devices detected yet; press Scan".to_owned());
                }
                if self.cfg.devices.iter().any(|d| d.modes.is_empty()) {
                    self.refresh_devices()?;
                }
                RgbAction::PerDevice(
                    self.cfg
                        .devices
                        .iter()
                        .map(device_apply)
                        .collect::<Result<_, _>>()?,
                )
            }
            Scope::Profile => {
                if self.cfg.profile.is_empty() {
                    return Ok(());
                }
                let name = self.cfg.profile.clone();
                if !self.stems.contains(&name) {
                    return Err(format!(
                        "no profile named {name}; copy it in and press Scan"
                    ));
                }
                RgbAction::Profile(config::profile_path(&self.folder, &name)?)
            }
        };
        self.run = Some(self.backend.start(&action)?);
        self.started = Instant::now();
        self.reported = false;
        self.just_succeeded = false;
        Ok(())
    }

    /// Queries OpenRGB for controllers and their modes, merges with saved per-device settings, and saves `rgb.toml`.
    fn refresh_devices(&mut self) -> Result<(), String> {
        let found = self.backend.list_devices()?;
        self.cfg.devices = merge_devices(
            &self.cfg.devices,
            &found,
            &self.cfg.all_color,
            self.cfg.all_brightness,
        );
        self.save()
    }

    /// Reads the profiles and the competing owners. When nothing holds the lights, it also lists OpenRGB's
    /// controllers and keeps their saved settings. The listing opens the buses, so it runs only on a clear read.
    fn scan(&mut self) -> Result<(), String> {
        self.stems = config::discover(&self.folder);
        let report = self.refresh_blockers();
        let clear = self.run.is_none()
            && trust::refusal().is_none()
            && report
                .as_ref()
                .is_ok_and(|r| conflicts::blocker_from(r).is_none());
        if !clear {
            return report.map(|_| ());
        }
        match self.refresh_devices() {
            Ok(()) => Ok(()),
            // Not installed is only news when the RGB module is in use; otherwise it is quietly skipped.
            Err(e)
                if e == NOT_INSTALLED
                    && !(self.cfg.enabled || self.cfg.scope == Scope::PerDevice) =>
            {
                crate::system::log::info(&format!("rgb: {e}"));
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Stops the competing services and turns Dynamic Lighting off.
    /// Persists each service name to `rgb.toml` **before** sending the stop request so a slow or
    /// interrupted stop is never forgotten (Opus N4). If saving fails, the service is not stopped.
    /// The entry is removed only when Windows definitely refused the stop request (`StopError::NotAccepted`).
    fn take_control(&mut self) -> Result<(), String> {
        if let Some(why) = trust::refusal() {
            return Err(format!("the data folder is not trusted: {why}"));
        }
        let report = self.conflicts.scan()?;
        let mut first = None;
        for svc in &report.services {
            let added = !self.cfg.stopped_services.contains(svc);
            if added {
                self.cfg.stopped_services.push(svc.clone());
                if let Err(e) = self.save() {
                    self.cfg.stopped_services.retain(|n| n != svc);
                    first.get_or_insert(e);
                    continue;
                }
            }
            match self.conflicts.stop_service(svc) {
                Ok(()) => {}
                Err(conflicts::StopError::NotAccepted(e)) => {
                    if added {
                        self.cfg.stopped_services.retain(|n| n != svc);
                        first_err(&mut first, self.save());
                    }
                    first.get_or_insert(e);
                }
                Err(conflicts::StopError::Uncertain(e)) => {
                    // Keep `svc` saved so Revert restarts it if it finishes stopping later.
                    first.get_or_insert(e);
                }
            }
        }
        if report.dynamic_lighting == DynamicLightingState::On {
            // Persist flag BEFORE turning Dynamic Lighting off so a crash/kill never forgets it (Opus 2).
            let added_dl = !self.cfg.disabled_dynamic_lighting;
            if added_dl {
                self.cfg.disabled_dynamic_lighting = true;
                if let Err(e) = self.save() {
                    self.cfg.disabled_dynamic_lighting = false;
                    first.get_or_insert(e);
                    first_err(&mut first, self.refresh_blockers().map(|_| ()));
                    return first.map_or(Ok(()), Err);
                }
            }
            if let Err(e) = self.conflicts.set_dynamic_lighting(false) {
                if added_dl {
                    self.cfg.disabled_dynamic_lighting = false;
                    first_err(&mut first, self.save());
                }
                first.get_or_insert(e);
            }
        }
        first_err(&mut first, self.refresh_blockers().map(|_| ()));
        match first {
            Some(e) => Err(e),
            None if self.cfg.enabled && self.blockers.is_empty() => self.resume(),
            None => Ok(()),
        }
    }

    /// Turns RGB off first, then restarts the stopped services (last stopped, first started) and turns
    /// Dynamic Lighting back on when SysVane turned it off. What fails stays in the saved list.
    fn revert_control(&mut self) -> Result<(), String> {
        if self.run.is_some() {
            return Err("OpenRGB is still running".to_owned());
        }
        self.cfg.enabled = false;
        let mut first = None;
        first_err(&mut first, self.save());
        let stopped = std::mem::take(&mut self.cfg.stopped_services);
        for svc in stopped.iter().rev() {
            if let Err(e) = self.conflicts.start_service(svc) {
                first.get_or_insert(e);
                self.cfg.stopped_services.push(svc.clone());
            }
        }
        self.cfg.stopped_services.reverse();
        if self.cfg.disabled_dynamic_lighting {
            match self.conflicts.set_dynamic_lighting(true) {
                Ok(()) => self.cfg.disabled_dynamic_lighting = false,
                Err(e) => {
                    first.get_or_insert(e);
                }
            }
        }
        first_err(&mut first, self.save());
        first_err(&mut first, self.refresh_blockers().map(|_| ()));
        first.map_or(Ok(()), Err)
    }

    /// Checks the running child: its outcome once it ends, or one overrun report while it runs long.
    fn poll(&mut self) -> Result<(), String> {
        self.just_succeeded = false;
        let Some(run) = self.run.as_mut() else {
            return Ok(());
        };
        if let Some(done) = run.poll() {
            self.run = None;
            self.reported = false;
            self.just_succeeded = done.is_ok();
            return done;
        }
        if !self.reported && self.started.elapsed() > self.overrun {
            self.reported = true;
            return Err("OpenRGB still running after 30 s; not stopped".to_owned());
        }
        Ok(())
    }
}

/// Keeps the first error of several steps; later ones are dropped.
fn first_err(first: &mut Option<String>, step: Result<(), String>) {
    if let Err(e) = step {
        first.get_or_insert(e);
    }
}

fn device_apply(d: &SavedDevice) -> Result<DeviceApply, String> {
    Ok(DeviceApply {
        index: d.index,
        mode: config::valid_mode(&d.mode)?,
        color: config::valid_hex_color(&d.color)?,
        brightness: config::valid_brightness(i64::from(d.brightness))?,
    })
}

fn scope_from(text: &str) -> Result<Scope, String> {
    match text {
        "all" => Ok(Scope::All),
        "per_device" => Ok(Scope::PerDevice),
        "profile" => Ok(Scope::Profile),
        _ => Err(format!("not a lighting scope: {text:?}")),
    }
}

fn scope_name(scope: Scope) -> &'static str {
    match scope {
        Scope::All => "all",
        Scope::PerDevice => "per_device",
        Scope::Profile => "profile",
    }
}

/// Picks the best solid-color mode a controller actually supports.
/// Prefer `Static` (hardware static on motherboards), then `Direct` (works reliably on Corsair DDR5 SMBus
/// and HID LampArray, whereas Corsair's `Custom` byte-by-byte upload can drop writes on AMD PIIX4), then `Custom`.
fn default_mode(modes: &[String]) -> String {
    for wanted in ["Static", "Direct", "Custom"] {
        if let Some(found) = find_mode(modes, wanted) {
            return found;
        }
    }
    modes
        .first()
        .cloned()
        .unwrap_or_else(|| "Direct".to_owned())
}

fn find_mode(modes: &[String], wanted: &str) -> Option<String> {
    modes
        .iter()
        .find(|m| m.eq_ignore_ascii_case(wanted))
        .cloned()
}

/// Maps an All-devices setting onto a mode `d` actually supports.
fn resolve_all_device(
    d: &SavedDevice,
    mode: &str,
    color: &str,
    brightness: u8,
) -> Result<DeviceApply, String> {
    let lower = mode.to_ascii_lowercase();
    let (picked, eff_color, eff_bright) = if lower == "off" {
        if let Some(m) = find_mode(&d.modes, "Off") {
            (m, color.to_owned(), brightness)
        } else {
            let fallback = ["Direct", "Static", "Custom"]
                .iter()
                .find_map(|w| find_mode(&d.modes, w))
                .unwrap_or_else(|| default_mode(&d.modes));
            (fallback, "000000".to_owned(), 0)
        }
    } else if let Some(exact) = find_mode(&d.modes, mode) {
        (exact, color.to_owned(), brightness)
    } else {
        let prefs: &[&str] = match lower.as_str() {
            "static" => &["Static", "Direct", "Custom"],
            "direct" => &["Direct", "Static", "Custom"],
            "breathing" => &["Breathing", "Static", "Direct", "Custom"],
            "rainbow" => &[
                "Rainbow",
                "Rainbow Wave",
                "Spectrum Cycle",
                "Autonomous",
                "Direct",
                "Static",
                "Custom",
            ],
            "spectrum cycle" => &[
                "Spectrum Cycle",
                "Rainbow",
                "Rainbow Wave",
                "Autonomous",
                "Direct",
                "Static",
                "Custom",
            ],
            _ => &["Static", "Direct", "Custom"],
        };
        let picked = prefs
            .iter()
            .find_map(|w| find_mode(&d.modes, w))
            .unwrap_or_else(|| default_mode(&d.modes));
        (picked, color.to_owned(), brightness)
    };
    Ok(DeviceApply {
        index: d.index,
        mode: config::valid_mode(&picked)?,
        color: config::valid_hex_color(&eff_color)?,
        brightness: config::valid_brightness(i64::from(eff_bright))?,
    })
}

/// The controllers listed now. A controller keeps its saved setting when index and name still match (and its
/// saved mode is still supported); a new one starts on its best solid-colour mode (`Static` > `Direct` > `Custom`).
fn merge_devices(
    saved: &[SavedDevice],
    found: &[DetectedDevice],
    color: &str,
    brightness: u8,
) -> Vec<SavedDevice> {
    found
        .iter()
        .map(|d| {
            let old = saved
                .iter()
                .find(|s| s.index == d.index && s.name == d.name);
            let mode = old
                .and_then(|s| {
                    if d.modes.is_empty() {
                        Some(s.mode.clone())
                    } else {
                        find_mode(&d.modes, &s.mode)
                    }
                })
                .unwrap_or_else(|| default_mode(&d.modes));
            SavedDevice {
                index: d.index,
                name: d.name.clone(),
                modes: d.modes.clone(),
                mode,
                color: old.map_or_else(|| color.to_owned(), |s| s.color.clone()),
                brightness: old.map_or(brightness, |s| s.brightness),
                speed: old.and_then(|s| s.speed),
                direction: old.and_then(|s| s.direction),
                mode_caps: old.map_or_else(Vec::new, |s| s.mode_caps.clone()),
                zones: old.map_or_else(Vec::new, |s| s.zones.clone()),
            }
        })
        .collect()
}

impl<B: Backend, C: Conflicts> DeviceDriver for Rgb<B, C> {
    fn id(&self) -> DeviceId {
        self.id.clone()
    }

    fn stable_id(&self) -> StableId {
        StableId::new("openrgb:service")
    }

    fn is_stable(&self) -> bool {
        true
    }

    fn declared_capabilities(&self) -> &'static [CapabilityKind] {
        &[CapabilityKind::Lighting]
    }

    fn start(&mut self) -> Result<(), String> {
        self.stems = config::discover(&self.folder);
        // Not a failed device while off: the names still show in `modes()`, and a run states the reason.
        if let Err(e) = self.refresh_blockers() {
            crate::system::log::error(&format!("rgb: {e}"));
        }
        self.resume()
    }

    fn controls(&self) -> Vec<Control> {
        vec![
            Control {
                id: ControlId::Enable,
                value: ControlValue::Bool(self.cfg.enabled),
            },
            Control {
                id: ControlId::Profile,
                value: ControlValue::Text(self.cfg.profile.clone()),
            },
            Control {
                id: ControlId::TakeControl,
                value: ControlValue::Text(self.cfg.held_summary()),
            },
            Control {
                id: ControlId::RgbScope,
                value: ControlValue::Text(scope_name(self.cfg.scope).to_owned()),
            },
            Control {
                id: ControlId::RgbAll,
                value: ControlValue::Text(format!(
                    "{},{},{}",
                    self.cfg.all_mode, self.cfg.all_color, self.cfg.all_brightness
                )),
            },
        ]
    }

    fn snapshot_caps(&self) -> CapabilitySnapshot {
        let devices = self
            .cfg
            .devices
            .iter()
            .map(|d| RgbDevice {
                index: d.index,
                name: d.name.clone(),
                modes: d.modes.clone(),
                mode: d.mode.clone(),
                color: d.color.clone(),
                brightness: d.brightness,
                speed: d.speed,
                direction: d.direction,
                mode_caps: d.mode_caps.clone(),
                zones: d.zones.iter().map(config::SavedZone::to_wire).collect(),
            })
            .collect();
        CapabilitySnapshot {
            profiles: self.stems.clone(),
            modes: self.blockers.clone(),
            lighting: devices,
            ..Default::default()
        }
    }

    fn wake(&self) -> Option<Duration> {
        self.run.is_some().then_some(POLL)
    }

    fn busy(&self) -> bool {
        self.run.is_some()
    }

    fn clear_error(&self) -> bool {
        self.just_succeeded
    }

    fn tick(&mut self) -> Result<(), String> {
        self.poll()
    }

    fn set(&mut self, control: ControlId, value: ControlValue) -> Result<(), String> {
        match (control, value) {
            (ControlId::Enable, ControlValue::Bool(on)) => {
                self.cfg.enabled = on;
                self.save()?;
                self.resume()
            }
            (ControlId::Profile, ControlValue::Text(name)) => {
                if !self.stems.contains(&name) {
                    return Err(format!(
                        "no profile named {name}; copy it in and press Scan"
                    ));
                }
                self.cfg.profile = name;
                self.cfg.scope = Scope::Profile;
                self.save()?;
                self.resume()
            }
            (ControlId::RgbScope, ControlValue::Text(text)) => {
                self.cfg.scope = scope_from(&text)?;
                self.save()?;
                self.resume()
            }
            (ControlId::RgbAll, ControlValue::Text(text)) => {
                let (mode, color, brightness) = config::parse_all(&text)?;
                self.cfg.all_mode = mode;
                self.cfg.all_color = color;
                self.cfg.all_brightness = brightness;
                self.cfg.scope = Scope::All;
                self.save()?;
                self.resume()
            }
            (ControlId::RgbDevice, ControlValue::Text(text)) => {
                let update = config::parse_device(&text)?;
                if update.speed.is_some() || update.direction.is_some() {
                    return Err(
                        "device speed and direction are not supported by the current backend yet"
                            .to_owned(),
                    );
                }
                let dev = self
                    .cfg
                    .devices
                    .iter_mut()
                    .find(|d| d.index == update.index)
                    .ok_or_else(|| format!("no RGB device {}; press Scan", update.index))?;
                dev.mode = update.mode;
                dev.color = update.color;
                dev.brightness = update.brightness;
                dev.speed = update.speed;
                dev.direction = update.direction;
                self.cfg.scope = Scope::PerDevice;
                self.save()?;
                self.resume()
            }
            (ControlId::RgbZone, ControlValue::Text(text)) => {
                let update = config::parse_zone(&text)?;
                let dev = self
                    .cfg
                    .devices
                    .iter()
                    .find(|d| d.index == update.device_index)
                    .ok_or_else(|| format!("no RGB device {}; press Scan", update.device_index))?;
                config::validate_zone_caps(&dev.modes, &dev.mode_caps, &update)?;
                if !dev.zones.iter().any(|z| z.index == update.zone_index) {
                    return Err(format!(
                        "no RGB zone {} on device {}",
                        update.zone_index, update.device_index
                    ));
                }
                Err("per-zone RGB apply is not supported by the current backend yet".to_owned())
            }
            (ControlId::Scan, ControlValue::Bool(true)) => self.scan(),
            (ControlId::TakeControl, ControlValue::Bool(true)) => self.take_control(),
            (ControlId::TakeControl, ControlValue::Bool(false)) => self.revert_control(),
            _ => Err("that control does not take this value".to_owned()),
        }
    }

    fn reapply(&mut self) -> Result<(), String> {
        self.resume()
    }
}

#[cfg(test)]
mod tests {
    use super::backend::fake::FakeBackend;
    use super::conflicts::fake::FakeConflicts;
    use super::*;

    /// A module over a temp folder with `a.orp` and `b.orp`. `running` are the services running at start and
    /// Dynamic Lighting is off; the returned handles see every call the module makes.
    fn rig(
        name: &str,
        running: &[&str],
    ) -> (
        Rgb<FakeBackend, FakeConflicts>,
        FakeBackend,
        FakeConflicts,
        PathBuf,
    ) {
        let dir = std::env::temp_dir().join(format!("sysvane-rgb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("profiles");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.orp"), b"x").unwrap();
        std::fs::write(folder.join("b.orp"), b"x").unwrap();
        let backend = FakeBackend::default();
        let conflicts = FakeConflicts::with(running, DynamicLightingState::Off);
        let mut m = Rgb::new(
            DeviceId::Rgb,
            backend.clone(),
            conflicts.clone(),
            dir.join("rgb.toml"),
            folder,
        );
        m.start().unwrap();
        (m, backend, conflicts, dir)
    }

    fn starts(b: &FakeBackend) -> usize {
        b.starts.lock().unwrap().len()
    }

    fn profile_runs(b: &FakeBackend) -> usize {
        b.starts
            .lock()
            .unwrap()
            .iter()
            .filter(|a| matches!(a, RgbAction::Profile(_)))
            .count()
    }

    fn list_calls(b: &FakeBackend) -> u32 {
        *b.lists.lock().unwrap()
    }

    fn set_end(b: &FakeBackend, end: Result<(), String>) {
        *b.end.lock().unwrap() = Some(end);
    }

    fn detected(index: u8, name: &str, modes: &[&str]) -> DetectedDevice {
        DetectedDevice {
            index,
            name: name.into(),
            modes: modes.iter().map(|m| (*m).to_owned()).collect(),
        }
    }

    /// What `rgb.toml` holds on disk.
    fn saved(dir: &std::path::Path) -> Config {
        crate::modules::config::load(&dir.join("rgb.toml"))
    }

    fn held(m: &Rgb<FakeBackend, FakeConflicts>) -> ControlValue {
        m.controls()[2].value.clone()
    }

    #[test]
    fn off_by_default_nothing_runs_even_when_a_profile_is_chosen() {
        let (mut m, b, _c, dir) = rig("off", &[]);
        assert_eq!(m.controls()[0].value, ControlValue::Bool(false));
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.reapply().unwrap();
        assert_eq!(starts(&b), 0);
        assert_eq!(
            m.controls()[1].value,
            ControlValue::Text("a".into()),
            "name kept"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn enabling_runs_the_chosen_profile_by_its_listed_path() {
        let (mut m, b, _c, dir) = rig("on", &[]);
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        let ran = b.starts.lock().unwrap().clone();
        assert_eq!(ran.len(), 1);
        assert!(
            matches!(&ran[0], RgbAction::Profile(p) if p.ends_with("a.orp")),
            "{ran:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_conflict_refuses_enable_start_and_reapply() {
        let (mut m, b, _c, dir) = rig("conflict", &["LightingService"]);
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        let err = m
            .set(ControlId::Enable, ControlValue::Bool(true))
            .unwrap_err();
        assert!(err.contains("LightingService"), "{err}");
        assert!(m.reapply().unwrap_err().contains("LightingService"));
        assert_eq!(starts(&b), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bad_and_unlisted_names_never_reach_the_backend() {
        let (mut m, b, _c, dir) = rig("names", &[]);
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        for bad in [
            "..",
            "../a",
            "a/b",
            "a\\b",
            "c:",
            "CON",
            "NUL.txt",
            "a.",
            "x".repeat(65).as_str(),
            "missing",
        ] {
            assert!(
                m.set(ControlId::Profile, ControlValue::Text(bad.into()))
                    .is_err(),
                "{bad}"
            );
        }
        assert_eq!(profile_runs(&b), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_second_run_is_refused_while_the_first_runs_and_nothing_is_killed() {
        let (mut m, b, _c, dir) = rig("overrun", &[]);
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        m.overrun = Duration::ZERO;
        std::thread::sleep(Duration::from_millis(2));
        assert!(
            m.tick().unwrap_err().contains("still running"),
            "reported once"
        );
        assert!(m.tick().is_ok(), "quiet afterwards");
        assert!(m.run.is_some(), "the child is not stopped");
        assert!(m.wake().is_some());
        let err = m
            .set(ControlId::Profile, ControlValue::Text("b".into()))
            .unwrap_err();
        assert!(err.contains("still running"), "{err}");
        assert_eq!(starts(&b), 1);
        set_end(&b, Ok(()));
        assert!(m.tick().is_ok());
        assert!(m.run.is_none() && m.wake().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_non_zero_exit_is_reported_and_the_next_run_can_start() {
        let (mut m, b, _c, dir) = rig("exit", &[]);
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        set_end(&b, Err("OpenRGB exited with code 3".into()));
        assert!(m.tick().unwrap_err().contains("code 3"));
        m.reapply().unwrap();
        assert_eq!(starts(&b), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reapply_after_resume_runs_only_when_enabled() {
        let (mut m, b, _c, dir) = rig("resume", &[]);
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        set_end(&b, Ok(()));
        m.tick().unwrap();
        m.reapply().unwrap();
        assert_eq!(starts(&b), 2);
        set_end(&b, Ok(()));
        m.tick().unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(false)).unwrap();
        m.reapply().unwrap();
        assert_eq!(starts(&b), 2, "off: no run");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scan_lists_a_profile_copied_in_later() {
        let (mut m, _b, _c, dir) = rig("scan", &[]);
        assert_eq!(m.snapshot_caps().profiles, ["a", "b"]);
        std::fs::write(dir.join("profiles").join("c.orp"), b"x").unwrap();
        assert_eq!(
            m.snapshot_caps().profiles,
            ["a", "b"],
            "no disk read between scans"
        );
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        assert_eq!(m.snapshot_caps().profiles, ["a", "b", "c"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_profile_link_leading_outside_the_folder_is_refused() {
        let (_m, _b, _c, dir) = rig("link", &[]);
        let outside = dir.join("outside.orp");
        std::fs::write(&outside, b"x").unwrap();
        let link = dir.join("profiles").join("ln.orp");
        if std::os::windows::fs::symlink_file(&outside, &link).is_err() {
            eprintln!("skipped: creating a file link needs developer mode or admin");
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        let err = config::profile_path(&dir.join("profiles"), "ln").unwrap_err();
        assert!(err.contains("outside"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn start_while_off_lists_the_blockers_without_failing_or_running() {
        let (m, b, _c, dir) = rig("off-blockers", &["LightingService", "AsusAuraSvc"]);
        assert_eq!(m.snapshot_caps().modes, ["AsusAuraSvc", "LightingService"]);
        assert_eq!(starts(&b), 0);
        assert_eq!(m.controls()[0].value, ControlValue::Bool(false));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scan_refreshes_both_the_profiles_and_the_blockers() {
        let (mut m, _b, conflicts, dir) = rig("scan-both", &[]);
        std::fs::write(dir.join("profiles").join("c.orp"), b"x").unwrap();
        conflicts
            .state()
            .running_services
            .push("CorsairHelper".into());
        assert!(m.snapshot_caps().modes.is_empty(), "no read between scans");
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        assert_eq!(m.snapshot_caps().profiles, ["a", "b", "c"]);
        assert_eq!(m.snapshot_caps().modes, ["CorsairHelper"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn take_control_stops_the_services_and_dynamic_lighting_then_unblocks_a_run() {
        let (mut m, b, conflicts, dir) = rig("take", &["LightingService", "AsusAuraSvc"]);
        conflicts.state().dynamic_lighting = DynamicLightingState::On;
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.set(ControlId::TakeControl, ControlValue::Bool(true))
            .unwrap();
        {
            let s = conflicts.state();
            assert_eq!(s.stopped_calls, ["AsusAuraSvc", "LightingService"]);
            assert_eq!(s.dl_writes, [false]);
        }
        assert!(m.snapshot_caps().modes.is_empty());
        let on_disk = saved(&dir);
        assert_eq!(on_disk.stopped_services, ["AsusAuraSvc", "LightingService"]);
        assert!(on_disk.disabled_dynamic_lighting);
        assert_eq!(
            held(&m),
            ControlValue::Text("AsusAuraSvc,LightingService,Windows Dynamic Lighting".into())
        );
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        assert_eq!(starts(&b), 1, "the run is no longer refused");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn revert_restarts_in_reverse_order_and_turns_dynamic_lighting_back_on() {
        let (mut m, b, conflicts, dir) = rig("revert", &["LightingService", "AsusAuraSvc"]);
        conflicts.state().dynamic_lighting = DynamicLightingState::On;
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.set(ControlId::TakeControl, ControlValue::Bool(true))
            .unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        assert_eq!(starts(&b), 1);
        assert!(
            m.set(ControlId::TakeControl, ControlValue::Bool(false))
                .unwrap_err()
                .contains("still running"),
            "never restart vendor services while OpenRGB writes to the bus"
        );
        set_end(&b, Ok(()));
        m.tick().unwrap();
        m.set(ControlId::TakeControl, ControlValue::Bool(false))
            .unwrap();
        assert_eq!(m.controls()[0].value, ControlValue::Bool(false));
        {
            let s = conflicts.state();
            assert_eq!(s.started_calls, ["LightingService", "AsusAuraSvc"]);
            assert_eq!(s.dl_writes, [false, true]);
            assert_eq!(s.dynamic_lighting, DynamicLightingState::On);
        }
        let on_disk = saved(&dir);
        assert!(on_disk.stopped_services.is_empty());
        assert!(!on_disk.disabled_dynamic_lighting);
        assert_eq!(held(&m), ControlValue::Text(String::new()));
        assert_eq!(
            m.snapshot_caps().modes,
            ["AsusAuraSvc", "LightingService", "Windows Dynamic Lighting"],
            "back where they were"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_partial_stop_failure_still_keeps_what_stopped_for_a_revert() {
        let (mut m, _b, conflicts, dir) = rig("partial", &["AsusAuraSvc", "LightingService"]);
        conflicts.state().fail_stop = vec!["LightingService".into()];
        let err = m
            .set(ControlId::TakeControl, ControlValue::Bool(true))
            .unwrap_err();
        assert!(err.contains("LightingService"), "{err}");
        assert_eq!(saved(&dir).stopped_services, ["AsusAuraSvc"]);
        assert_eq!(m.snapshot_caps().modes, ["LightingService"]);
        conflicts.state().fail_stop.clear();
        m.set(ControlId::TakeControl, ControlValue::Bool(false))
            .unwrap();
        assert_eq!(conflicts.state().started_calls, ["AsusAuraSvc"]);
        assert!(saved(&dir).stopped_services.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn uncertain_stop_keeps_service_saved_so_revert_restarts_it() {
        let (mut m, _b, conflicts, dir) = rig("uncertain-stop", &["LightingService"]);
        conflicts.state().fail_stop_uncertain = vec!["LightingService".into()];
        let err = m
            .set(ControlId::TakeControl, ControlValue::Bool(true))
            .unwrap_err();
        assert!(err.contains("did not stop"), "{err}");
        assert_eq!(
            saved(&dir).stopped_services,
            ["LightingService"],
            "service persisted before stop must stay saved when outcome is uncertain (Opus N4)"
        );
        // Reverting while STOP_PENDING must FAIL and KEEP the service saved (Opus 2).
        let err = m
            .set(ControlId::TakeControl, ControlValue::Bool(false))
            .unwrap_err();
        assert!(err.contains("still stopping"), "{err}");
        assert_eq!(saved(&dir).stopped_services, ["LightingService"]);
        // Once the service finishes stopping, Revert restarts it and clears `rgb.toml`.
        {
            let mut s = conflicts.state();
            s.stop_pending.clear();
            s.running_services.clear();
        }
        m.set(ControlId::TakeControl, ControlValue::Bool(false))
            .unwrap();
        assert_eq!(
            conflicts.state().started_calls.last().map(String::as_str),
            Some("LightingService")
        );
        assert!(
            conflicts
                .state()
                .running_services
                .contains(&"LightingService".into())
        );
        assert!(saved(&dir).stopped_services.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dynamic_lighting_is_persisted_before_disabling_and_reverted_on_failure() {
        let (mut m, _b, conflicts, dir) = rig("dl-order", &[]);
        conflicts.state().dynamic_lighting = DynamicLightingState::On;
        conflicts.state().fail_dl = true;
        let err = m
            .set(ControlId::TakeControl, ControlValue::Bool(true))
            .unwrap_err();
        assert!(err.contains("Dynamic Lighting"), "{err}");
        assert!(!saved(&dir).disabled_dynamic_lighting);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_save_before_stop_never_stops_the_service() {
        let (mut m, _b, conflicts, dir) = rig("save-fail", &["LightingService"]);
        // Replace rgb.toml with a directory so `config::save` fails before `stop_service` is called.
        let cfg_path = dir.join("rgb.toml");
        let _ = std::fs::remove_file(&cfg_path);
        std::fs::create_dir_all(&cfg_path).unwrap();
        let err = m
            .set(ControlId::TakeControl, ControlValue::Bool(true))
            .unwrap_err();
        assert!(!err.is_empty());
        assert!(
            conflicts.state().stopped_calls.is_empty(),
            "must never stop a service if rgb.toml could not be saved first (Opus N4)"
        );
        assert!(
            conflicts
                .state()
                .running_services
                .contains(&"LightingService".into())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_partial_revert_failure_keeps_only_the_service_not_restored() {
        let (mut m, _b, conflicts, dir) = rig("revert-fail", &["AsusAuraSvc", "LightingService"]);
        m.set(ControlId::TakeControl, ControlValue::Bool(true))
            .unwrap();
        conflicts.state().fail_start = vec!["AsusAuraSvc".into()];
        let err = m
            .set(ControlId::TakeControl, ControlValue::Bool(false))
            .unwrap_err();
        assert!(err.contains("AsusAuraSvc"), "{err}");
        assert_eq!(saved(&dir).stopped_services, ["AsusAuraSvc"]);
        assert_eq!(held(&m), ControlValue::Text("AsusAuraSvc".into()));
        assert_eq!(
            conflicts.state().started_calls,
            ["LightingService", "AsusAuraSvc"]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unreadable_scan_stops_nothing_and_refuses_a_run() {
        let (mut m, b, conflicts, dir) = rig("fail-closed", &["LightingService"]);
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        conflicts.state().fail_scan = true;
        assert!(
            m.set(ControlId::TakeControl, ControlValue::Bool(true))
                .is_err()
        );
        assert!(conflicts.state().stopped_calls.is_empty());
        assert!(conflicts.state().dl_writes.is_empty());
        let err = m
            .set(ControlId::Enable, ControlValue::Bool(true))
            .unwrap_err();
        assert!(err.contains("cannot list the services"), "{err}");
        assert_eq!(starts(&b), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rgb_all_sets_scope_saves_and_applies_only_when_enabled() {
        let (mut m, b, _c, dir) = rig("all", &[]);
        m.set(
            ControlId::RgbAll,
            ControlValue::Text("static,ff0000,50".into()),
        )
        .unwrap();
        let on_disk = saved(&dir);
        assert_eq!(on_disk.scope, Scope::All);
        assert_eq!(
            (
                on_disk.all_mode.as_str(),
                on_disk.all_color.as_str(),
                on_disk.all_brightness
            ),
            ("static", "FF0000", 50)
        );
        assert_eq!(m.controls()[3].value, ControlValue::Text("all".into()));
        assert_eq!(starts(&b), 0, "disabled: nothing runs");
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        assert_eq!(
            b.starts.lock().unwrap().clone(),
            [RgbAction::All {
                mode: "static".into(),
                color: "FF0000".into(),
                brightness: 50
            }]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rgb_all_does_not_spawn_while_a_conflict_holds_the_lights() {
        let (mut m, b, _c, dir) = rig("all-conflict", &["LightingService"]);
        m.set(ControlId::Enable, ControlValue::Bool(true))
            .unwrap_err();
        let err = m
            .set(
                ControlId::RgbAll,
                ControlValue::Text("static,ff0000,50".into()),
            )
            .unwrap_err();
        assert!(err.contains("LightingService"), "{err}");
        assert_eq!(starts(&b), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scan_lists_controllers_when_clear_and_keeps_saved_settings() {
        let (mut m, b, _c, dir) = rig("scan-devices", &[]);
        *b.detected.lock().unwrap() = vec![
            detected(0, "Board", &["Direct", "Static"]),
            detected(1, "RAM", &["Static", "Off"]),
        ];
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        assert_eq!(list_calls(&b), 1);
        let caps = m.snapshot_caps();
        let first = &caps.lighting[0];
        assert_eq!(
            (first.mode.as_str(), first.color.as_str(), first.brightness),
            ("Static", "3ECF8E", 100)
        );
        m.set(
            ControlId::RgbDevice,
            ControlValue::Text("0,direct,FF0000,80".into()),
        )
        .unwrap();
        *b.detected.lock().unwrap() = vec![
            detected(0, "Board", &["Direct", "Static"]),
            detected(2, "New", &["Custom"]),
        ];
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        assert_eq!(list_calls(&b), 2);
        let devices = saved(&dir).devices;
        assert_eq!(devices.len(), 2, "the RAM stick is gone");
        assert_eq!(
            (
                devices[0].index,
                devices[0].mode.as_str(),
                devices[0].color.as_str(),
                devices[0].brightness
            ),
            (0, "Direct", "FF0000", 80),
            "saved setting kept with canonical casing after a rescan"
        );
        assert_eq!(
            (
                devices[1].index,
                devices[1].mode.as_str(),
                devices[1].color.as_str()
            ),
            (2, "Custom", "3ECF8E")
        );
        assert_eq!(m.snapshot_caps().lighting.len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn all_scope_maps_modes_per_device_when_controllers_are_known() {
        let (mut m, b, _c, dir) = rig("all-resolved", &[]);
        *b.detected.lock().unwrap() = vec![
            detected(0, "Corsair DDR5", &["Direct", "Custom", "Rainbow"]),
            detected(
                1,
                "ASUS Board",
                &["Direct", "Off", "Static", "Breathing", "Rainbow"],
            ),
            detected(2, "ROG Omni", &["Direct", "Autonomous"]),
        ];
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        // Default all_mode is "static" -> Direct on Corsair, Static on ASUS, Direct on ROG Omni.
        assert_eq!(
            b.starts.lock().unwrap().last().cloned(),
            Some(RgbAction::PerDevice(vec![
                DeviceApply {
                    index: 0,
                    mode: "Direct".into(),
                    color: "3ECF8E".into(),
                    brightness: 100,
                },
                DeviceApply {
                    index: 1,
                    mode: "Static".into(),
                    color: "3ECF8E".into(),
                    brightness: 100,
                },
                DeviceApply {
                    index: 2,
                    mode: "Direct".into(),
                    color: "3ECF8E".into(),
                    brightness: 100,
                },
            ]))
        );
        set_end(&b, Ok(()));
        m.tick().unwrap();
        // Off -> Direct(000000) on Corsair, Off on ASUS, Direct(000000) on ROG Omni.
        m.set(
            ControlId::RgbAll,
            ControlValue::Text("off,3ECF8E,100".into()),
        )
        .unwrap();
        assert_eq!(
            b.starts.lock().unwrap().last().cloned(),
            Some(RgbAction::PerDevice(vec![
                DeviceApply {
                    index: 0,
                    mode: "Direct".into(),
                    color: "000000".into(),
                    brightness: 0,
                },
                DeviceApply {
                    index: 1,
                    mode: "Off".into(),
                    color: "3ECF8E".into(),
                    brightness: 100,
                },
                DeviceApply {
                    index: 2,
                    mode: "Direct".into(),
                    color: "000000".into(),
                    brightness: 0,
                },
            ]))
        );
        set_end(&b, Ok(()));
        m.tick().unwrap();
        // Rainbow -> Rainbow on Corsair & ASUS, Autonomous on ROG Omni.
        m.set(
            ControlId::RgbAll,
            ControlValue::Text("rainbow,FFFFFF,80".into()),
        )
        .unwrap();
        assert_eq!(
            b.starts.lock().unwrap().last().cloned(),
            Some(RgbAction::PerDevice(vec![
                DeviceApply {
                    index: 0,
                    mode: "Rainbow".into(),
                    color: "FFFFFF".into(),
                    brightness: 80,
                },
                DeviceApply {
                    index: 1,
                    mode: "Rainbow".into(),
                    color: "FFFFFF".into(),
                    brightness: 80,
                },
                DeviceApply {
                    index: 2,
                    mode: "Autonomous".into(),
                    color: "FFFFFF".into(),
                    brightness: 80,
                },
            ]))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn all_scope_auto_scans_when_modes_are_missing_and_upgrades_stale_config() {
        let (mut m, b, _c, dir) = rig("auto-scan", &[]);
        // Simulate an older rgb.toml that had devices with empty `modes` and invalid `"static"`.
        m.cfg.devices = vec![
            SavedDevice {
                index: 0,
                name: "Corsair DDR5".into(),
                modes: Vec::new(),
                mode: "static".into(),
                color: "FFFFFF".into(),
                brightness: 100,
                ..SavedDevice::default()
            },
            SavedDevice {
                index: 1,
                name: "ROG Omni".into(),
                modes: Vec::new(),
                mode: "static".into(),
                color: "38BDF8".into(),
                brightness: 100,
                ..SavedDevice::default()
            },
        ];
        *b.detected.lock().unwrap() = vec![
            detected(0, "Corsair DDR5", &["Direct", "Custom", "Rainbow"]),
            detected(1, "ROG Omni", &["Direct", "Autonomous"]),
        ];
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        assert_eq!(list_calls(&b), 1, "auto-scanned missing modes");
        assert_eq!(
            b.starts.lock().unwrap().last().cloned(),
            Some(RgbAction::PerDevice(vec![
                DeviceApply {
                    index: 0,
                    mode: "Direct".into(),
                    color: "3ECF8E".into(),
                    brightness: 100,
                },
                DeviceApply {
                    index: 1,
                    mode: "Direct".into(),
                    color: "3ECF8E".into(),
                    brightness: 100,
                },
            ]))
        );
        // Saved per-device modes were upgraded off stale "static" too.
        assert_eq!(m.snapshot_caps().lighting[0].mode, "Direct");
        assert_eq!(m.snapshot_caps().lighting[1].mode, "Direct");
        // Next Apply uses the cached modes without scanning again.
        set_end(&b, Ok(()));
        m.tick().unwrap();
        m.set(
            ControlId::RgbAll,
            ControlValue::Text("static,FFFFFF,100".into()),
        )
        .unwrap();
        assert_eq!(list_calls(&b), 1, "cached modes reused");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scan_never_lists_devices_while_a_conflict_or_an_unreadable_scan_holds_the_buses() {
        let (mut m, b, _c, dir) = rig("scan-conflict", &["LightingService"]);
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        assert_eq!(list_calls(&b), 0);
        let _ = std::fs::remove_dir_all(dir);

        let (mut m, b, conflicts, dir) = rig("scan-unreadable", &[]);
        conflicts.state().fail_scan = true;
        assert!(m.set(ControlId::Scan, ControlValue::Bool(true)).is_err());
        assert_eq!(list_calls(&b), 0);
        let _ = std::fs::remove_dir_all(dir);

        let (mut m, b, _c, dir) = rig("scan-running", &[]);
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        assert_eq!(list_calls(&b), 0, "a run is still going");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scan_without_openrgb_is_quiet_while_off_and_loud_for_per_device() {
        let (mut m, b, _c, dir) = rig("no-openrgb", &[]);
        *b.fail_list.lock().unwrap() = Some(NOT_INSTALLED.to_owned());
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        m.set(ControlId::RgbScope, ControlValue::Text("per_device".into()))
            .unwrap();
        let err = m
            .set(ControlId::Scan, ControlValue::Bool(true))
            .unwrap_err();
        assert!(err.contains("not installed"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn per_device_needs_a_detected_device_and_refuses_an_unknown_index() {
        let (mut m, b, _c, dir) = rig("per-device", &[]);
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        set_end(&b, Ok(()));
        m.tick().unwrap();
        let err = m
            .set(ControlId::RgbScope, ControlValue::Text("per_device".into()))
            .unwrap_err();
        assert!(err.contains("no RGB devices detected"), "{err}");

        *b.detected.lock().unwrap() = vec![
            detected(0, "Board", &["Static"]),
            detected(1, "RAM", &["Static"]),
        ];
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        let err = m
            .set(
                ControlId::RgbDevice,
                ControlValue::Text("7,static,00FF00,40".into()),
            )
            .unwrap_err();
        assert!(err.contains("no RGB device 7"), "{err}");

        m.set(
            ControlId::RgbDevice,
            ControlValue::Text("1,static,00FF00,40,,".into()),
        )
        .unwrap();
        assert_eq!(saved(&dir).scope, Scope::PerDevice);
        assert!(
            m.set(
                ControlId::RgbDevice,
                ControlValue::Text("1,static,00FF00,40,50,".into())
            )
            .unwrap_err()
            .contains("not supported")
        );
        assert!(
            m.set(
                ControlId::RgbDevice,
                ControlValue::Text("1,static,00FF00,40,,clockwise".into())
            )
            .unwrap_err()
            .contains("not supported")
        );
        // Clearing stale speed/direction on both 6-part empty and 4-part forms.
        set_end(&b, Ok(()));
        m.tick().unwrap();
        m.cfg.devices[1].speed = Some(50);
        m.cfg.devices[1].direction = Some(sysvane_wire::RgbDirection::Clockwise);
        m.set(
            ControlId::RgbDevice,
            ControlValue::Text("1,static,00FF00,40,,".into()),
        )
        .unwrap();
        assert_eq!(m.snapshot_caps().lighting[1].speed, None);
        assert_eq!(m.snapshot_caps().lighting[1].direction, None);

        set_end(&b, Ok(()));
        m.tick().unwrap();
        m.cfg.devices[1].speed = Some(75);
        m.cfg.devices[1].direction = Some(sysvane_wire::RgbDirection::Left);
        m.set(
            ControlId::RgbDevice,
            ControlValue::Text("1,static,00FF00,40".into()),
        )
        .unwrap();
        assert_eq!(m.snapshot_caps().lighting[1].speed, None);
        assert_eq!(m.snapshot_caps().lighting[1].direction, None);
        assert_eq!(
            b.starts.lock().unwrap().last().cloned(),
            Some(RgbAction::PerDevice(vec![
                DeviceApply {
                    index: 0,
                    mode: "Static".into(),
                    color: "3ECF8E".into(),
                    brightness: 100
                },
                DeviceApply {
                    index: 1,
                    mode: "static".into(),
                    color: "00FF00".into(),
                    brightness: 40
                },
            ]))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rgb_zone_updates_and_enforces_mode_capabilities() {
        use config::SavedZone;
        use sysvane_wire::RgbModeCaps;
        let (mut m, b, _c, dir) = rig("zones", &[]);
        m.cfg.devices = vec![SavedDevice {
            index: 0,
            name: "ASUS B850M (fake)".into(),
            modes: vec!["Static".into(), "Rainbow".into()],
            mode: "Static".into(),
            color: "3ECF8E".into(),
            brightness: 100,
            speed: None,
            direction: None,
            mode_caps: vec![
                RgbModeCaps {
                    mode: "Static".into(),
                    color: true,
                    speed: false,
                    direction: false,
                    brightness: true,
                    per_zone: true,
                },
                RgbModeCaps {
                    mode: "Rainbow".into(),
                    color: false,
                    speed: true,
                    direction: true,
                    brightness: true,
                    per_zone: true,
                },
            ],
            zones: vec![SavedZone {
                index: 1,
                name: "Gen2 ARGB 1".into(),
                led_count: 32,
                mode: "Static".into(),
                color: "3ECF8E".into(),
                speed: None,
                direction: None,
                brightness: 100,
            }],
        }];
        assert!(
            m.set(
                ControlId::RgbZone,
                ControlValue::Text("0,1,Static,FFFFFF,80,50,".into())
            )
            .is_err(),
            "Static does not support speed"
        );
        assert!(
            m.set(
                ControlId::RgbZone,
                ControlValue::Text("0,9,Static,FFFFFF,80,,".into())
            )
            .is_err(),
            "unknown zone index"
        );
        let err = m
            .set(
                ControlId::RgbZone,
                ControlValue::Text("0,1,Bogus,FF0000,50,99,left".into()),
            )
            .unwrap_err();
        assert!(
            err.to_lowercase().contains("bogus") || err.to_lowercase().contains("mode"),
            "{err}"
        );
        m.cfg.enabled = true;
        m.cfg.scope = Scope::All;
        let err = m
            .set(
                ControlId::RgbZone,
                ControlValue::Text("0,1,Rainbow,3ECF8E,70,40,clockwise".into()),
            )
            .unwrap_err();
        assert!(
            err.contains("not supported") || err.contains("per-zone"),
            "{err}"
        );
        assert_eq!(m.cfg.scope, Scope::All);
        assert_eq!(m.snapshot_caps().lighting[0].zones[0].mode, "Static");
        assert_eq!(starts(&b), 0, "backend must not be called");
        let _ = std::fs::remove_dir_all(dir);
    }
}
