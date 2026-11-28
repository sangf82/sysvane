//! Runs `openrgb.exe` once per profile and reports how it ended. Nothing here waits or kills: a child that
//! overruns is left running, because a kill can land in the middle of a device write.
//!
//! The executable is one of two fixed install folders, never `PATH` or a user folder. When the core is
//! elevated it must also be owned by SYSTEM or Administrators (`trust::trusted_file`).

use crate::ipc::access::is_elevated;
use crate::system::trust;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub trait Backend: Send + 'static {
    /// Starts OpenRGB on `orp`. The returned run is polled by the owner; it is not waited for here.
    fn start(&self, orp: &Path) -> Result<Box<dyn Run>, String>;
}

pub trait Run: Send {
    /// None while the process is still running; the outcome once it has ended.
    fn poll(&mut self) -> Option<Result<(), String>>;
}

/// The real backend: `openrgb.exe --noautoconnect --profile <file>`.
pub struct OpenRgbCli;

impl Backend for OpenRgbCli {
    fn start(&self, orp: &Path) -> Result<Box<dyn Run>, String> {
        let exe = locate()?;
        if is_elevated() && !trust::trusted_file(&exe) {
            return Err("OpenRGB is not owned by an administrator; refused".to_owned());
        }
        let child = Command::new(&exe)
            .args(["--noautoconnect", "--profile"])
            .arg(orp)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("cannot start OpenRGB: {e}"))?;
        Ok(Box::new(Proc(child)))
    }
}

/// The installed `openrgb.exe`, from the two fixed folders only. A link is not accepted.
fn locate() -> Result<PathBuf, String> {
    let roots = [
        std::env::var_os("ProgramFiles")
            .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from),
        std::env::var_os("ProgramFiles(x86)")
            .map_or_else(|| PathBuf::from(r"C:\Program Files (x86)"), PathBuf::from),
    ];
    roots
        .iter()
        .map(|r| r.join("OpenRGB").join("openrgb.exe"))
        .find(|p| {
            // The folder must be a real folder too: a junction there would send the exe anywhere.
            let folder_ok = p
                .parent()
                .and_then(|d| std::fs::symlink_metadata(d).ok())
                .is_some_and(|m| {
                    m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                });
            folder_ok && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
        })
        .ok_or_else(|| "OpenRGB 1.0 or later is not installed".to_owned())
}

struct Proc(Child);

impl Run for Proc {
    fn poll(&mut self) -> Option<Result<(), String>> {
        match self.0.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) if status.success() => Some(Ok(())),
            Ok(Some(status)) => Some(Err(match status.code() {
                Some(code) => format!("OpenRGB exited with code {code}"),
                None => "OpenRGB exited without a code".to_owned(),
            })),
            Err(e) => Some(Err(format!("cannot check OpenRGB: {e}"))),
        }
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// The outcome the next poll reports, once. `None` keeps the run going.
    pub type End = Arc<Mutex<Option<Result<(), String>>>>;

    /// Records each start and gives runs that end when the test says so.
    #[derive(Clone, Default)]
    pub struct FakeBackend {
        pub starts: Arc<Mutex<Vec<PathBuf>>>,
        pub end: End,
    }

    impl Backend for FakeBackend {
        fn start(&self, orp: &Path) -> Result<Box<dyn Run>, String> {
            self.starts.lock().unwrap().push(orp.to_path_buf());
            Ok(Box::new(FakeRun(self.end.clone())))
        }
    }

    pub struct FakeRun(End);

    impl Run for FakeRun {
        fn poll(&mut self) -> Option<Result<(), String>> {
            self.0.lock().unwrap().take()
        }
    }
}
