//! Background HID hotplug watcher:
//! - Runs one initial scan on startup (filtering strictly to VID:PIDs registered in `Registry`).
//! - Runs a dedicated hidden message-only window (`HWND_MESSAGE`) subscribed to HID arrival/removal
//!   (`WM_DEVICECHANGE` + `RegisterDeviceNotificationW`), coalescing bursts with a 250 ms debounce
//!   capped at `MAX_WAIT = 2 s` on a separate worker thread so neither the tray nor the window pump
//!   ever blocks or starves (Neon R-S2).
//! - Retries once after 500 ms if the `Devices` queue is full.
//! - When `Registry` has no registered VID:PIDs, this watcher does not create a window or touch HID.

use crate::modules::devices::Devices;
use crate::modules::hid::{HidEnumerator, WinHid};
use crate::modules::registry::Registry;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, HWND_MESSAGE, MSG, RegisterClassW, RegisterDeviceNotificationW, TranslateMessage,
    UnregisterDeviceNotification, WM_DEVICECHANGE, WNDCLASSW,
};

const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;
const DBT_DEVTYP_DEVICEINTERFACE: u32 = 5;
const DEBOUNCE: Duration = Duration::from_millis(250);
const MAX_WAIT: Duration = Duration::from_secs(2);
const RETRY_DELAY: Duration = Duration::from_millis(500);

/// Cleared when the message-only window exits so the debouncer thread exits cleanly too (Neon R-S2).
static NOTIFY: Mutex<Option<Sender<()>>> = Mutex::new(None);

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
        && let Ok(guard) = NOTIFY.try_lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.send(());
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Starts the startup HID scan and debounced `WM_DEVICECHANGE` listener on background threads.
pub fn watch(devices: Arc<Devices>, registry: Arc<Registry>) {
    let vid_pids = registry.known_vid_pids();
    if vid_pids.is_empty() {
        return;
    }

    let (tx, rx) = mpsc::channel::<()>();
    *NOTIFY.lock().unwrap() = Some(tx);

    // Debouncer + scanner thread (initial scan immediately, coalesced bursts capped at `MAX_WAIT`).
    let scanner_devices = devices.clone();
    std::thread::spawn(move || {
        scan_and_submit(&scanner_devices, &vid_pids);
        loop {
            if rx.recv().is_err() {
                break;
            }
            let deadline = Instant::now() + MAX_WAIT;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match rx.recv_timeout(DEBOUNCE.min(remaining)) {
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
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name: Vec<u16> = "SysVaneHidHotplug\0".encode_utf16().collect();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassW(&wc) == 0 {
            let err = GetLastError();
            // ERROR_CLASS_ALREADY_EXISTS (1410) is harmless if re-entered.
            if err != 1410 {
                crate::system::log::error(&format!("hotplug: RegisterClassW failed ({err})"));
                NOTIFY.lock().unwrap().take();
                return;
            }
        }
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
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            crate::system::log::error(&format!(
                "hotplug: CreateWindowExW failed ({})",
                GetLastError()
            ));
            NOTIFY.lock().unwrap().take();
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
            crate::system::log::error(&format!(
                "hotplug: RegisterDeviceNotificationW failed ({})",
                GetLastError()
            ));
            DestroyWindow(hwnd);
            NOTIFY.lock().unwrap().take();
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnregisterDeviceNotification(handle);
        DestroyWindow(hwnd);
        NOTIFY.lock().unwrap().take();
    });
}

fn scan_and_submit(devices: &Devices, vid_pids: &[(u16, u16)]) {
    match WinHid.list_filtered(vid_pids) {
        Ok(infos) => {
            if !devices.submit_hid_snapshot(infos.clone()) {
                std::thread::sleep(RETRY_DELAY);
                if !devices.submit_hid_snapshot(infos) {
                    crate::system::log::error(
                        "hotplug: devices queue full after retry; snapshot dropped",
                    );
                }
            }
        }
        Err(e) => crate::system::log::error(&format!("hotplug scan failed: {e}")),
    }
}
