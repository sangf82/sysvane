//! The scheduled task that starts the core with administrator rights. Windows does not show a UAC
//! prompt for it, and a Run key cannot start an elevated exe at all. The installer registers the task
//! once (that needs admin). "Start with Windows" adds or removes its logon trigger.

use crate::system::win::hidden;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use sysvane_wire::{
    CORE_TASK, REGISTER_EXIT_DATA_DIR, REGISTER_EXIT_ERROR, REGISTER_EXIT_UNSAFE_EXE,
};

const REPARSE_POINT: u32 = 0x400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegisterError {
    UnsafeExe(String),
    DataDir(String),
    Other(String),
}

impl RegisterError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Other(_) => REGISTER_EXIT_ERROR,
            Self::DataDir(_) => REGISTER_EXIT_DATA_DIR,
            Self::UnsafeExe(_) => REGISTER_EXIT_UNSAFE_EXE,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::UnsafeExe(m) | Self::DataDir(m) | Self::Other(m) => m,
        }
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn task_xml(exe: &str, user: &str, autostart: bool) -> String {
    let trigger = if autostart {
        format!(
            "<Triggers><LogonTrigger><UserId>{}</UserId></LogonTrigger></Triggers>",
            xml_escape(user)
        )
    } else {
        String::new()
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts the SysVane core with administrator rights.</Description></RegistrationInfo>
  {trigger}
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Hidden>true</Hidden>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command></Exec></Actions>
</Task>"#,
        user = xml_escape(user),
        exe = xml_escape(exe),
    )
}

fn schtasks(args: &[&str]) -> Result<String, String> {
    let out = hidden("schtasks")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Resolves the machine's Program Files folder via Known Folders, never from environment variables.
fn program_files_dir() -> Result<PathBuf, String> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};
    let mut raw = std::ptr::null_mut();
    // SAFETY: `FOLDERID_ProgramFiles` is a valid static GUID; `raw` is freed once with `CoTaskMemFree`.
    let hr =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, std::ptr::null_mut(), &mut raw) };
    if hr != 0 || raw.is_null() {
        return Err(format!("cannot locate Program Files (0x{hr:08X})"));
    }
    // SAFETY: `raw` is a NUL-terminated UTF-16 string allocated by `SHGetKnownFolderPath`.
    let path = unsafe {
        let len = (0..).take_while(|i| *raw.add(*i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw.cast());
        PathBuf::from(text)
    };
    Ok(path)
}

fn component_key(c: Component<'_>) -> String {
    c.as_os_str().to_string_lossy().to_lowercase()
}

/// Ensures `exe` sits strictly inside `program_files` (component comparison, no `..`), is a regular file,
/// and has no junction or symlink anywhere from `program_files` down to `exe`.
fn path_inside_no_links(exe: &Path, program_files: &Path) -> Result<(), String> {
    let pf_parts: Vec<Component<'_>> = program_files.components().collect();
    let exe_parts: Vec<Component<'_>> = exe.components().collect();
    let valid_root = |parts: &[Component<'_>]| {
        matches!(
            parts.first(),
            Some(Component::Prefix(_) | Component::RootDir)
        ) && !parts
            .iter()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
    };
    if !valid_root(&pf_parts) || !valid_root(&exe_parts) {
        return Err(format!(
            "{} is not a normalized path inside Program Files",
            exe.display()
        ));
    }
    if exe_parts.len() <= pf_parts.len()
        || pf_parts
            .iter()
            .zip(exe_parts.iter())
            .any(|(a, b)| component_key(*a) != component_key(*b))
    {
        return Err(format!(
            "{} must be installed inside {} to register the elevated task",
            exe.display(),
            program_files.display()
        ));
    }
    let mut cur = PathBuf::new();
    for (idx, part) in exe_parts.iter().enumerate() {
        cur.push(part.as_os_str());
        if idx + 1 < pf_parts.len() {
            continue;
        }
        let meta = std::fs::symlink_metadata(&cur)
            .map_err(|e| format!("cannot inspect {}: {e}", cur.display()))?;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return Err(format!("{} contains a link or junction", cur.display()));
        }
        if idx + 1 == exe_parts.len() {
            if !meta.is_file() {
                return Err(format!("{} is not a regular file", cur.display()));
            }
        } else if !meta.is_dir() {
            return Err(format!("{} is not a folder", cur.display()));
        }
    }
    Ok(())
}

fn validate_register_exe(
    exe: &Path,
    program_files: &Path,
    is_trusted_file: impl FnOnce(&Path) -> bool,
) -> Result<(), RegisterError> {
    path_inside_no_links(exe, program_files).map_err(RegisterError::UnsafeExe)?;
    if !is_trusted_file(exe) {
        return Err(RegisterError::UnsafeExe(format!(
            "{} is not owned by an administrator or SYSTEM",
            exe.display()
        )));
    }
    Ok(())
}

fn resolve_autostart(has_flag: bool, existing: bool) -> bool {
    has_flag || existing
}

/// Registers (or replaces) the task for the current user, pointing at this exe. Needs administrator rights.
pub fn register(autostart: bool) -> Result<(), String> {
    register_checked(autostart).map_err(|e| e.message().to_owned())
}

fn register_checked(autostart: bool) -> Result<(), RegisterError> {
    use std::io::Write;
    if !crate::ipc::access::is_elevated() {
        return Err(RegisterError::Other(
            "administrator rights are required to register the core task".into(),
        ));
    }
    let exe = std::env::current_exe().map_err(|e| RegisterError::Other(e.to_string()))?;
    let pf = program_files_dir().map_err(RegisterError::UnsafeExe)?;
    validate_register_exe(&exe, &pf, crate::system::trust::trusted_file)?;
    // Preserve the quarantine marker so the core process can show the one-time notice after install/repair.
    crate::system::trust::prepare_data_keep_marker();
    if let Some(why) = crate::system::trust::refusal() {
        return Err(RegisterError::DataDir(why));
    }
    let cfg = crate::modules::config::dir();
    if !cfg.exists() {
        return Err(RegisterError::DataDir(format!(
            "{} does not exist",
            cfg.display()
        )));
    }
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    );
    let xml = task_xml(&exe.display().to_string(), &user, autostart);
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = cfg.join(format!(
        "sysvane-core-task-{}-{nanos}.xml",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| RegisterError::DataDir(e.to_string()))?;
    let wrote = file.write_all(&bytes).and_then(|_| file.flush());
    drop(file);
    let done = match wrote {
        Ok(()) => schtasks(&[
            "/create",
            "/tn",
            CORE_TASK,
            "/xml",
            &path.display().to_string(),
            "/f",
        ]),
        Err(e) => Err(e.to_string()),
    };
    let _ = std::fs::remove_file(&path);
    done.map(drop).map_err(RegisterError::Other)
}

pub fn unregister() -> Result<(), String> {
    schtasks(&["/delete", "/tn", CORE_TASK, "/f"]).map(drop)
}

/// Whether the task starts at logon. False when there is no task.
pub fn autostart_enabled() -> bool {
    schtasks(&["/query", "/tn", CORE_TASK, "/xml"]).is_ok_and(|xml| xml.contains("<LogonTrigger"))
}

/// Entry point of `Mode::RegisterTask`, run elevated by the installer or repair button.
/// Pass `--autostart` to turn on the logon trigger; otherwise preserves the existing task's setting.
pub fn run_register() {
    let has_flag = std::env::args().any(|a| a == "--autostart");
    let autostart = resolve_autostart(has_flag, autostart_enabled());
    let result = register_checked(autostart);
    report_exit("register the core task", &result);
}

/// Entry point of `Mode::UnregisterTask`, run elevated by the uninstaller.
/// Never initializes the log, so uninstalling never quarantines or recreates `%ProgramData%\SysVane`.
pub fn run_unregister() {
    if let Err(e) = unregister() {
        eprintln!("remove the core task: {e}");
        std::process::exit(REGISTER_EXIT_ERROR);
    }
}

/// The installer and elevated launcher read the exit code; the log keeps the reason when trusted.
fn report_exit(what: &str, result: &Result<(), RegisterError>) {
    crate::system::log::init_keep_marker();
    match result {
        Ok(()) => crate::system::log::info(&format!("{what}: done")),
        Err(e) => {
            let line = format!("{what}: {}", e.message());
            crate::system::log::error(&line);
            // When the data folder is untrusted the log stays closed, so stderr still helps installer logs.
            eprintln!("{line}");
            std::process::exit(e.exit_code());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn temp_root(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("sysvane-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn task_runs_the_exe_elevated_and_autostart_is_only_the_logon_trigger() {
        let off = task_xml(r"C:\R&D\sysvane-core.exe", r"PC\me", false);
        assert!(off.contains(r"C:\R&amp;D\sysvane-core.exe"));
        assert!(off.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(!off.contains("<Triggers"));
        assert!(
            !off.contains("<Arguments>"),
            "the task starts the core itself, not a worker"
        );
        let on = task_xml(r"C:\sysvane-core.exe", r"PC\me", true);
        assert!(on.contains("<LogonTrigger><UserId>PC\\me</UserId></LogonTrigger>"));
    }

    #[test]
    fn register_exit_codes_match_wire_contract() {
        assert_eq!(
            RegisterError::Other("x".into()).exit_code(),
            REGISTER_EXIT_ERROR
        );
        assert_eq!(
            RegisterError::DataDir("x".into()).exit_code(),
            REGISTER_EXIT_DATA_DIR
        );
        assert_eq!(
            RegisterError::UnsafeExe("x".into()).exit_code(),
            REGISTER_EXIT_UNSAFE_EXE
        );
    }

    #[test]
    fn resolve_autostart_preserves_existing_setting() {
        assert!(!resolve_autostart(false, false));
        assert!(resolve_autostart(false, true));
        assert!(resolve_autostart(true, false));
        assert!(resolve_autostart(true, true));
    }

    #[test]
    fn validate_register_exe_checks_program_files_boundaries_and_owner() {
        let root = temp_root("pf");
        let pf = root.join("Program Files");
        let app = pf.join("SysVane");
        std::fs::create_dir_all(&app).unwrap();
        let inside = app.join("sysvane-core.exe");
        std::fs::write(&inside, b"exe").unwrap();

        let evil_dir = root.join("Program Files Evil").join("SysVane");
        std::fs::create_dir_all(&evil_dir).unwrap();
        let evil = evil_dir.join("sysvane-core.exe");
        std::fs::write(&evil, b"exe").unwrap();

        let outside = root.join("target").join("sysvane-core.exe");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        std::fs::write(&outside, b"exe").unwrap();

        // Inside Program Files + trusted owner -> OK.
        assert_eq!(validate_register_exe(&inside, &pf, |_| true), Ok(()));
        // Inside Program Files + untrusted owner -> UnsafeExe.
        assert_eq!(
            validate_register_exe(&inside, &pf, |_| false)
                .unwrap_err()
                .exit_code(),
            REGISTER_EXIT_UNSAFE_EXE
        );
        // Sibling prefix "Program Files Evil" -> UnsafeExe.
        assert_eq!(
            validate_register_exe(&evil, &pf, |_| true)
                .unwrap_err()
                .exit_code(),
            REGISTER_EXIT_UNSAFE_EXE
        );
        // Completely outside -> UnsafeExe.
        assert_eq!(
            validate_register_exe(&outside, &pf, |_| true)
                .unwrap_err()
                .exit_code(),
            REGISTER_EXIT_UNSAFE_EXE
        );
        // Traversal via ".." -> UnsafeExe.
        let traversal = pf.join("..").join("target").join("sysvane-core.exe");
        assert_eq!(
            validate_register_exe(&traversal, &pf, |_| true)
                .unwrap_err()
                .exit_code(),
            REGISTER_EXIT_UNSAFE_EXE
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn validate_register_exe_refuses_junction_in_path() {
        let root = temp_root("junction");
        let pf = root.join("Program Files");
        let real_app = root.join("real-app");
        std::fs::create_dir_all(&pf).unwrap();
        std::fs::create_dir_all(&real_app).unwrap();
        let real_exe = real_app.join("sysvane-core.exe");
        std::fs::write(&real_exe, b"exe").unwrap();

        let link = pf.join("SysVane");
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(&real_app)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink needs no rights");

        let linked_exe = link.join("sysvane-core.exe");
        let err = validate_register_exe(&linked_exe, &pf, |_| true).unwrap_err();
        assert_eq!(err.exit_code(), REGISTER_EXIT_UNSAFE_EXE);
        assert!(err.message().contains("link"), "{}", err.message());

        let _ = Command::new("cmd")
            .args(["/C", "rmdir"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .output();
        let _ = std::fs::remove_dir_all(&root);
    }
}
