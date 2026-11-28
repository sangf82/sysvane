use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{
    AppHandle, LogicalSize, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

const FLYOUT: (f64, f64) = (320.0, 480.0);
const IDENTIFY: f64 = 200.0;

pub struct Flyout(pub bool);

#[tauri::command]
pub fn is_flyout(mode: State<Flyout>) -> bool {
    mode.0
}

/// Shows the number of Windows display `number` ("Display 2" is `\\.\DISPLAY2`) on that monitor for 2 s, like
/// Windows Settings does. A small borderless window that ignores the mouse; the UI never touches the monitor itself.
#[tauri::command]
pub async fn identify_monitor(app: AppHandle, number: u32) -> Result<(), String> {
    let label = format!("identify-{number}");
    if app.get_webview_window(&label).is_some() {
        return Ok(());
    }
    let suffix = format!("DISPLAY{number}");
    let monitor = app
        .available_monitors()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|m| {
            m.name()
                .is_some_and(|n| n.to_uppercase().ends_with(&suffix))
        })
        .ok_or("no monitor with that number")?;
    let side = (IDENTIFY * monitor.scale_factor()) as i32;
    let (at, area) = (monitor.position(), monitor.size());
    let win = WebviewWindowBuilder::new(
        &app,
        label,
        WebviewUrl::App(format!("index.html?identify={number}").into()),
    )
    .visible(false)
    .decorations(false)
    .shadow(false)
    .resizable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .build()
    .map_err(|e| e.to_string())?;
    let _ = win.set_size(PhysicalSize::new(side, side));
    let _ = win.set_position(PhysicalPosition::new(
        at.x + (area.width as i32 - side) / 2,
        at.y + (area.height as i32 - side) / 2,
    ));
    let _ = win.set_ignore_cursor_events(true);
    let _ = win.show();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        let _ = win.close();
    });
    Ok(())
}

/// Esc in the flyout. Does nothing in the dashboard window.
#[tauri::command]
pub fn close_flyout(app: AppHandle, mode: State<Flyout>) {
    if mode.0 {
        app.exit(0);
    }
}

/// Opens the full dashboard as a new process, then closes the flyout.
#[tauri::command]
pub fn open_dashboard(app: AppHandle) {
    if let Ok(exe) = std::env::current_exe()
        && Command::new(exe).spawn().is_ok()
    {
        app.exit(0);
    }
}

/// Opens `%ProgramData%\SysVane\logs` in Explorer as the current user. Path is fixed in Rust, never taken from the webview.
#[tauri::command]
pub fn open_log_folder() -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    const REPARSE_POINT: u32 = 0x400;
    let is_real_dir = |p: &std::path::Path| -> Result<(), String> {
        let meta = std::fs::symlink_metadata(p).map_err(|e| e.to_string())?;
        if !meta.is_dir() || meta.file_attributes() & REPARSE_POINT != 0 {
            return Err("log folder is missing or not a regular folder".into());
        }
        Ok(())
    };
    let base = std::env::var_os("ProgramData").map_or_else(
        || std::path::PathBuf::from(r"C:\ProgramData"),
        std::path::PathBuf::from,
    );
    let sysvane = base.join("SysVane");
    is_real_dir(&sysvane)?;
    let dir = sysvane.join("logs");
    is_real_dir(&dir)?;
    let explorer = std::env::var_os("SystemRoot")
        .map_or_else(
            || std::path::PathBuf::from(r"C:\Windows"),
            std::path::PathBuf::from,
        )
        .join("explorer.exe");
    Command::new(explorer)
        .arg(&dir)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Small frameless window above the taskbar, closed when it loses focus.
pub fn place_flyout(app: &AppHandle, win: &WebviewWindow) {
    let _ = win.set_decorations(false);
    let _ = win.set_always_on_top(true);
    let _ = win.set_skip_taskbar(true);
    let _ = win.set_resizable(false);
    let _ = win.set_min_size(Some(LogicalSize::new(FLYOUT.0, FLYOUT.1)));
    let _ = win.set_size(LogicalSize::new(FLYOUT.0, FLYOUT.1));
    if let Ok(Some(monitor)) = win.primary_monitor() {
        let area = monitor.work_area();
        let scale = win.scale_factor().unwrap_or(1.0);
        let (w, h, gap) = (
            (FLYOUT.0 * scale) as i32,
            (FLYOUT.1 * scale) as i32,
            (12.0 * scale) as i32,
        );
        let _ = win.set_position(PhysicalPosition::new(
            area.position.x + area.size.width as i32 - w - gap,
            area.position.y + area.size.height as i32 - h - gap,
        ));
    }
    // Right after a tray click the taskbar takes the foreground back. During the first 1.5 s
    // a focus loss is taken back instead of closing, and a window that never had focus stays open.
    let opened = std::time::Instant::now();
    let had_focus = Arc::new(AtomicBool::new(false));
    let (app, same_win) = (app.clone(), win.clone());
    win.on_window_event(move |event| {
        if let WindowEvent::Focused(focused) = event {
            if *focused {
                had_focus.store(true, Ordering::Relaxed);
            } else if opened.elapsed() < Duration::from_millis(1500) {
                let _ = same_win.set_focus();
            } else if had_focus.load(Ordering::Relaxed) {
                app.exit(0);
            }
        }
    });
}
