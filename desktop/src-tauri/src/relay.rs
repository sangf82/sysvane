use crate::core_proc::spawn_core;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;
use sysvane_wire::{
    COMMAND_PIPE_NAME, Command as CoreCommand, ControlId, ControlValue, DeviceId, PIPE_NAME,
    PROTOCOL,
};
use tauri::{AppHandle, Emitter};

/// Whether the connected core is elevated: 0 = unknown, 1 = no, 2 = yes.
static CORE_ADMIN: AtomicU8 = AtomicU8::new(0);

pub fn core_admin() -> Option<bool> {
    match CORE_ADMIN.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

fn parse_host_admin(line: &str) -> Option<bool> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    v.get("host")?.get("admin")?.as_bool()
}

/// The data folder of the active core (or the expected one when no snapshot has arrived yet).
pub fn data_dir() -> PathBuf {
    if let Some(elevated) = core_admin() {
        return sysvane_wire::data_dir(elevated);
    }
    let preferred = !cfg!(debug_assertions);
    let first = sysvane_wire::data_dir(preferred);
    if first.exists() {
        return first;
    }
    let fallback = sysvane_wire::data_dir(!preferred);
    if fallback.exists() { fallback } else { first }
}

/// Relays the core's JSON lines to the webview. The UI never touches hardware.
pub fn pump(app: AppHandle) {
    let mut first = true;
    loop {
        match File::open(PIPE_NAME) {
            Ok(pipe) => {
                let mut seen_admin = false;
                let _ = app.emit("core-status", true);
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    if !seen_admin && let Some(admin) = parse_host_admin(&line) {
                        CORE_ADMIN.store(if admin { 2 } else { 1 }, Ordering::Relaxed);
                        seen_admin = true;
                    }
                    let _ = app.emit("snapshot", line);
                }
                CORE_ADMIN.store(0, Ordering::Relaxed);
                let _ = app.emit("core-status", false);
            }
            // Only a core that is missing at launch is started. Later on a missing core means
            // the user chose Quit in the tray.
            Err(_) if first => {
                spawn_core(&app);
            }
            Err(_) => {}
        }
        first = false;
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// One command for the core. The webview can only name a device, a control and a value of the wire types;
/// the core checks them again. The core answers in its next snapshot, not here.
#[tauri::command]
pub fn send_command(
    device: DeviceId,
    control: ControlId,
    value: ControlValue,
) -> Result<(), String> {
    use std::io::Write;
    let line = serde_json::to_string(&CoreCommand {
        protocol: PROTOCOL,
        device,
        control,
        value,
    })
    .map_err(|e| e.to_string())?;
    let mut pipe = File::options()
        .write(true)
        .open(COMMAND_PIPE_NAME)
        .map_err(|e| e.to_string())?;
    writeln!(pipe, "{line}").map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_host_admin_from_snapshot_line() {
        assert_eq!(parse_host_admin(r#"{"host":{"admin":true}}"#), Some(true));
        assert_eq!(parse_host_admin(r#"{"host":{"admin":false}}"#), Some(false));
        assert_eq!(parse_host_admin(r#"{"host":{}}"#), None);
        assert_eq!(parse_host_admin("not json"), None);
    }
}
