//! Background HID hotplug watcher:
//! - Runs one initial scan on startup (filtering strictly to VID:PIDs registered in `Registry`).
//! - Runs a dedicated hidden message-only window (`HWND_MESSAGE`) subscribed to HID arrival/removal
//!   (`WM_DEVICECHANGE` + `RegisterDeviceNotificationW`), coalescing bursts with a 250 ms debounce
//!   on a separate worker thread so neither the tray loop nor the window pump ever blocks.
//! - When `Registry` has no registered VID:PIDs (current build before ROG/SteelSeries drivers land),
//!   this watcher does not enumerate or open any device.

use crate::modules::devices::Devices;
use crate::modules::hid::{HidEnumerator, WinHid};
use crate::modules::registry::Registry;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DispatchMessageW, GetMessageW,
    HWND_MESSAGE, MSG, RegisterClassW, RegisterDeviceNotificationW, TranslateMessage,
    WM_DEVICECHANGE, WNDCLASSW,
};

const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;
const DBT_DEVTYP_DEVICEINTERFACE: u32 = 5;
const DEBOUNCE: Duration = Duration::from_millis(250);

static NOTIFY: OnceLock<Sender<()>> = OnceLock::new();

#[repr(C)]
struct DevBroadcastDeviceInterfaceW {
    dbcc_size: u32,
    dbcc_devicetype: u32,
    dbcc_reserved: u32,
    dbcc_classguid: windows_sys::core::GUID,
    dbcc_name: [u16; 1],
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DEVICECHANGE
        && (wparam == DBT_DEVICEARRIVAL || wparam == DBT_DEVICEREMOVECOMPLETE)
        && let Some(tx) = NOTIFY.get()
    {
        // Never block the message pump: a single pulse wakes the debouncer thread.
        let _ = tx.send(());
    }
    // SAFETY: standard fallback procedure for a message-only window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Starts the startup HID scan and debounced `WM_DEVICECHANGE` listener on background threads.
pub fn watch(devices: Arc<Devices>, registry: Arc<Registry>) {
    let vid_pids = registry.known_vid_pids();
    if vid_pids.is_empty() {
        // Nothing registered yet: do not create a window or touch HID at all.
        return;
    }

    let (tx, rx) = mpsc::channel::<()>();
    let _ = NOTIFY.set(tx.clone());

    // Debouncer + scanner thread (runs initial scan immediately, then coalesces arrival/removal bursts).
    let scanner_devices = devices.clone();
    std::thread::spawn(move || {
        scan_and_submit(&scanner_devices, &vid_pids);
        loop {
            if rx.recv().is_err() {
                break;
            }
            // Coalesce rapid composite-device collection events into one scan.
            loop {
                match rx.recv_timeout(DEBOUNCE) {
                    Ok(()) => continue,
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            scan_and_submit(&scanner_devices, &vid_pids);
        }
    });

    // Dedicated hidden message-only window thread (never blocks the tray message loop).
    std::thread::spawn(move || unsafe {
        let class_name: Vec<u16> = "SysVaneHidHotplug\0".encode_utf16().collect();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            lpszClassName: class_name.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if hwnd.is_null() {
            crate::system::log::error("hotplug: cannot create message-only window");
            return;
        }
        let mut hid_guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut hid_guid);
        let filter = DevBroadcastDeviceInterfaceW {
            dbcc_size: size_of::<DevBroadcastDeviceInterfaceW>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
            dbcc_reserved: 0,
            dbcc_classguid: hid_guid,
            dbcc_name: [0],
        };
        let handle = RegisterDeviceNotificationW(
            hwnd as _,
            (&raw const filter).cast(),
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        if handle.is_null() {
            crate::system::log::error("hotplug: RegisterDeviceNotificationW failed");
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

fn scan_and_submit(devices: &Devices, vid_pids: &[(u16, u16)]) {
    match WinHid.list_filtered(vid_pids) {
        Ok(infos) => {
            if !devices.submit_hid_snapshot(infos) {
                crate::system::log::error("hotplug: devices queue full; snapshot dropped");
            }
        }
        Err(e) => crate::system::log::error(&format!("hotplug scan failed: {e}")),
    }
}
