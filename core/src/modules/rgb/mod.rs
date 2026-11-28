//! Lighting through the external OpenRGB program (`openrgb.exe`, GPL-2.0, run as its own process; nothing of
//! it is copied). Off until the owner turns it on (`rgb.toml`, `enabled = false`): while off nothing runs and
//! no conflict is queried. The profile is applied when it is chosen, on start, and again after sleep.
//!
//! Every launch goes through `Rgb::run_profile`, which checks, in order: enabled, no OpenRGB still running,
//! the data folder is trusted, no competing RGB owner holds the buses (`conflicts`), and the profile is
//! listed in the folder. Profile names come from `profiles/`, which the owner fills; the UI never sends a path.
//!
//! The child is polled from `tick` and never killed (`backend`). A child past `OVERRUN` is reported once.

pub mod backend;
pub mod config;
pub mod conflicts;

use crate::modules::Module;
use crate::system::trust;
use backend::{Backend, Run};
use config::Config;
use conflicts::Conflicts;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use sysvane_wire::{Control, ControlId, ControlValue, DeviceId};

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
    run: Option<Box<dyn Run>>,
    started: Instant,
    reported: bool,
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
            run: None,
            started: Instant::now(),
            reported: false,
            overrun: OVERRUN,
        }
    }

    fn save(&self) -> Result<(), String> {
        crate::modules::config::save(&self.config_path, &self.cfg)
    }

    /// Applies the saved profile when enabled and one is chosen; otherwise nothing.
    fn resume(&mut self) -> Result<(), String> {
        if !self.cfg.enabled || self.cfg.profile.is_empty() {
            return Ok(());
        }
        let name = self.cfg.profile.clone();
        self.run_profile(&name)
    }

    /// The one place OpenRGB is launched. See the module doc for the order of checks.
    fn run_profile(&mut self, name: &str) -> Result<(), String> {
        if !self.cfg.enabled {
            return Ok(());
        }
        if self.run.is_some() {
            return Err("OpenRGB is still running".to_owned());
        }
        if let Some(why) = trust::refusal() {
            return Err(format!("the data folder is not trusted: {why}"));
        }
        if let Some(why) = self.conflicts.blocker() {
            return Err(format!("refused: {why}"));
        }
        if !self.stems.iter().any(|s| s == name) {
            return Err(format!(
                "no profile named {name}; copy it in and press Scan"
            ));
        }
        let orp = config::profile_path(&self.folder, name)?;
        self.run = Some(self.backend.start(&orp)?);
        self.started = Instant::now();
        self.reported = false;
        Ok(())
    }

    /// Checks the running child: its outcome once it ends, or one overrun report while it runs long.
    fn poll(&mut self) -> Result<(), String> {
        let Some(run) = self.run.as_mut() else {
            return Ok(());
        };
        if let Some(done) = run.poll() {
            self.run = None;
            self.reported = false;
            return done;
        }
        if !self.reported && self.started.elapsed() > self.overrun {
            self.reported = true;
            return Err("OpenRGB still running after 30 s; not stopped".to_owned());
        }
        Ok(())
    }
}

impl<B: Backend, C: Conflicts> Module for Rgb<B, C> {
    fn id(&self) -> DeviceId {
        self.id
    }

    fn start(&mut self) -> Result<(), String> {
        self.stems = config::discover(&self.folder);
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
        ]
    }

    fn profiles(&self) -> Vec<String> {
        self.stems.clone()
    }

    fn wake(&self) -> Option<Duration> {
        self.run.is_some().then_some(POLL)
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
                self.save()?;
                self.resume()
            }
            (ControlId::Scan, ControlValue::Bool(true)) => {
                self.stems = config::discover(&self.folder);
                Ok(())
            }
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

    /// A module over a temp folder with `a.orp` and `b.orp`, and a fake backend and conflict verdict.
    fn rig(
        name: &str,
        conflict: Option<&str>,
    ) -> (Rgb<FakeBackend, FakeConflicts>, FakeBackend, PathBuf) {
        let dir = std::env::temp_dir().join(format!("sysvane-rgb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("profiles");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.orp"), b"x").unwrap();
        std::fs::write(folder.join("b.orp"), b"x").unwrap();
        let backend = FakeBackend::default();
        let mut m = Rgb::new(
            DeviceId::Rgb,
            backend.clone(),
            FakeConflicts(conflict.map(str::to_owned)),
            dir.join("rgb.toml"),
            folder,
        );
        m.start().unwrap();
        (m, backend, dir)
    }

    fn starts(b: &FakeBackend) -> usize {
        b.starts.lock().unwrap().len()
    }

    fn set_end(b: &FakeBackend, end: Result<(), String>) {
        *b.end.lock().unwrap() = Some(end);
    }

    #[test]
    fn off_by_default_nothing_runs_even_when_a_profile_is_chosen() {
        let (mut m, b, dir) = rig("off", None);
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
        let (mut m, b, dir) = rig("on", None);
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        let ran = b.starts.lock().unwrap().clone();
        assert_eq!(ran.len(), 1);
        assert!(ran[0].ends_with("a.orp"), "{:?}", ran[0]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_conflict_refuses_enable_start_and_reapply() {
        let (mut m, b, dir) = rig("conflict", Some("LightingService is running"));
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
        let (mut m, b, dir) = rig("names", None);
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
        assert_eq!(starts(&b), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_second_run_is_refused_while_the_first_runs_and_nothing_is_killed() {
        let (mut m, b, dir) = rig("overrun", None);
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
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
        let (mut m, b, dir) = rig("exit", None);
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
        set_end(&b, Err("OpenRGB exited with code 3".into()));
        assert!(m.tick().unwrap_err().contains("code 3"));
        m.reapply().unwrap();
        assert_eq!(starts(&b), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reapply_after_resume_runs_only_when_enabled() {
        let (mut m, b, dir) = rig("resume", None);
        m.set(ControlId::Enable, ControlValue::Bool(true)).unwrap();
        m.set(ControlId::Profile, ControlValue::Text("a".into()))
            .unwrap();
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
        let (mut m, _b, dir) = rig("scan", None);
        assert_eq!(m.profiles(), ["a", "b"]);
        std::fs::write(dir.join("profiles").join("c.orp"), b"x").unwrap();
        assert_eq!(m.profiles(), ["a", "b"], "no disk read between scans");
        m.set(ControlId::Scan, ControlValue::Bool(true)).unwrap();
        assert_eq!(m.profiles(), ["a", "b", "c"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_profile_link_leading_outside_the_folder_is_refused() {
        let (_m, _b, dir) = rig("link", None);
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
}
