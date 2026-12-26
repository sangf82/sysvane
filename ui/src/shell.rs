//! The window: navigation on the left, the open page on the right. The navigation is its own
//! cached view, so a new snapshot redraws the page only.
//! Also owns the one-click Admin elevation state and top notice banner shared with Settings.

use crate::i18n::{t, tf};
use crate::pages::{PAGES, PageId};
use crate::store::{Link, Store};
use crate::theme::{self, PRIMARY_DEEP, Scheme};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable};
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::{HashMap, HashSet};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysvane_ui_logic::metrics;
use sysvane_wire::{
    CORE_EXE, CORE_TASK, Host, REGISTER_EXIT_DATA_DIR, REGISTER_EXIT_ERROR,
    REGISTER_EXIT_UNSAFE_EXE,
};

const SIDEBAR: f32 = 188.;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ERROR_CANCELLED: u32 = 1223;
const TASKKILL_NOT_FOUND: i32 = 128;
const REGISTER_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElevateError {
    Cancelled,
    TaskFailed(i32),
    KillFailed(String),
    StartFailed(Option<String>),
    NotElevated,
}

impl ElevateError {
    fn message(&self) -> String {
        match self {
            Self::Cancelled => t(
                "Administrator prompt was cancelled. Click Restart as administrator and choose Yes to continue.",
            )
            .into(),
            Self::TaskFailed(REGISTER_EXIT_DATA_DIR) => t(
                "Could not register the SysVane Core task because the data folder was rejected. Back up or rename %ProgramData%\\SysVane once as administrator, then try again.",
            )
            .into(),
            Self::TaskFailed(REGISTER_EXIT_UNSAFE_EXE) => t(
                "Could not register the SysVane Core task because sysvane-core.exe is not inside a trusted Program Files folder. Install SysVane to Program Files and try again.",
            )
            .into(),
            Self::TaskFailed(_) => {
                t("Could not register the SysVane Core task. Try again or reinstall SysVane.").into()
            }
            Self::KillFailed(detail) => tf(
                "Could not stop the running sysvane-core process: {why}",
                &[("why", detail)],
            ),
            Self::StartFailed(Some(detail)) => tf(
                "Could not start sysvane-core with administrator rights: {why}",
                &[("why", detail)],
            ),
            Self::StartFailed(None) => t(
                "Could not start sysvane-core with administrator rights. Check that sysvane-core.exe is present and try again.",
            )
            .into(),
            Self::NotElevated => t(
                "sysvane-core did not restart with administrator rights. Check the log folder or try again.",
            )
            .into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum NoticeKind {
    Admin,
    Trust,
    Quarantined,
    PawnIo,
    NoTemp,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Banner {
    Offline(String),
    Admin {
        elevating: bool,
        error: Option<ElevateError>,
    },
    Trust(String),
    Quarantined(String),
    PawnIo,
    NoTemp,
}

impl Banner {
    fn kind(&self) -> Option<NoticeKind> {
        match self {
            Self::Offline(_) => None,
            Self::Admin { .. } => Some(NoticeKind::Admin),
            Self::Trust(_) => Some(NoticeKind::Trust),
            Self::Quarantined(_) => Some(NoticeKind::Quarantined),
            Self::PawnIo => Some(NoticeKind::PawnIo),
            Self::NoTemp => Some(NoticeKind::NoTemp),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Offline(state) => tf(
                "These are the last values received. {state}",
                &[("state", state)],
            ),
            Self::Admin {
                elevating: true, ..
            } => t("Restarting with administrator rights…").into(),
            Self::Admin {
                error: Some(err), ..
            } => err.message(),
            Self::Admin {
                elevating: false,
                error: None,
            } => t(
                "Administrator rights are needed to read CPU temperature and control devices. Settings changed in normal mode are saved separately.",
            )
            .into(),
            Self::Trust(why) => tf("Data folder is not trusted: {why}", &[("why", why)]),
            Self::Quarantined(name) => tf(
                "Old data folder was moved to {name} to keep your files safe. SysVane started with default settings.",
                &[("name", name)],
            ),
            Self::PawnIo => {
                t("PawnIO is not installed. Reinstall SysVane to restore CPU temperature.").into()
            }
            Self::NoTemp => t("CPU temperature unavailable").into(),
        }
    }
}

struct ElevationWaiter {
    senders: Mutex<Vec<async_channel::Sender<()>>>,
    expired: AtomicBool,
}

/// Shared elevation state so `Shell` and `Settings` stay in sync without touching `pages/mod.rs`.
#[derive(Default)]
pub struct Elevation {
    pub busy: bool,
    pub error: Option<ElevateError>,
    /// True after 5 s connected with admin + PawnIO and still no CPU temperature reading.
    no_temp: bool,
    /// Signals when the active `restart_elevated` thread returns, so app shutdown can wait.
    in_flight: Option<Arc<ElevationWaiter>>,
    dismissed: HashSet<NoticeKind>,
}

struct SharedElevation(Entity<Elevation>);

impl Global for SharedElevation {}

pub fn elevation_entity(cx: &App) -> Option<Entity<Elevation>> {
    cx.try_global::<SharedElevation>().map(|g| g.0.clone())
}

/// When `restart_elevated` is running, returns a receiver that fires when it finishes or after 35 s.
/// On timeout, marks `expired` (so the worker will not kill the core afterward) and calls
/// `fallback_start_core()` before unblocking exit.
pub fn elevation_done_rx(cx: &App) -> Option<async_channel::Receiver<()>> {
    let waiter = elevation_entity(cx)?.read(cx).in_flight.clone()?;
    let (tx, rx) = async_channel::bounded(1);
    if let Ok(mut list) = waiter.senders.lock() {
        list.push(tx.clone());
    } else {
        return None;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(35));
        waiter.expired.store(true, Ordering::SeqCst);
        fallback_start_core();
        let _ = tx.try_send(());
    });
    Some(rx)
}

/// Requests one-click restart of `sysvane-core.exe` with administrator rights (`runas`).
/// Uses `ShellExecuteExW` directly (no PowerShell, no temp files) and waits up to 20 s for
/// the reconnecting core to report `host.admin = true`.
pub fn request_elevate(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let Some(elev) = elevation_entity(cx) else {
        return;
    };
    if elev.read(cx).busy {
        return;
    }
    let waiter = Arc::new(ElevationWaiter {
        senders: Mutex::new(Vec::new()),
        expired: AtomicBool::new(false),
    });
    elev.update(cx, |e, cx| {
        e.busy = true;
        e.error = None;
        e.in_flight = Some(waiter.clone());
        e.dismissed.remove(&NoticeKind::Admin);
        cx.notify();
    });
    let hwnd = window_hwnd(window);
    let (tx, rx) = async_channel::bounded(1);
    let waiter_bg = waiter.clone();
    std::thread::spawn(move || {
        let result = restart_elevated(hwnd, &waiter_bg.expired);
        if let Ok(mut list) = waiter_bg.senders.lock() {
            for w in list.drain(..) {
                let _ = w.try_send(());
            }
        }
        let _ = tx.send_blocking(result);
    });
    let elev_bg = elev.clone();
    cx.spawn(async move |cx| {
        let result = rx
            .recv()
            .await
            .unwrap_or_else(|_| Err(ElevateError::StartFailed(Some("worker stopped".into()))));
        elev_bg.update(cx, |e, _| {
            e.in_flight = None;
        });
        if let Err(err) = result {
            // R3: if the user retried while offline and cancelled/failed, restore the core.
            let online = store.read_with(cx, |s, _| s.online());
            if !online {
                std::thread::spawn(fallback_start_core);
            }
            elev_bg.update(cx, |e, cx| {
                e.busy = false;
                e.error = Some(err);
                cx.notify();
            });
            return;
        }
        // Poll up to 20 s for the reconnected core to report `host.admin == true`.
        let mut elevated = false;
        for _ in 0..20 {
            let is_admin =
                store.read_with(cx, |s, _| s.snap.as_ref().is_some_and(|sn| sn.host.admin));
            if is_admin {
                elevated = true;
                break;
            }
            cx.background_executor().timer(Duration::from_secs(1)).await;
        }
        let (is_admin, online) = store.read_with(cx, |s, _| {
            (s.snap.as_ref().is_some_and(|sn| sn.host.admin), s.online())
        });
        let ok = elevated || is_admin;
        if !ok && !online {
            // Mirror `App.tsx`: restore core when elevation finishes without a live connection.
            std::thread::spawn(fallback_start_core);
        }
        elev_bg.update(cx, |e, cx| {
            e.busy = false;
            e.error = if ok {
                None
            } else {
                Some(ElevateError::NotElevated)
            };
            cx.notify();
        });
    })
    .detach();
}

fn window_hwnd(window: &Window) -> isize {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return 0;
    };
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => h.hwnd.get(),
        _ => 0,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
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

fn fallback_start_core() {
    if !cfg!(debug_assertions) && run_task().is_ok() {
        return;
    }
    if let Some(core) = core_exe_path().filter(|p| p.is_file()) {
        let _ = Command::new(core).spawn();
    }
}

/// Launches `exe` directly with UAC (`runas`). No PowerShell, no temp files.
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
                // SAFETY: balances a successful `CoInitializeEx` on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }
    // SAFETY: worker thread COM initialization, balanced by `ComGuard`.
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
            // SAFETY: `handle` is owned here and closed immediately after.
            let waited = unsafe { WaitForSingleObject(handle, ms) };
            match waited {
                WAIT_OBJECT_0 => {
                    let mut exit_code: u32 = 0;
                    // SAFETY: `handle` is valid and `exit_code` is writable.
                    let got = unsafe { GetExitCodeProcess(handle, &mut exit_code) != 0 };
                    if got {
                        Ok(Some(exit_code as i32))
                    } else {
                        // SAFETY: reads thread-local Win32 error state.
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
                    // SAFETY: reads thread-local Win32 error state.
                    let code = unsafe { GetLastError() };
                    Err((
                        code,
                        std::io::Error::from_raw_os_error(code as i32).to_string(),
                    ))
                }
            }
        }
    };
    // SAFETY: `handle` came from `ShellExecuteExW` with `SEE_MASK_NOCLOSEPROCESS`.
    unsafe { CloseHandle(handle) };
    result
}

fn interpret_register_exit(res: Result<Option<i32>, (u32, String)>) -> Result<(), ElevateError> {
    match res {
        Ok(Some(0)) => Ok(()),
        Ok(Some(code)) => Err(ElevateError::TaskFailed(code)),
        Ok(None) => Err(ElevateError::TaskFailed(REGISTER_EXIT_ERROR)),
        Err((ERROR_CANCELLED, _)) => Err(ElevateError::Cancelled),
        Err((_, msg)) => Err(ElevateError::StartFailed(Some(msg))),
    }
}

fn interpret_debug_launch(res: Result<Option<i32>, (u32, String)>) -> Result<(), ElevateError> {
    match res {
        Ok(_) => Ok(()),
        Err((ERROR_CANCELLED, _)) => Err(ElevateError::Cancelled),
        Err((_, msg)) => Err(ElevateError::StartFailed(Some(msg))),
    }
}

fn restart_elevated_with(
    is_debug: bool,
    core_exe: Option<&Path>,
    expired: &AtomicBool,
    run_elevated: impl FnOnce(
        &Path,
        Option<&str>,
        Option<Duration>,
    ) -> Result<Option<i32>, (u32, String)>,
    kill_core: impl FnOnce() -> Result<(), String>,
    task_runner: impl FnOnce() -> Result<(), String>,
    fallback_start: impl FnOnce(),
) -> Result<(), ElevateError> {
    let Some(core) = core_exe else {
        return Err(ElevateError::StartFailed(Some(format!(
            "cannot locate {CORE_EXE}"
        ))));
    };
    if !core.is_absolute() || !core.is_file() {
        return Err(ElevateError::StartFailed(Some(format!(
            "{} not found",
            core.display()
        ))));
    }
    if is_debug {
        if expired.load(Ordering::SeqCst) {
            return Err(ElevateError::Cancelled);
        }
        if let Err(e) = kill_core() {
            fallback_start();
            return Err(ElevateError::KillFailed(e));
        }
        let res = interpret_debug_launch(run_elevated(core, None, None));
        if res.is_err() {
            fallback_start();
        }
        return res;
    }
    interpret_register_exit(run_elevated(
        core,
        Some("--register-task"),
        Some(REGISTER_TIMEOUT),
    ))?;
    // R1: do not kill the running core after the shutdown wait deadline already expired.
    if expired.load(Ordering::SeqCst) {
        return Err(ElevateError::Cancelled);
    }
    if let Err(e) = kill_core() {
        fallback_start();
        return Err(ElevateError::KillFailed(e));
    }
    std::thread::sleep(Duration::from_secs(1));
    match task_runner() {
        Ok(()) => Ok(()),
        Err(e) => {
            fallback_start();
            Err(ElevateError::StartFailed(Some(e)))
        }
    }
}

fn restart_elevated(hwnd: isize, expired: &AtomicBool) -> Result<(), ElevateError> {
    let core = core_exe_path();
    restart_elevated_with(
        cfg!(debug_assertions),
        core.as_deref(),
        expired,
        |exe, args, timeout| shell_execute_runas(hwnd, exe, args, timeout),
        kill_core_process,
        run_task,
        fallback_start_core,
    )
}

/// Priority-ordered notice selector matching `desktop/src/lib/notice.ts`.
fn select_banner(
    online: bool,
    link_label: &str,
    host: &Host,
    has_cpu_temp: bool,
    elevation: &Elevation,
    dismissed_quarantined: Option<&str>,
) -> Option<Banner> {
    if elevation.busy {
        return Some(Banner::Admin {
            elevating: true,
            error: None,
        });
    }
    if !online {
        // C1/R4: keep retryable elevation error visible when offline, unless dismissed or cancelled.
        if !host.admin
            && !elevation.dismissed.contains(&NoticeKind::Admin)
            && let Some(err) = &elevation.error
            && *err != ElevateError::Cancelled
        {
            return Some(Banner::Admin {
                elevating: false,
                error: Some(err.clone()),
            });
        }
        return Some(Banner::Offline(link_label.to_string()));
    }
    if !host.admin {
        if elevation.dismissed.contains(&NoticeKind::Admin) {
            return None;
        }
        return Some(Banner::Admin {
            elevating: false,
            error: elevation.error.clone(),
        });
    }
    if let Some(detail) = &host.data_dir_error
        && !elevation.dismissed.contains(&NoticeKind::Trust)
    {
        return Some(Banner::Trust(detail.clone()));
    }
    if let Some(name) = &host.quarantined_data_dir
        && dismissed_quarantined != Some(name.as_str())
    {
        return Some(Banner::Quarantined(name.clone()));
    }
    if !host.pawnio && !elevation.dismissed.contains(&NoticeKind::PawnIo) {
        return Some(Banner::PawnIo);
    }
    if elevation.no_temp && !has_cpu_temp && !elevation.dismissed.contains(&NoticeKind::NoTemp) {
        return Some(Banner::NoTemp);
    }
    None
}

fn left(icon: Option<(IconName, Hsla)>, label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .gap_2()
        .children(icon.map(|(i, color)| Icon::new(i).text_color(color)))
        .child(label.into())
}

struct Sidebar {
    store: Entity<Store>,
}

impl Sidebar {
    fn nav(&self, id: PageId, cx: &App) -> AnyElement {
        let page = id.page();
        let store = self.store.clone();
        let active = self.store.read(cx).page == id;
        let (text, icon) = if active {
            (cx.theme().foreground, rgb(PRIMARY_DEEP).into())
        } else {
            (cx.theme().muted_foreground, cx.theme().muted_foreground)
        };
        let label = t(page.label);
        Button::new(page.label)
            .ghost()
            .w_full()
            .selected(active)
            // Not `aria_selected`: on a button it takes UIA's Invoke away. The name says it instead.
            .accessibility_label(if active {
                tf("{page}, current page", &[("page", label)])
            } else {
                label.to_string()
            })
            // A Button centres its content; one full-width child keeps it left.
            .child(left(Some((page.icon.clone(), icon)), label).text_color(text))
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.open(id, "", cx)))
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let link = self.store.read(cx).link.clone();
        let scheme = self.store.read(cx).scheme;
        let dot = match link {
            Link::Connected => cx.theme().primary,
            Link::Mismatch(_) | Link::Bad(_) | Link::Denied => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let mut nav = Vec::new();
        let mut group = "";
        for page in PAGES {
            if page.group != group {
                group = page.group;
                nav.push(if group.is_empty() {
                    div()
                        .my_2()
                        .mx_3()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .into_any_element()
                } else {
                    div()
                        .id(SharedString::from(format!("group-{group}")))
                        .role(Role::Label)
                        .aria_value(t(group))
                        .px_3()
                        .pt_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(group).to_uppercase())
                        .into_any_element()
                });
            }
            nav.push(self.nav(page.id, cx));
        }
        let lang = self.store.read(cx).lang;
        let theme_text = tf("Theme: {mode}", &[("mode", t(scheme.label()))]);
        let lang_text = tf("Language: {mode}", &[("mode", lang.label())]);
        let languages = self.store.clone();
        let store = self.store.clone();
        div()
            .flex()
            .flex_col()
            .size_full()
            .p_2()
            .gap_1()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .children(nav)
            .child(div().flex_1())
            .child(
                Button::new("theme")
                    .ghost()
                    .w_full()
                    .accessibility_label(theme_text.clone())
                    .child(left(None, theme_text))
                    .on_click(move |_, _, cx| {
                        store.update(cx, |s, cx| s.set_scheme(s.scheme.next(), cx))
                    }),
            )
            .child(
                Button::new("language")
                    .ghost()
                    .w_full()
                    .accessibility_label(lang_text.clone())
                    .child(left(None, lang_text))
                    .on_click(move |_, _, cx| {
                        languages.update(cx, |s, cx| s.set_lang(s.lang.next(), cx))
                    }),
            )
            .child(
                div()
                    .id("link-status")
                    .role(Role::Status)
                    .aria_label(link.label())
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().flex_none().mt_1().size_2().rounded_full().bg(dot))
                    .child(div().min_w_0().child(link.label())),
            )
    }
}

/// The line above the page: what is old or missing. It takes its own row and covers nothing.
fn notice(store: &Store, elevation: &Elevation) -> Option<Banner> {
    let snap = store.snap.as_ref()?;
    let has_cpu_temp = metrics::cpu_temp(&snap.temps).is_some();
    select_banner(
        store.online(),
        &store.link.label(),
        &snap.host,
        has_cpu_temp,
        elevation,
        store.dismissed_quarantined.as_deref(),
    )
}

/// Shown instead of every page while there is nothing to show: no data yet, or a core of another
/// version. Pages are never built or drawn without a snapshot.
fn blocked(store: &Store) -> Option<(&'static str, String)> {
    if store.snap.is_some() {
        return None;
    }
    let title = match store.link {
        Link::Mismatch(_) => t("Update SysVane"),
        _ => t("Waiting for the core"),
    };
    Some((title, store.link.label()))
}

pub struct Shell {
    store: Entity<Store>,
    elevation: Entity<Elevation>,
    sidebar: Entity<Sidebar>,
    scheme: Scheme,
    /// Built on first visit, then kept so a page keeps its state.
    views: HashMap<PageId, AnyView>,
}

impl Shell {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let elevation = cx.new(|_| Elevation::default());
        cx.set_global(SharedElevation(elevation.clone()));

        let scheme = store.read(cx).scheme;
        theme::apply(scheme, window, cx);
        cx.observe_window_appearance(window, |this, window, cx| {
            theme::apply(this.scheme, window, cx);
        })
        .detach();

        let sidebar = cx.new(|cx| {
            let key = |s: &Store| (s.page, s.link.clone(), s.scheme, s.lang);
            let mut last = key(store.read(cx));
            cx.observe(&store, move |_, store, cx| {
                let now = key(store.read(cx));
                if now != last {
                    last = now;
                    cx.notify();
                }
            })
            .detach();
            Sidebar {
                store: store.clone(),
            }
        });

        let elev_obs = elevation.clone();
        let store_timer = store.clone();
        let mut judging_no_temp = false;
        let key = |s: &Store, e: &Elevation| (s.page, s.scheme, s.lang, notice(s, e), blocked(s));
        let mut last = key(store.read(cx), elevation.read(cx));
        cx.observe_in(&store, window, move |this, store, window, cx| {
            let (is_admin, has_pawnio, online) = {
                let s = store.read(cx);
                let admin = s.snap.as_ref().is_some_and(|sn| sn.host.admin);
                let pawnio = s.snap.as_ref().is_some_and(|sn| sn.host.pawnio);
                (admin, pawnio, s.online())
            };
            if is_admin && elev_obs.read(cx).error.is_some() {
                elev_obs.update(cx, |e, cx| {
                    e.error = None;
                    cx.notify();
                });
            }
            // V10: mirror App.tsx's 5 s check for missing CPU temperature when admin + PawnIO are ready.
            if (!online || !is_admin || !has_pawnio)
                && (judging_no_temp || elev_obs.read(cx).no_temp)
            {
                judging_no_temp = false;
                elev_obs.update(cx, |e, cx| {
                    e.no_temp = false;
                    cx.notify();
                });
            } else if online && is_admin && has_pawnio && !judging_no_temp {
                judging_no_temp = true;
                let elev_t = elev_obs.clone();
                let store_t = store_timer.clone();
                cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                    let still_missing = store_t.read_with(cx, |s, _| {
                        s.online()
                            && s.snap.as_ref().is_some_and(|sn| {
                                sn.host.admin
                                    && sn.host.pawnio
                                    && metrics::cpu_temp(&sn.temps).is_none()
                            })
                    });
                    if still_missing {
                        elev_t.update(cx, |e, cx| {
                            e.no_temp = true;
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            let now = key(store.read(cx), elev_obs.read(cx));
            if now != last {
                last = now;
                let scheme = store.read(cx).scheme;
                if scheme != this.scheme {
                    this.scheme = scheme;
                    theme::apply(scheme, window, cx);
                }
                // A new language changes text in views that did not otherwise change.
                window.refresh();
                cx.notify();
            }
        })
        .detach();

        cx.observe(&elevation, |_, _, cx| cx.notify()).detach();

        Self {
            store,
            elevation,
            sidebar,
            scheme,
            views: HashMap::new(),
        }
    }

    fn dismiss(&mut self, banner: &Banner, cx: &mut Context<Self>) {
        let Some(kind) = banner.kind() else {
            return;
        };
        if let Banner::Quarantined(name) = banner {
            let name = name.clone();
            self.store
                .update(cx, |s, cx| s.set_dismissed_quarantined(Some(name), cx));
            return;
        }
        self.elevation.update(cx, |e, cx| {
            e.dismissed.insert(kind);
            cx.notify();
        });
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let page = store.page;
        let banner = notice(store, self.elevation.read(cx));
        let stale = store.snap.is_some() && !store.online();
        let content = match blocked(store) {
            Some((title, text)) => div()
                .id("blocked")
                .role(Role::Status)
                .aria_label(format!("{title}. {text}"))
                .flex()
                .flex_col()
                .gap_2()
                .p_6()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(div().text_color(cx.theme().muted_foreground).child(text))
                .into_any_element(),
            None => {
                let handle = self.store.clone();
                self.views
                    .entry(page)
                    .or_insert_with(|| (page.page().build)(handle, window, cx))
                    .clone()
                    .into_any_element()
            }
        };
        let banner_el = banner.map(|b| {
            let text = b.text();
            let admin_action = match &b {
                Banner::Admin { elevating, error } => Some((*elevating, error.is_some())),
                _ => None,
            };
            let dismiss_kind = b.kind();
            let is_busy = admin_action.is_some_and(|(busy, _)| busy);
            let store_btn = self.store.clone();
            let banner_for_dismiss = b.clone();
            div()
                .id("notice")
                .role(Role::Status)
                .aria_label(text.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_none()
                .px_6()
                .py_2()
                .text_xs()
                .bg(cx.theme().sidebar)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(div().flex_1().min_w_0().child(text))
                .children((admin_action.is_some() || dismiss_kind.is_some()).then(|| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .children(admin_action.map(|(busy, had_error)| {
                            let label = if busy {
                                t("Restarting…")
                            } else if had_error {
                                t("Try again")
                            } else {
                                t("Restart as administrator")
                            };
                            Button::new("elevate-banner")
                                .primary()
                                .xsmall()
                                .disabled(busy)
                                .label(label)
                                .accessibility_label(label)
                                .on_click(move |_, window, cx| {
                                    request_elevate(store_btn.clone(), window, cx);
                                })
                        }))
                        .children(dismiss_kind.map(|_| {
                            Button::new("dismiss-notice")
                                .ghost()
                                .xsmall()
                                .disabled(is_busy)
                                .label(t("Dismiss"))
                                .accessibility_label(t("Dismiss"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss(&banner_for_dismiss, cx);
                                }))
                        }))
                }))
        });
        // A reused cached view adds nothing to the accessibility tree, so the sidebar is only
        // cached while no UI Automation client is listening.
        let sidebar = AnyView::from(self.sidebar.clone());
        let sidebar = if window.is_a11y_active() {
            sidebar.into_any_element()
        } else {
            sidebar
                .cached(StyleRefinement::default().size_full())
                .into_any_element()
        };
        div()
            .flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_features(theme::tabular_numbers())
            .child(div().flex_none().w(px(SIDEBAR)).h_full().child(sidebar))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(banner_el)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .opacity(if stale { 0.6 } else { 1. })
                            .child(content),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Banner, ERROR_CANCELLED, ElevateError, Elevation, NoticeKind, interpret_debug_launch,
        interpret_register_exit, restart_elevated_with, select_banner,
    };
    use std::cell::Cell;
    use sysvane_wire::{REGISTER_EXIT_DATA_DIR, REGISTER_EXIT_ERROR, REGISTER_EXIT_UNSAFE_EXE};

    fn host(admin: bool, pawnio: bool) -> sysvane_wire::Host {
        let mut h = sysvane_wire::sample().host;
        h.admin = admin;
        h.pawnio = pawnio;
        h
    }

    #[test]
    fn notice_priority_matches_desktop_app() {
        let e = Elevation::default();
        let busy = Elevation {
            busy: true,
            ..Elevation::default()
        };
        // Elevating stays visible even while the old core is temporarily offline.
        assert_eq!(
            select_banner(false, "lost", &host(false, false), false, &busy, None),
            Some(Banner::Admin {
                elevating: true,
                error: None
            })
        );
        // C1: if elevation failed and the core did not come back up, keep the error and retry button.
        let failed = Elevation {
            error: Some(ElevateError::NotElevated),
            ..Elevation::default()
        };
        assert_eq!(
            select_banner(false, "lost", &host(false, false), false, &failed, None),
            Some(Banner::Admin {
                elevating: false,
                error: Some(ElevateError::NotElevated)
            })
        );
        // R4: dismissed or cancelled admin error while offline yields to the offline banner.
        let mut failed_dismissed = Elevation {
            error: Some(ElevateError::NotElevated),
            ..Elevation::default()
        };
        failed_dismissed.dismissed.insert(NoticeKind::Admin);
        assert!(matches!(
            select_banner(
                false,
                "lost",
                &host(false, false),
                false,
                &failed_dismissed,
                None
            ),
            Some(Banner::Offline(_))
        ));
        let cancelled = Elevation {
            error: Some(ElevateError::Cancelled),
            ..Elevation::default()
        };
        assert!(matches!(
            select_banner(false, "lost", &host(false, false), false, &cancelled, None),
            Some(Banner::Offline(_))
        ));
        assert!(matches!(
            select_banner(false, "lost", &host(false, false), false, &e, None),
            Some(Banner::Offline(_))
        ));
        assert_eq!(
            select_banner(true, "", &host(false, false), false, &e, None),
            Some(Banner::Admin {
                elevating: false,
                error: None
            })
        );
        let mut h = host(true, false);
        h.data_dir_error = Some("untrusted".into());
        h.quarantined_data_dir = Some("old-1".into());
        assert_eq!(
            select_banner(true, "", &h, false, &e, None),
            Some(Banner::Trust("untrusted".into()))
        );
        let mut e2 = Elevation::default();
        e2.dismissed.insert(NoticeKind::Trust);
        assert_eq!(
            select_banner(true, "", &h, false, &e2, None),
            Some(Banner::Quarantined("old-1".into()))
        );
        assert_eq!(
            select_banner(true, "", &h, false, &e2, Some("old-1")),
            Some(Banner::PawnIo)
        );
        // A different quarantined folder shows again even after the first was dismissed.
        h.quarantined_data_dir = Some("old-2".into());
        assert_eq!(
            select_banner(true, "", &h, false, &e2, Some("old-1")),
            Some(Banner::Quarantined("old-2".into()))
        );
        e2.dismissed.insert(NoticeKind::PawnIo);
        e2.no_temp = true;
        assert_eq!(
            select_banner(true, "", &h, false, &e2, Some("old-2")),
            Some(Banner::NoTemp)
        );
        assert_eq!(select_banner(true, "", &h, true, &e2, Some("old-2")), None);
        e2.dismissed.insert(NoticeKind::NoTemp);
        assert_eq!(select_banner(true, "", &h, false, &e2, Some("old-2")), None);
    }

    #[test]
    fn elevation_exit_codes_and_fallback_work() {
        assert_eq!(interpret_register_exit(Ok(Some(0))), Ok(()));
        assert_eq!(
            interpret_register_exit(Ok(Some(REGISTER_EXIT_DATA_DIR))),
            Err(ElevateError::TaskFailed(REGISTER_EXIT_DATA_DIR))
        );
        assert_eq!(
            interpret_register_exit(Ok(Some(REGISTER_EXIT_UNSAFE_EXE))),
            Err(ElevateError::TaskFailed(REGISTER_EXIT_UNSAFE_EXE))
        );
        assert_eq!(
            interpret_register_exit(Ok(None)),
            Err(ElevateError::TaskFailed(REGISTER_EXIT_ERROR))
        );
        assert_eq!(
            interpret_register_exit(Err((ERROR_CANCELLED, "cancel".into()))),
            Err(ElevateError::Cancelled)
        );
        assert_eq!(
            interpret_debug_launch(Err((ERROR_CANCELLED, "cancel".into()))),
            Err(ElevateError::Cancelled)
        );

        let tmp =
            std::env::temp_dir().join(format!("sysvane-gpui-elev-{}.exe", std::process::id()));
        std::fs::write(&tmp, b"fake").unwrap();
        let killed = Cell::new(false);
        let restored = Cell::new(false);
        // Cancel during release --register-task must not kill the running core.
        let expired = std::sync::atomic::AtomicBool::new(false);
        let r = restart_elevated_with(
            false,
            Some(&tmp),
            &expired,
            |_, args, wait| {
                assert_eq!(args, Some("--register-task"));
                assert!(wait.is_some());
                Err((ERROR_CANCELLED, "cancel".into()))
            },
            || {
                killed.set(true);
                Ok(())
            },
            || Ok(()),
            || restored.set(true),
        );
        assert_eq!(r, Err(ElevateError::Cancelled));
        assert!(!killed.get());
        assert!(!restored.get());

        // R1: expired deadline during release registration must not kill the running core.
        let killed_exp = Cell::new(false);
        let expired_late = std::sync::atomic::AtomicBool::new(false);
        let r2 = restart_elevated_with(
            false,
            Some(&tmp),
            &expired_late,
            |_, _, _| {
                expired_late.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(Some(0))
            },
            || {
                killed_exp.set(true);
                Ok(())
            },
            || Ok(()),
            || {},
        );
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(r2, Err(ElevateError::Cancelled));
        assert!(!killed_exp.get());
    }
}
