use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use sysvane_wire::{CORE_EXE, CORE_TASK, REGISTER_EXIT_ERROR};
use tauri::{AppHandle, Manager, State};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ERROR_CANCELLED: u32 = 1223;
const TASKKILL_NOT_FOUND: i32 = 128;
const REGISTER_TIMEOUT: Duration = Duration::from_secs(30);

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
    code: Option<i32>,
    detail: Option<String>,
}

impl ElevateResult {
    fn ok() -> Self {
        Self {
            status: "ok",
            code: None,
            detail: None,
        }
    }

    fn cancelled() -> Self {
        Self {
            status: "cancelled",
            code: None,
            detail: None,
        }
    }

    fn task_failed(code: i32) -> Self {
        Self {
            status: "task_failed",
            code: Some(code),
            detail: None,
        }
    }

    fn kill_failed(detail: String) -> Self {
        Self {
            status: "kill_failed",
            code: None,
            detail: Some(detail),
        }
    }

    fn start_failed(detail: Option<String>) -> Self {
        Self {
            status: "start_failed",
            code: None,
            detail,
        }
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "status": self.status,
            "code": self.code,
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
    let path = std::env::current_exe().ok()?.with_file_name(CORE_EXE);
    std::path::absolute(path).ok()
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

fn kill_core_process() -> Result<(), String> {
    let out = Command::new("taskkill")
        .args(["/F", "/IM", CORE_EXE])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() || out.status.code() == Some(TASKKILL_NOT_FOUND) {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let msg = if !stderr.is_empty() { stderr } else { stdout };
    Err(if msg.is_empty() {
        format!("taskkill exited with {:?}", out.status.code())
    } else {
        msg
    })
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

/// Restarts the core with administrator rights by calling `ShellExecuteExW` with verb `runas`
/// directly on `sysvane-core.exe` (no PowerShell, no temp files).
/// - Debug builds stop the existing core, then launch the just-built core directly without waiting.
/// - Release builds run `--register-task`, wait with a timeout, read its exit code, then restart via
///   the scheduled task.
/// If any step after stopping the old core fails or is cancelled, `start()` restores the core.
/// Nothing here takes a value from the webview. Async so waiting for UAC never freezes the window.
#[tauri::command]
pub async fn restart_core_elevated(app: AppHandle) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || restart_elevated(&app).to_json())
        .await
        .unwrap_or_else(|e| ElevateResult::start_failed(Some(e.to_string())).to_json())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Launches `exe` directly with UAC (`runas`). When `wait_timeout` is `Some`, waits for exit and
/// returns its exit code; when `None`, closes the handle immediately and returns `Ok(Some(0))`.
fn shell_execute_runas(
    hwnd: isize,
    exe: &Path,
    args: Option<&str>,
    wait_timeout: Option<Duration>,
) -> Result<Option<i32>, (u32, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: balances a successful `CoInitializeEx` on this same thread.
                unsafe { CoUninitialize() };
            }
        }
    }
    // SAFETY: called on this worker thread; `ComGuard` balances S_OK (0) / S_FALSE (1).
    let hr = unsafe {
        CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    let _com = ComGuard(hr == 0 || hr == 1);

    let verb = wide("runas");
    let file = wide(&exe.display().to_string());
    let params = args.map(wide);
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.hwnd = hwnd as _;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ref().map_or(std::ptr::null(), Vec::as_ptr);
    info.nShow = SW_HIDE;

    // SAFETY: all string pointers stay alive for the call and `cbSize` matches the struct.
    let ok = unsafe { ShellExecuteExW(&mut info) != 0 };
    if !ok {
        // SAFETY: reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        let msg = std::io::Error::from_raw_os_error(code as i32).to_string();
        return Err((code, msg));
    }
    let handle = info.hProcess;
    if handle.is_null() {
        return Ok(None);
    }
    let result = match wait_timeout {
        None => Ok(Some(0)),
        Some(timeout) => {
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            // SAFETY: `handle` is a valid process handle owned here and closed right after.
            let waited = unsafe { WaitForSingleObject(handle, ms) };
            match waited {
                WAIT_OBJECT_0 => {
                    let mut exit_code: u32 = 0;
                    let got = unsafe { GetExitCodeProcess(handle, &mut exit_code) != 0 };
                    if got {
                        Ok(Some(exit_code as i32))
                    } else {
                        let code = unsafe { GetLastError() };
                        Err((
                            code,
                            std::io::Error::from_raw_os_error(code as i32).to_string(),
                        ))
                    }
                }
                WAIT_TIMEOUT => Err((
                    WAIT_TIMEOUT,
                    "timed out waiting for task registration".to_owned(),
                )),
                _ => {
                    let code = unsafe { GetLastError() };
                    Err((
                        code,
                        std::io::Error::from_raw_os_error(code as i32).to_string(),
                    ))
                }
            }
        }
    };
    // SAFETY: `handle` came from `ShellExecuteExW` with `SEE_MASK_NOCLOSEPROCESS` and is closed once.
    unsafe { CloseHandle(handle) };
    result
}

fn interpret_register_exit(res: Result<Option<i32>, (u32, String)>) -> ElevateResult {
    match res {
        Ok(Some(0)) => ElevateResult::ok(),
        Ok(Some(code)) => ElevateResult::task_failed(code),
        Ok(None) => ElevateResult::task_failed(REGISTER_EXIT_ERROR),
        Err((ERROR_CANCELLED, _)) => ElevateResult::cancelled(),
        Err((_, msg)) => ElevateResult::start_failed(Some(msg)),
    }
}

fn interpret_debug_launch(res: Result<Option<i32>, (u32, String)>) -> ElevateResult {
    match res {
        Ok(_) => ElevateResult::ok(),
        Err((ERROR_CANCELLED, _)) => ElevateResult::cancelled(),
        Err((_, msg)) => ElevateResult::start_failed(Some(msg)),
    }
}

fn restart_elevated_with(
    is_debug: bool,
    core_exe: Option<&Path>,
    run_elevated: impl FnOnce(
        &Path,
        Option<&str>,
        Option<Duration>,
    ) -> Result<Option<i32>, (u32, String)>,
    kill_core: impl FnOnce() -> Result<(), String>,
    task_runner: impl FnOnce() -> Result<(), String>,
    fallback_start: impl FnOnce(),
) -> ElevateResult {
    let Some(core) = core_exe else {
        return ElevateResult::start_failed(Some(format!("cannot locate {CORE_EXE}")));
    };
    if !core.is_absolute() || !core.is_file() {
        return ElevateResult::start_failed(Some(format!("{} not found", core.display())));
    }
    if is_debug {
        if let Err(e) = kill_core() {
            fallback_start();
            return ElevateResult::kill_failed(e);
        }
        let res = interpret_debug_launch(run_elevated(core, None, None));
        if res.status != "ok" {
            fallback_start();
        }
        return res;
    }
    let reg = interpret_register_exit(run_elevated(
        core,
        Some("--register-task"),
        Some(REGISTER_TIMEOUT),
    ));
    if reg.status != "ok" {
        return reg;
    }
    if let Err(e) = kill_core() {
        fallback_start();
        return ElevateResult::kill_failed(e);
    }
    std::thread::sleep(Duration::from_secs(1));
    match task_runner() {
        Ok(()) => ElevateResult::ok(),
        Err(e) => {
            fallback_start();
            ElevateResult::start_failed(Some(e))
        }
    }
}

fn restart_elevated(app: &AppHandle) -> ElevateResult {
    let core = core_exe_path();
    let hwnd = app
        .get_webview_window("main")
        .and_then(|w| w.hwnd().ok())
        .map_or(0, |h| h.0 as isize);
    let result = restart_elevated_with(
        cfg!(debug_assertions),
        core.as_deref(),
        |exe, args, timeout| shell_execute_runas(hwnd, exe, args, timeout),
        kill_core_process,
        run_task,
        || {
            let _ = spawn_core(app);
        },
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
    use sysvane_wire::{REGISTER_EXIT_DATA_DIR, REGISTER_EXIT_UNSAFE_EXE};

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
    fn interpret_register_exit_maps_wire_codes_and_cancel() {
        assert_eq!(interpret_register_exit(Ok(Some(0))), ElevateResult::ok());
        assert_eq!(
            interpret_register_exit(Ok(Some(REGISTER_EXIT_ERROR))),
            ElevateResult::task_failed(REGISTER_EXIT_ERROR)
        );
        assert_eq!(
            interpret_register_exit(Ok(Some(REGISTER_EXIT_DATA_DIR))),
            ElevateResult::task_failed(REGISTER_EXIT_DATA_DIR)
        );
        assert_eq!(
            interpret_register_exit(Ok(Some(REGISTER_EXIT_UNSAFE_EXE))),
            ElevateResult::task_failed(REGISTER_EXIT_UNSAFE_EXE)
        );
        assert_eq!(
            interpret_register_exit(Ok(None)),
            ElevateResult::task_failed(REGISTER_EXIT_ERROR)
        );
        assert_eq!(
            interpret_register_exit(Err((ERROR_CANCELLED, "cancelled".into()))),
            ElevateResult::cancelled()
        );
        assert_eq!(
            interpret_register_exit(Err((5, "access denied".into()))),
            ElevateResult::start_failed(Some("access denied".into()))
        );
    }

    #[test]
    fn interpret_debug_launch_maps_cancel_and_errors() {
        assert_eq!(interpret_debug_launch(Ok(Some(0))), ElevateResult::ok());
        assert_eq!(interpret_debug_launch(Ok(None)), ElevateResult::ok());
        assert_eq!(
            interpret_debug_launch(Err((ERROR_CANCELLED, "cancelled".into()))),
            ElevateResult::cancelled()
        );
        assert_eq!(
            interpret_debug_launch(Err((2, "file not found".into()))),
            ElevateResult::start_failed(Some("file not found".into()))
        );
    }

    #[test]
    fn debug_restart_kills_launches_without_wait_and_restores_on_cancel() {
        let tmp = std::env::temp_dir().join(format!("sysvane-proc-dbg-{}.exe", std::process::id()));
        std::fs::write(&tmp, b"fake").unwrap();

        let killed = Cell::new(false);
        let restored = Cell::new(false);
        let task_ran = Cell::new(false);
        let res = restart_elevated_with(
            true,
            Some(&tmp),
            |_, args, wait| {
                assert_eq!(args, None);
                assert_eq!(wait, None, "debug launch must not wait for core");
                Err((ERROR_CANCELLED, "cancelled".into()))
            },
            || {
                killed.set(true);
                Ok(())
            },
            || {
                task_ran.set(true);
                Ok(())
            },
            || restored.set(true),
        );
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(res, ElevateResult::cancelled());
        assert!(killed.get());
        assert!(restored.get(), "cancelled debug launch must restore core");
        assert!(!task_ran.get(), "debug must never run scheduled task");
    }

    #[test]
    fn debug_restart_stops_and_reports_when_kill_fails() {
        let tmp =
            std::env::temp_dir().join(format!("sysvane-proc-kill-{}.exe", std::process::id()));
        std::fs::write(&tmp, b"fake").unwrap();

        let uac_called = Cell::new(false);
        let restored = Cell::new(false);
        let res = restart_elevated_with(
            true,
            Some(&tmp),
            |_, _, _| {
                uac_called.set(true);
                Ok(Some(0))
            },
            || Err("cannot terminate".into()),
            || Ok(()),
            || restored.set(true),
        );
        let _ = std::fs::remove_file(&tmp);
        assert!(!uac_called.get());
        assert!(restored.get(), "kill failure must also call fallback_start");
        assert_eq!(res.status, "kill_failed");
        assert_eq!(res.detail.as_deref(), Some("cannot terminate"));
    }

    #[test]
    fn release_restart_registers_first_and_restores_if_task_run_fails() {
        let tmp = std::env::temp_dir().join(format!("sysvane-proc-rel-{}.exe", std::process::id()));
        std::fs::write(&tmp, b"fake").unwrap();

        // Cancel during --register-task must NOT kill the running core.
        let killed = Cell::new(false);
        let cancel = restart_elevated_with(
            false,
            Some(&tmp),
            |_, args, wait| {
                assert_eq!(args, Some("--register-task"));
                assert!(wait.is_some());
                Err((ERROR_CANCELLED, "cancelled".into()))
            },
            || {
                killed.set(true);
                Ok(())
            },
            || Ok(()),
            || {},
        );
        assert_eq!(cancel, ElevateResult::cancelled());
        assert!(!killed.get());

        // Task start failure after killing old core must restore the core and report start_failed.
        let restored = Cell::new(false);
        let failed = restart_elevated_with(
            false,
            Some(&tmp),
            |_, args, _| {
                assert_eq!(args, Some("--register-task"));
                Ok(Some(0))
            },
            || {
                killed.set(true);
                Ok(())
            },
            || Err("task missing".into()),
            || restored.set(true),
        );
        let _ = std::fs::remove_file(&tmp);
        assert!(killed.get());
        assert!(restored.get());
        assert_eq!(failed.status, "start_failed");
        assert_eq!(failed.detail.as_deref(), Some("task missing"));
    }
}
