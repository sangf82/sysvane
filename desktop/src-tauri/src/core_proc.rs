use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysvane_wire::{CORE_EXE, CORE_TASK};
use tauri::{AppHandle, Manager, State};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REPARSE_POINT: u32 = 0x400;
const EXIT_CANCELLED: i32 = 1223;
const EXIT_TASK_ENABLE: i32 = 30;
const EXIT_TASK_REGISTER: i32 = 31;

/// How the last core start went, for the window to ask about; an event could fire before it listens.
pub struct CoreStart(Mutex<&'static str>);

impl Default for CoreStart {
    fn default() -> Self {
        Self(Mutex::new("ok"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ElevateResult {
    status: &'static str,
    detail: Option<String>,
}

impl ElevateResult {
    fn ok() -> Self {
        Self {
            status: "ok",
            detail: None,
        }
    }

    fn cancelled() -> Self {
        Self {
            status: "cancelled",
            detail: None,
        }
    }

    fn task_failed(detail: Option<String>) -> Self {
        Self {
            status: "task_failed",
            detail,
        }
    }

    fn start_failed(detail: Option<String>) -> Self {
        Self {
            status: "start_failed",
            detail,
        }
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "status": self.status,
            "detail": self.detail,
        })
    }
}

/// Starts the core. The installed core runs from a scheduled task that carries its administrator
/// rights, so the task is asked first. A development build has no task, so its exe is started directly.
/// The core allows one instance, so starting it while it is already up is harmless.
/// Returns "ok", "unelevated" (the task was skipped or would not run, so the core started without
/// administrator rights and cannot read CPU temperature) or "failed" (the core did not start at all).
pub fn spawn_core(app: &AppHandle) -> &'static str {
    let status = start();
    *app.state::<CoreStart>().0.lock().unwrap() = status;
    status
}

fn core_exe_path() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name(CORE_EXE))
}

fn run_task() -> Result<(), String> {
    let out = Command::new("schtasks")
        .args(["/run", "/tn", CORE_TASK])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        Err(if msg.is_empty() {
            format!("schtasks exited with {:?}", out.status.code())
        } else {
            msg
        })
    }
}

fn start_with(
    is_debug: bool,
    task_runner: impl FnOnce() -> Result<(), String>,
    exe_spawner: impl FnOnce() -> Result<(), String>,
) -> &'static str {
    // A debug build runs the core built next to it. The task points at the installed copy, so asking it
    // would put the old core behind the new window.
    if !is_debug && task_runner().is_ok() {
        return "ok";
    }
    match exe_spawner() {
        Ok(()) => "unelevated",
        Err(_) => "failed",
    }
}

fn start() -> &'static str {
    start_with(cfg!(debug_assertions), run_task, || {
        let core = core_exe_path().ok_or_else(|| "cannot locate core exe".to_owned())?;
        Command::new(core)
            .spawn()
            .map(drop)
            .map_err(|e| e.to_string())
    })
}

/// For the dashboard's "Start sysvane-core" button.
#[tauri::command]
pub fn start_core(app: AppHandle) -> &'static str {
    spawn_core(&app)
}

/// Restarts the core with administrator rights after the user accepts the Windows prompt.
/// - Debug builds launch the just-built core exe directly after one UAC prompt and never register a
///   scheduled task pointing into a user-writable `target\` directory.
/// - Release builds enable the existing scheduled task (or register it when missing), then stop the
///   unelevated core and run the task.
/// Nothing here takes a value from the webview. Async so waiting for UAC never freezes the window.
#[tauri::command]
pub async fn restart_core_elevated(app: AppHandle) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || restart_elevated(&app).to_json())
        .await
        .unwrap_or_else(|e| ElevateResult::start_failed(Some(e.to_string())).to_json())
}

fn ps_quote(s: &str) -> String {
    s.replace('\'', "''")
}

/// Standard base64 encoding for PowerShell `-EncodedCommand` (UTF-16LE), avoiding nested quoting bugs.
fn encode_ps_command(script: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn elevate_script(is_debug: bool, core_exe: &Path, err_path: &Path, reg_err_path: &Path) -> String {
    let core = ps_quote(&core_exe.display().to_string());
    let err = ps_quote(&err_path.display().to_string());
    let write_err_fn = r#"
function Write-Err($p, $m) {
  if (-not $p) { return }
  $item = Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue
  if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return }
  [IO.File]::WriteAllText($p, [string]$m, [Text.Encoding]::UTF8)
}
"#;
    if is_debug {
        let exe_name = ps_quote(CORE_EXE);
        format!(
            "$ErrorActionPreference = 'Continue'\n{write_err_fn}\
Start-Process -FilePath 'taskkill.exe' -ArgumentList '/F','/IM','{exe_name}' -Wait -WindowStyle Hidden | Out-Null\n\
Start-Sleep -Milliseconds 300\n\
try {{\n\
  Start-Process -FilePath '{core}' -WindowStyle Hidden -ErrorAction Stop | Out-Null\n\
  exit 0\n\
}} catch {{\n\
  Write-Err '{err}' $_.Exception.Message\n\
  exit 20\n\
}}"
        )
    } else {
        let task = ps_quote(CORE_TASK);
        let reg_err = ps_quote(&reg_err_path.display().to_string());
        format!(
            "$ErrorActionPreference = 'Continue'\n{write_err_fn}\
& schtasks /query /tn '{task}' *> $null\n\
if ($LASTEXITCODE -eq 0) {{\n\
  $out = & schtasks /change /tn '{task}' /enable 2>&1\n\
  if ($LASTEXITCODE -ne 0) {{\n\
    Write-Err '{err}' (($out | Out-String).Trim())\n\
    exit {EXIT_TASK_ENABLE}\n\
  }}\n\
  exit 0\n\
}}\n\
$ri = Get-Item -LiteralPath '{reg_err}' -Force -ErrorAction SilentlyContinue\n\
if ($ri -and ($ri.Attributes -band [IO.FileAttributes]::ReparsePoint)) {{\n\
  Write-Err '{err}' 'temporary error path is a link'\n\
  exit {EXIT_TASK_REGISTER}\n\
}}\n\
$p = Start-Process -FilePath '{core}' -ArgumentList '--register-task' -Wait -PassThru -WindowStyle Hidden -RedirectStandardError '{reg_err}'\n\
if ($p.ExitCode -ne 0) {{\n\
  $msg = ''\n\
  if (Test-Path -LiteralPath '{reg_err}') {{\n\
    $ri2 = Get-Item -LiteralPath '{reg_err}' -Force -ErrorAction SilentlyContinue\n\
    if ($ri2 -and -not ($ri2.Attributes -band [IO.FileAttributes]::ReparsePoint)) {{\n\
      $msg = ((Get-Content -LiteralPath '{reg_err}' -Raw -ErrorAction SilentlyContinue) | Out-String).Trim()\n\
    }}\n\
  }}\n\
  if (-not $msg) {{ $msg = \"task registration failed (exit code $($p.ExitCode))\" }}\n\
  Write-Err '{err}' $msg\n\
  exit {EXIT_TASK_REGISTER}\n\
}}\n\
exit 0"
        )
    }
}

fn outer_script(encoded_inner: &str) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'\n\
try {{\n\
  $p = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand','{encoded_inner}'\n\
  exit $p.ExitCode\n\
}} catch {{\n\
  $code = if ($_.Exception.InnerException -and $_.Exception.InnerException.NativeErrorCode) {{ [int]$_.Exception.InnerException.NativeErrorCode }} else {{ 1 }}\n\
  if ($code -eq {EXIT_CANCELLED}) {{ exit {EXIT_CANCELLED} }}\n\
  [Console]::Error.WriteLine($_.Exception.Message)\n\
  exit 10\n\
}}"
    )
}

fn interpret_exit(code: Option<i32>, detail: Option<String>) -> ElevateResult {
    let detail = detail
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    match code {
        Some(0) => ElevateResult::ok(),
        Some(EXIT_CANCELLED) => ElevateResult::cancelled(),
        Some(EXIT_TASK_ENABLE | EXIT_TASK_REGISTER) => ElevateResult::task_failed(detail),
        _ => ElevateResult::start_failed(detail),
    }
}

fn read_plain_error_file(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.file_attributes() & REPARSE_POINT != 0 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn run_elevated_script(inner: &str, err_path: &Path, reg_err_path: &Path) -> ElevateResult {
    let encoded = encode_ps_command(inner);
    let outer = outer_script(&encoded);
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &outer])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let result = match out {
        Ok(output) => {
            let file_err = read_plain_error_file(err_path);
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let detail = file_err.or_else(|| (!stderr.is_empty()).then_some(stderr));
            interpret_exit(output.status.code(), detail)
        }
        Err(e) => ElevateResult::start_failed(Some(e.to_string())),
    };
    let _ = std::fs::remove_file(err_path);
    let _ = std::fs::remove_file(reg_err_path);
    result
}

fn restart_elevated_with(
    is_debug: bool,
    core_exe: Option<&Path>,
    elevate: impl FnOnce(&str, &Path, &Path) -> ElevateResult,
    kill_core: impl FnOnce(),
    task_runner: impl FnOnce() -> Result<(), String>,
) -> ElevateResult {
    let Some(core) = core_exe else {
        return ElevateResult::start_failed(Some(format!("cannot locate {CORE_EXE}")));
    };
    if !core.is_file() {
        return ElevateResult::start_failed(Some(format!("{} not found", core.display())));
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let base = std::env::temp_dir();
    let err_path = base.join(format!(
        "sysvane-elevate-{}-{nanos}.err",
        std::process::id()
    ));
    let reg_err_path = base.join(format!(
        "sysvane-elevate-{}-{nanos}.reg.err",
        std::process::id()
    ));
    let inner = elevate_script(is_debug, core, &err_path, &reg_err_path);
    let elevated = elevate(&inner, &err_path, &reg_err_path);
    if elevated.status != "ok" {
        return elevated;
    }
    if is_debug {
        // In debug mode the elevated PowerShell already stopped the old core and started the new elevated one.
        return ElevateResult::ok();
    }
    kill_core();
    std::thread::sleep(Duration::from_secs(1));
    match task_runner() {
        Ok(()) => ElevateResult::ok(),
        Err(e) => ElevateResult::start_failed(Some(e)),
    }
}

fn restart_elevated(app: &AppHandle) -> ElevateResult {
    let core = core_exe_path();
    let result = restart_elevated_with(
        cfg!(debug_assertions),
        core.as_deref(),
        run_elevated_script,
        || {
            let _ = Command::new("taskkill")
                .args(["/F", "/IM", CORE_EXE])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        },
        run_task,
    );
    let status = if result.status == "ok" {
        "ok"
    } else if result.status == "cancelled" {
        "unelevated"
    } else {
        "failed"
    };
    *app.state::<CoreStart>().0.lock().unwrap() = status;
    result
}

#[tauri::command]
pub fn core_start_status(state: State<CoreStart>) -> &'static str {
    *state.0.lock().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn debug_start_skips_task_and_reports_unelevated() {
        let task_called = Cell::new(false);
        let status = start_with(
            true,
            || {
                task_called.set(true);
                Ok(())
            },
            || Ok(()),
        );
        assert!(!task_called.get());
        assert_eq!(status, "unelevated");
    }

    #[test]
    fn release_start_uses_task_without_spawning_directly() {
        let spawned = Cell::new(false);
        let status = start_with(
            false,
            || Ok(()),
            || {
                spawned.set(true);
                Ok(())
            },
        );
        assert!(!spawned.get());
        assert_eq!(status, "ok");
    }

    #[test]
    fn debug_elevate_script_never_registers_or_touches_scheduled_task() {
        let exe = Path::new(r"C:\Projects\O'Reilly\target\debug\sysvane-core.exe");
        let err = Path::new(r"C:\Temp\a.err");
        let reg = Path::new(r"C:\Temp\b.err");
        let s = elevate_script(true, exe, err, reg);
        assert!(!s.contains("schtasks"), "{s}");
        assert!(!s.contains("--register-task"), "{s}");
        assert!(
            s.contains(r"C:\Projects\O''Reilly\target\debug\sysvane-core.exe"),
            "{s}"
        );
    }

    #[test]
    fn release_elevate_script_waits_for_register_task_and_captures_stderr() {
        let exe = Path::new(r"C:\Program Files\SysVane\sysvane-core.exe");
        let err = Path::new(r"C:\Temp\a.err");
        let reg = Path::new(r"C:\Temp\b.err");
        let s = elevate_script(false, exe, err, reg);
        assert!(s.contains("schtasks /query"), "{s}");
        assert!(s.contains("--register-task"), "{s}");
        assert!(s.contains("-RedirectStandardError"), "{s}");
        assert!(s.contains("-Wait -PassThru"), "{s}");
    }

    #[test]
    fn restart_elevated_in_debug_never_runs_task_and_checks_exe_exists() {
        let called_uac = Cell::new(false);
        let missing = restart_elevated_with(
            true,
            Some(Path::new(r"C:\nonexistent-sysvane-test\sysvane-core.exe")),
            |_, _, _| {
                called_uac.set(true);
                ElevateResult::ok()
            },
            || {},
            || Ok(()),
        );
        assert!(!called_uac.get());
        assert_eq!(missing.status, "start_failed");

        let tmp =
            std::env::temp_dir().join(format!("sysvane-proc-test-{}.exe", std::process::id()));
        std::fs::write(&tmp, b"fake").unwrap();
        let killed = Cell::new(false);
        let task_ran = Cell::new(false);
        let ok = restart_elevated_with(
            true,
            Some(&tmp),
            |script, _, _| {
                assert!(!script.contains("schtasks"));
                ElevateResult::ok()
            },
            || killed.set(true),
            || {
                task_ran.set(true);
                Ok(())
            },
        );
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(ok, ElevateResult::ok());
        assert!(!killed.get(), "debug elevated script stops old core itself");
        assert!(!task_ran.get(), "debug must not run scheduled task");
    }

    #[test]
    fn restart_elevated_in_release_reports_task_start_failure() {
        let tmp = std::env::temp_dir().join(format!("sysvane-proc-rel-{}.exe", std::process::id()));
        std::fs::write(&tmp, b"fake").unwrap();
        let res = restart_elevated_with(
            false,
            Some(&tmp),
            |script, _, _| {
                assert!(script.contains("--register-task"));
                ElevateResult::ok()
            },
            || {},
            || Err("access denied".into()),
        );
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(res.status, "start_failed");
        assert_eq!(res.detail.as_deref(), Some("access denied"));
    }

    #[test]
    fn interpret_exit_maps_cancel_task_failure_and_start_failure() {
        assert_eq!(interpret_exit(Some(0), None), ElevateResult::ok());
        assert_eq!(
            interpret_exit(Some(EXIT_CANCELLED), Some("ignored".into())),
            ElevateResult::cancelled()
        );
        assert_eq!(
            interpret_exit(
                Some(EXIT_TASK_REGISTER),
                Some("  not owned by an administrator  ".into())
            ),
            ElevateResult::task_failed(Some("not owned by an administrator".into()))
        );
        assert_eq!(
            interpret_exit(Some(EXIT_TASK_ENABLE), Some("access denied".into())),
            ElevateResult::task_failed(Some("access denied".into()))
        );
        assert_eq!(
            interpret_exit(Some(20), Some("file not found".into())),
            ElevateResult::start_failed(Some("file not found".into()))
        );
        assert_eq!(
            interpret_exit(None, None),
            ElevateResult::start_failed(None)
        );
    }

    #[test]
    fn encode_ps_command_produces_valid_utf16_base64() {
        assert_eq!(encode_ps_command("ok"), "bwBrAA==");
        assert_eq!(encode_ps_command("A"), "QQA=");
    }
}
