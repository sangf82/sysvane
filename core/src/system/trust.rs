//! The data folder `%ProgramData%\SysVane` and what the elevated core may trust in it. ProgramData lets any user create
//! folders and files, and the folders the core made earlier inherit rights that let any user create entries in them. So
//! a normal user could plant a link (a junction, or a `.tmp` or log file) and make the elevated core write, delete or
//! read through it. When the core is elevated it therefore makes every folder it uses (`SysVane`, `config`, `logs`,
//! `lcd`, `lcd\themes`) exist with an explicit ACL (SYSTEM and Administrators full, Users read and execute only,
//! inheritance cut), re-locks the ones that already exist, and refuses a tree that holds a link or a folder an
//! administrator or SYSTEM does not own. A refusal is kept: nothing is then written to the data folder (see
//! `config::write_atomic` and `log`), and the LCD stays off. (Unelevated, a dev run, there is no privilege boundary to
//! defend: folders are plain and only links are refused.)
//!
//! Re-locking never uses a call that propagates to children: a link a user planted earlier would pass the new ACL on
//! to whatever it points at. Each folder is opened as itself (`FILE_FLAG_OPEN_REPARSE_POINT`), checked through that
//! handle, and its ACL is set on that handle only; its entries are listed after it is locked, so none can appear
//! between the check and the lock.

use crate::ipc::access::is_elevated;
use crate::system::win::wide;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SetKernelObjectSecurity,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo,
    GetFileInformationByHandle, OPEN_EXISTING, READ_CONTROL, SetFileInformationByHandle, WRITE_DAC,
};

const REPARSE_POINT: u32 = 0x400;
const SYSTEM: &str = "S-1-5-18";
const ADMINISTRATORS: &str = "S-1-5-32-544";
/// P: no inheritance from ProgramData. SY and BA full; BU read and execute, for the UI to read the preview.
const LOCKED: &str = "D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
/// The folders under `SysVane` the core uses, parents first.
pub const FOLDERS: [&str; 7] = [
    "config",
    "logs",
    "lcd",
    "lcd/themes",
    "config/monitor",
    "rgb",
    "rgb/profiles",
];
/// shortcut: a tree deeper or wider than this is refused, not walked; raise if a real theme needs it.
const MAX_DEPTH: u32 = 6;
const MAX_ENTRIES: usize = 5000;

/// Why the data folder is not trusted; None while it is, or before `prepare_data` ran.
static REFUSAL: Mutex<Option<String>> = Mutex::new(None);
/// Folder name (e.g. `SysVane.untrusted-20261226-003100`) if this process moved an untrusted folder aside.
static QUARANTINED: Mutex<Option<String>> = Mutex::new(None);
/// Quarantine runs at most once per process startup.
static QUARANTINE_TRIED: AtomicBool = AtomicBool::new(false);

pub fn refusal() -> Option<String> {
    REFUSAL.lock().ok()?.clone()
}

pub fn quarantined() -> Option<String> {
    QUARANTINED.lock().ok()?.clone()
}

fn ownership_error(path: &Path) -> String {
    format!(
        "{} is not owned by an administrator or SYSTEM (likely created by an earlier non-admin run). Back up or remove it once in an elevated terminal or File Explorer, then restart SysVane as administrator.",
        path.display()
    )
}

fn stamp_compact(now: SystemTime) -> String {
    let (y, mo, d, h, mi, s) = crate::system::log::civil_utc(now);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// Resolves the machine's ProgramData folder via Known Folders, never from environment variables.
fn program_data_dir() -> Result<PathBuf, String> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath};
    let mut raw = std::ptr::null_mut();
    // SAFETY: `FOLDERID_ProgramData` is a valid static GUID; `raw` is freed once with `CoTaskMemFree`.
    let hr =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, std::ptr::null_mut(), &mut raw) };
    if hr != 0 || raw.is_null() {
        return Err(format!("cannot locate ProgramData (0x{hr:08X})"));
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

pub fn data_dir() -> PathBuf {
    if is_elevated()
        && let Ok(pd) = program_data_dir()
    {
        return pd.join("SysVane");
    }
    sysvane_wire::data_dir(is_elevated())
}

/// Makes the whole data folder trusted, quarantining an untrusted `%ProgramData%\SysVane` once when
/// elevated, or keeps why not in `refusal`. Called before the log or any settings are opened.
pub fn prepare_data() {
    let elevated = is_elevated();
    let result = if elevated {
        match program_data_dir() {
            Ok(pd) => {
                let root = pd.join("SysVane");
                let stamp = stamp_compact(SystemTime::now());
                prepare_with_quarantine(&root, &FOLDERS, true, &QUARANTINE_TRIED, &stamp, Some(&pd))
            }
            Err(e) => Err(e),
        }
    } else {
        prepare_for(&data_dir(), &FOLDERS, false).map(|()| None)
    };
    match result {
        Ok(moved) => {
            if let Ok(mut r) = REFUSAL.lock() {
                *r = None;
            }
            if let Some(name) = moved
                && let Ok(mut q) = QUARANTINED.lock()
            {
                *q = Some(name);
            }
        }
        Err(e) => {
            if let Ok(mut r) = REFUSAL.lock() {
                *r = Some(e);
            }
        }
    }
}

/// Renames `src` to `dst` through a handle opened with `FILE_FLAG_OPEN_REPARSE_POINT`, never overwriting
/// an existing entry. For a junction or symlink, the link itself is renamed and its target is untouched.
fn rename_no_replace(src: &Path, dst: &Path) -> Result<(), String> {
    let src_w = wide(&src.to_string_lossy());
    // SAFETY: `src_w` is NUL-terminated; `h` is closed on every path.
    let h = unsafe {
        CreateFileW(
            src_w.as_ptr(),
            DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(format!(
            "cannot open {} for quarantine: {}",
            src.display(),
            std::io::Error::last_os_error()
        ));
    }
    let dst_utf16: Vec<u16> = dst.to_string_lossy().encode_utf16().collect();
    let name_offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let name_bytes = dst_utf16.len() * 2;
    let total_bytes = (name_offset + name_bytes).max(size_of::<FILE_RENAME_INFO>());
    // 8-byte aligned buffer for `FILE_RENAME_INFO`; zero-initialized so ReplaceIfExists = FALSE and RootDirectory = NULL.
    let mut aligned = vec![0u64; total_bytes.div_ceil(8)];
    let info = aligned.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let ok = unsafe {
        (*info).FileNameLength = name_bytes as u32;
        std::ptr::copy_nonoverlapping(
            dst_utf16.as_ptr().cast::<u8>(),
            aligned.as_mut_ptr().cast::<u8>().add(name_offset),
            name_bytes,
        );
        SetFileInformationByHandle(
            h,
            FileRenameInfo,
            aligned.as_ptr().cast(),
            total_bytes as u32,
        ) != 0
    };
    let err = std::io::Error::last_os_error();
    // SAFETY: `h` is the handle opened above.
    unsafe { CloseHandle(h) };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "cannot rename {} to {}: {err}",
            src.display(),
            dst.display()
        ))
    }
}

fn prepare_with_quarantine(
    root: &Path,
    folders: &[&str],
    elevated: bool,
    tried: &AtomicBool,
    stamp: &str,
    expected_parent: Option<&Path>,
) -> Result<Option<String>, String> {
    prepare_with_quarantine_inner(
        root,
        folders,
        elevated,
        tried,
        stamp,
        expected_parent,
        |p| matches!(owner(p).as_deref(), Some(SYSTEM | ADMINISTRATORS)),
        &create_locked,
        || {},
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_with_quarantine_inner(
    root: &Path,
    folders: &[&str],
    elevated: bool,
    tried: &AtomicBool,
    stamp: &str,
    expected_parent: Option<&Path>,
    owner_ok: impl Fn(&Path) -> bool,
    create_dir: &dyn Fn(&Path) -> Result<(), String>,
    after_rename: impl FnOnce(),
) -> Result<Option<String>, String> {
    let first = match prepare_for_with(root, folders, elevated, &owner_ok, create_dir) {
        Ok(()) => return Ok(None),
        Err(e) => e,
    };
    if !elevated || tried.swap(true, Ordering::SeqCst) {
        return Err(first);
    }
    let Some(parent) = root.parent() else {
        return Err(first);
    };
    if let Some(expected) = expected_parent
        && !parent
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy())
    {
        return Err(first);
    }
    // Parent must be a real folder and not a link/junction.
    let parent_meta = std::fs::symlink_metadata(parent).map_err(|_| first.clone())?;
    if !parent_meta.is_dir() || parent_meta.file_attributes() & REPARSE_POINT != 0 {
        return Err(first);
    }
    // If `root` does not exist, there is nothing to move aside.
    if std::fs::symlink_metadata(root).is_err() {
        return Err(first);
    }
    let Some(name) = root.file_name().and_then(|n| n.to_str()) else {
        return Err(first);
    };
    let backup_name = format!("{name}.untrusted-{stamp}");
    let backup_path = parent.join(&backup_name);
    rename_no_replace(root, &backup_path).map_err(|e| format!("{first} ({e})"))?;
    after_rename();
    // Strictly fail if anything already exists at `root` (never adopt a raced folder).
    create_dir(root).map_err(|e| format!("{first} ({e})"))?;
    // Re-verify the fresh folder and create its locked subfolders from scratch.
    prepare_for_with(root, folders, elevated, &owner_ok, create_dir)
        .map_err(|e| format!("{first} ({e})"))?;
    Ok(Some(backup_name))
}

/// Makes `root` and the listed folders under it exist and trusted, parents first, or says why not.
/// Nothing is written when this fails. A listed folder that does not exist is created, except those marked as optional
/// by being the last of a deeper path (`config/monitor` is only checked when it is there).
pub fn prepare(root: &Path, folders: &[&str]) -> Result<(), String> {
    prepare_for(root, folders, is_elevated())
}

pub fn prepare_for(root: &Path, folders: &[&str], elevated: bool) -> Result<(), String> {
    prepare_for_with(
        root,
        folders,
        elevated,
        |p| matches!(owner(p).as_deref(), Some(SYSTEM | ADMINISTRATORS)),
        &create_locked,
    )
}

fn prepare_for_with(
    root: &Path,
    folders: &[&str],
    elevated: bool,
    owner_ok: impl Fn(&Path) -> bool,
    create_dir: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let parent = root.parent().ok_or("the data folder has no parent")?;
    check_for_with(parent, elevated, &owner_ok)?;
    ensure_for_with(root, elevated, &owner_ok, create_dir)?;
    for f in folders {
        let p = root.join(f);
        if *f == "config/monitor" && !p.exists() {
            continue; // made by the monitor module the first time a profile is saved, under a locked `config`
        }
        ensure_for_with(&p, elevated, &owner_ok, create_dir)?;
    }
    walk_with(root, elevated, 0, &mut 0, &owner_ok)
}

fn ensure_for_with(
    path: &Path,
    elevated: bool,
    owner_ok: impl Fn(&Path) -> bool,
    create_dir: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if elevated {
                create_dir(path)?;
            } else {
                std::fs::create_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
        Ok(_) => {}
    }
    check_for_with(path, elevated, owner_ok)
}

/// A real folder, and when elevated one that an administrator or SYSTEM owns.
fn check_for_with(
    path: &Path,
    elevated: bool,
    owner_ok: impl Fn(&Path) -> bool,
) -> Result<(), String> {
    let m = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !m.is_dir() || m.file_attributes() & REPARSE_POINT != 0 {
        return Err(format!("{} is a link or not a folder", path.display()));
    }
    // Unelevated (a dev run) there is no privilege boundary to defend, so only links are refused.
    if elevated && !owner_ok(path) {
        return Err(ownership_error(path));
    }
    Ok(())
}

/// Locks `dir` (when elevated), then lists it: a link anywhere in the tree is refused, a folder is walked in turn.
fn walk_with(
    dir: &Path,
    elevated: bool,
    depth: u32,
    seen: &mut usize,
    owner_ok: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("{} is nested too deep", dir.display()));
    }
    if elevated && !relock_with(dir, owner_ok)? {
        return Err(ownership_error(dir));
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in entries {
        let path = e.map_err(|e| e.to_string())?.path();
        *seen += 1;
        if *seen > MAX_ENTRIES {
            return Err("the data folder holds too many entries".into());
        }
        let m = std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if m.file_attributes() & REPARSE_POINT != 0 {
            return Err(format!("{} is a link", path.display()));
        }
        if m.is_dir() {
            walk_with(&path, elevated, depth + 1, seen, owner_ok)?;
        }
    }
    Ok(())
}

/// The locked descriptor, to be freed with `LocalFree`.
fn locked_descriptor() -> Result<PSECURITY_DESCRIPTOR, String> {
    let sddl = wide(LOCKED);
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `sddl` is NUL-terminated; the caller frees the descriptor.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err("cannot build the data folder's access rules".into());
    }
    Ok(descriptor)
}

fn create_locked(path: &Path) -> Result<(), String> {
    let descriptor = locked_descriptor()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let wide_path = wide(&path.to_string_lossy());
    // SAFETY: `wide_path` is NUL-terminated; the descriptor is freed right after the call.
    let ok = unsafe { CreateDirectoryW(wide_path.as_ptr(), &attributes) != 0 };
    let err = std::io::Error::last_os_error();
    // SAFETY: the descriptor came from `locked_descriptor` and is freed once.
    unsafe { LocalFree(descriptor) };
    if ok {
        Ok(())
    } else {
        Err(format!("cannot create {}: {err}", path.display()))
    }
}

/// Sets the locked ACL on this folder alone, through a handle to the folder itself (a link is not followed), after
/// checking through that handle that it is a folder and owned by SYSTEM or an administrator.
fn relock_with(path: &Path, owner_ok: &dyn Fn(&Path) -> bool) -> Result<bool, String> {
    let name = wide(&path.to_string_lossy());
    // SAFETY: `name` is NUL-terminated; the handle is closed on every path.
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(format!(
            "{}: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    let result = relock_handle(h, path, owner_ok);
    // SAFETY: `h` is the handle opened above.
    unsafe { CloseHandle(h) };
    result
}

fn relock_handle(h: HANDLE, path: &Path, owner_ok: &dyn Fn(&Path) -> bool) -> Result<bool, String> {
    // SAFETY: plain Win32 calls on a handle we own; every out parameter is a local.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(h, &mut info) == 0 {
            return Err(format!(
                "{}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(format!("{} is a link or not a folder", path.display()));
        }
        let mut sid: PSID = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let rc = GetSecurityInfo(
            h,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        );
        if rc != 0 {
            return Err(format!("{}: cannot read its owner ({rc})", path.display()));
        }
        let who = sid_text(sid);
        LocalFree(sd);
        if !matches!(who.as_deref(), Some(SYSTEM | ADMINISTRATORS)) && !owner_ok(path) {
            return Ok(false);
        }
        let descriptor = locked_descriptor()?;
        let ok = SetKernelObjectSecurity(
            h,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        );
        let err = std::io::Error::last_os_error();
        LocalFree(descriptor);
        if ok == 0 {
            return Err(format!("cannot lock {}: {err}", path.display()));
        }
    }
    Ok(true)
}

/// A SID as text. SAFETY: `sid` is valid for the call.
unsafe fn sid_text(sid: PSID) -> Option<String> {
    let mut text = std::ptr::null_mut();
    // SAFETY: per the caller.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return None;
        }
        let n = (0..).take_while(|i| *text.add(*i) != 0).count();
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
        LocalFree(text.cast());
        Some(out)
    }
}

/// The owner's SID as text.
pub fn owner(path: &Path) -> Option<String> {
    let name = wide(&path.to_string_lossy());
    let mut sid: PSID = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `name` is NUL-terminated; the descriptor owns `sid` and is freed once.
    unsafe {
        let rc = GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        );
        if rc != 0 {
            return None;
        }
        let out = sid_text(sid);
        LocalFree(descriptor);
        out
    }
}

/// A file that is not a link and that SYSTEM or an administrator owns.
pub fn trusted_file(path: &Path) -> bool {
    let plain = std::fs::symlink_metadata(path)
        .is_ok_and(|m| m.file_attributes() & REPARSE_POINT == 0 && m.is_file());
    plain && matches!(owner(path).as_deref(), Some(SYSTEM | ADMINISTRATORS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn root(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("sysvane-trust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn junction(at: &Path, to: &Path) {
        // cmd wants backslashes.
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(at.to_string_lossy().replace('/', "\\"))
            .arg(to)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink needs no rights");
    }

    fn unlink(at: &Path) {
        let at = at.to_string_lossy().replace('/', "\\");
        let _ = Command::new("cmd").args(["/C", "rmdir"]).arg(at).output();
    }

    fn acl(path: &Path) -> String {
        let out = Command::new("icacls").arg(path).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn the_folders_are_created_locked_and_reused() {
        let r = root("ok");
        let data = r.join("SysVane");
        prepare(&data, &FOLDERS).unwrap();
        for f in ["config", "logs", "lcd", "lcd/themes", "rgb", "rgb/profiles"] {
            assert!(data.join(f).is_dir(), "{f}");
        }
        prepare(&data, &FOLDERS).unwrap();
        if is_elevated() {
            for f in [
                "",
                "config",
                "logs",
                "lcd",
                "lcd/themes",
                "rgb",
                "rgb/profiles",
            ] {
                let text = acl(&data.join(f));
                assert!(text.contains("(OI)(CI)(RX)"), "Users read only: {text}");
                assert!(!text.contains("(I)"), "inheritance cut: {text}");
                assert!(!text.contains("Users:(OI)(CI)(M)"), "{text}");
            }
        }
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn a_plain_folder_that_exists_is_locked_when_elevated() {
        if !is_elevated() {
            return; // unelevated there is no boundary; the ACL is the elevated core's to apply
        }
        let r = root("existing");
        let data = r.join("SysVane");
        std::fs::create_dir_all(data.join("config")).unwrap();
        // A CI runner's temp folder does not inherit; with nothing to cut there is nothing to prove.
        if !acl(&data.join("config")).contains("(I)") {
            return;
        }
        prepare(&data, &FOLDERS).unwrap();
        assert!(!acl(&data.join("config")).contains("(I)"));
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn a_link_in_place_of_a_folder_is_refused_and_nothing_is_made_through_it() {
        for name in ["config", "logs", "lcd"] {
            let r = root(name);
            let data = r.join("SysVane");
            std::fs::create_dir_all(&data).unwrap();
            let target = r.join("elsewhere");
            std::fs::create_dir_all(&target).unwrap();
            junction(&data.join(name), &target);
            let e = prepare(&data, &FOLDERS).unwrap_err();
            assert!(e.contains("link"), "{e}");
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0, "{name}");
            unlink(&data.join(name));
            let _ = std::fs::remove_dir_all(r);
        }
    }

    #[test]
    fn a_link_inside_a_folder_is_refused_and_its_target_keeps_its_acl() {
        let r = root("inner");
        let data = r.join("SysVane");
        prepare(&data, &FOLDERS).unwrap();
        let target = r.join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        let before = acl(&target);
        junction(&data.join("lcd/themes/evil"), &target);
        let e = prepare(&data, &FOLDERS).unwrap_err();
        assert!(e.contains("link"), "{e}");
        assert_eq!(acl(&target), before, "the target was not re-locked");
        unlink(&data.join("lcd/themes/evil"));
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn a_link_for_themes_is_refused() {
        let r = root("themes");
        let data = r.join("SysVane");
        prepare(&data, &FOLDERS).unwrap();
        std::fs::remove_dir(data.join("lcd/themes")).unwrap();
        let target = r.join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        junction(&data.join("lcd/themes"), &target);
        assert!(prepare(&data, &FOLDERS).unwrap_err().contains("link"));
        unlink(&data.join("lcd/themes"));
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn the_locked_acl_is_users_read_only_with_inheritance_cut() {
        let r = root("acl");
        let dir = r.join("lcd");
        create_locked(&dir).unwrap();
        let text = acl(&dir);
        assert!(text.contains("(OI)(CI)(RX)"), "{text}");
        assert!(text.contains("(OI)(CI)(F)"), "{text}");
        assert!(
            !text.contains("(I)") && !text.contains("(M)") && !text.contains("(W)"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn unelevated_prepare_succeeds_without_requiring_admin_owner() {
        let r = root("unelevated");
        let data = r.join("SysVane");
        prepare_for(&data, &FOLDERS, false).unwrap();
        assert!(data.join("logs").is_dir());
        assert!(data.join("config").is_dir());
        assert!(data.join("lcd/themes").is_dir());
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn elevated_prepare_refuses_user_owned_dir_without_modifying_it() {
        if is_elevated() {
            return; // running elevated makes the temp folder admin-owned, so there is no user owner to refuse
        }
        let r = root("user-owned");
        let data = r.join("SysVane");
        std::fs::create_dir_all(&data).unwrap();
        let marker = data.join("keep.txt");
        std::fs::write(&marker, "user-data").unwrap();
        let err = prepare_for(&data, &FOLDERS, true).unwrap_err();
        assert!(
            err.contains("not owned by an administrator or SYSTEM"),
            "{err}"
        );
        assert!(err.contains("Back up or remove"), "{err}");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "user-data");
        assert!(!data.join("logs").exists());
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn quarantine_moves_untrusted_dir_aside_and_creates_fresh_locked_dir() {
        let r = root("quarantine-ok");
        let data = r.join("SysVane");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("old.txt"), "old-user-data").unwrap();
        let tried = AtomicBool::new(false);
        let rejected_once = AtomicBool::new(false);
        let moved = prepare_with_quarantine_inner(
            &data,
            &FOLDERS,
            true,
            &tried,
            "20261226-003500",
            Some(&r),
            |p| {
                if p == data && !rejected_once.swap(true, Ordering::SeqCst) {
                    return false;
                }
                true
            },
            &|p| {
                // When running unelevated, a locked folder denies subfolder creation to our own token;
                // `create_locked` is verified separately in `the_locked_acl_is_users_read_only_with_inheritance_cut`.
                if is_elevated() {
                    create_locked(p)
                } else {
                    std::fs::create_dir(p)
                        .map_err(|e| format!("cannot create {}: {e}", p.display()))
                }
            },
            || {},
        )
        .unwrap();
        assert_eq!(moved.as_deref(), Some("SysVane.untrusted-20261226-003500"));
        assert_eq!(
            std::fs::read_to_string(r.join("SysVane.untrusted-20261226-003500/old.txt")).unwrap(),
            "old-user-data"
        );
        assert!(!data.join("old.txt").exists(), "old data is not copied");
        assert!(data.join("logs").is_dir());
        assert!(tried.load(Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn quarantine_renames_only_the_junction_and_leaves_target_intact() {
        let r = root("quarantine-junction");
        let target = r.join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep.txt"), "intact").unwrap();
        let data = r.join("SysVane");
        junction(&data, &target);
        let tried = AtomicBool::new(false);
        let moved = prepare_with_quarantine_inner(
            &data,
            &FOLDERS,
            true,
            &tried,
            "20261226-003501",
            Some(&r),
            |_| true,
            &|p| {
                if is_elevated() {
                    create_locked(p)
                } else {
                    std::fs::create_dir(p)
                        .map_err(|e| format!("cannot create {}: {e}", p.display()))
                }
            },
            || {},
        )
        .unwrap();
        let backup = r.join(moved.unwrap());
        let backup_meta = std::fs::symlink_metadata(&backup).unwrap();
        assert_ne!(
            backup_meta.file_attributes() & REPARSE_POINT,
            0,
            "backup is the moved junction itself"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("keep.txt")).unwrap(),
            "intact"
        );
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 1);
        assert!(data.join("logs").is_dir());
        assert_eq!(
            std::fs::symlink_metadata(&data).unwrap().file_attributes() & REPARSE_POINT,
            0
        );
        unlink(&backup);
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn quarantine_fails_when_destination_already_exists() {
        let r = root("quarantine-exists");
        let data = r.join("SysVane");
        std::fs::create_dir_all(&data).unwrap();
        let backup = r.join("SysVane.untrusted-20261226-003502");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("existing.txt"), "do-not-overwrite").unwrap();
        let tried = AtomicBool::new(false);
        let err = prepare_with_quarantine_inner(
            &data,
            &FOLDERS,
            true,
            &tried,
            "20261226-003502",
            Some(&r),
            |p| p != data,
            &create_locked,
            || {},
        )
        .unwrap_err();
        assert!(err.contains("not owned by an administrator"), "{err}");
        assert_eq!(
            std::fs::read_to_string(backup.join("existing.txt")).unwrap(),
            "do-not-overwrite"
        );
        assert!(data.exists());
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn quarantine_refuses_raced_folder_created_before_create_locked() {
        let r = root("quarantine-race");
        let data = r.join("SysVane");
        std::fs::create_dir_all(&data).unwrap();
        let tried = AtomicBool::new(false);
        let err = prepare_with_quarantine_inner(
            &data,
            &FOLDERS,
            true,
            &tried,
            "20261226-003503",
            Some(&r),
            |p| p != data,
            &create_locked,
            || {
                std::fs::create_dir(&data).unwrap();
            },
        )
        .unwrap_err();
        assert!(err.contains("cannot create"), "{err}");
        assert!(r.join("SysVane.untrusted-20261226-003503").is_dir());
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn unelevated_or_already_tried_never_quarantines() {
        let r = root("quarantine-skip");
        let data = r.join("SysVane");
        std::fs::create_dir_all(&data).unwrap();
        let target = r.join("target");
        std::fs::create_dir_all(&target).unwrap();
        junction(&data.join("logs"), &target);

        let tried = AtomicBool::new(false);
        let err = prepare_with_quarantine_inner(
            &data,
            &FOLDERS,
            false,
            &tried,
            "20261226-003504",
            Some(&r),
            |_| true,
            &create_locked,
            || {},
        )
        .unwrap_err();
        assert!(err.contains("link"), "{err}");
        assert!(
            !r.join("SysVane.untrusted-20261226-003504").exists(),
            "unelevated never quarantines"
        );
        assert!(!tried.load(Ordering::SeqCst));

        let already = AtomicBool::new(true);
        let err2 = prepare_with_quarantine_inner(
            &data,
            &FOLDERS,
            true,
            &already,
            "20261226-003505",
            Some(&r),
            |_| true,
            &create_locked,
            || {},
        )
        .unwrap_err();
        assert!(err2.contains("link"), "{err2}");
        assert!(
            !r.join("SysVane.untrusted-20261226-003505").exists(),
            "at most once per process"
        );

        unlink(&data.join("logs"));
        let _ = std::fs::remove_dir_all(r);
    }
}
