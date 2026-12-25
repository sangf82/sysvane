//! WinUSB transport for 87AD:70DB. Written from the capture and the WinUSB docs; never run against a real
//! device by the developer who wrote it. Unverified: finding the interface path through the
//! `DeviceInterfaceGUID` (or plural) registry value. SHORT_PACKET_TERMINATE on 0x01 follows the captures: TRCC sends a
//! zero-length OUT exactly when a frame is a multiple of 512 bytes. Each frame is one WritePipe of the whole
//! transfer (about 300 KB seen as one URB), no chunking.

use super::frame::Transport;
use std::ffi::c_void;
use std::time::Duration;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::Usb::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::core::GUID;

const HARDWARE_ID: &str = "VID_87AD&PID_70DB";
const BULK_OUT: u8 = 0x01;
const BULK_IN: u8 = 0x81;

#[derive(Default)]
pub struct WinUsb {
    file: Option<HANDLE>,
    iface: Option<WINUSB_INTERFACE_HANDLE>,
}

impl WinUsb {
    fn close(&mut self) {
        unsafe {
            if let Some(i) = self.iface.take() {
                WinUsb_Free(i);
            }
            if let Some(f) = self.file.take() {
                CloseHandle(f);
            }
        }
    }
}

// SAFETY: the handles are used only by the module thread that owns this value.
unsafe impl Send for WinUsb {}

impl Drop for WinUsb {
    fn drop(&mut self) {
        self.close();
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn last_error() -> u32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32
}

/// True when a hardware-id multi-string (ids separated by NULs) lists the LCD.
fn lists_lcd(multi_sz: &[u16]) -> bool {
    multi_sz.split(|c| *c == 0).any(|id| {
        String::from_utf16_lossy(id)
            .to_uppercase()
            .contains(HARDWARE_ID)
    })
}

/// True when a device interface path (`\?\usb#vid_87ad&pid_70db#...`) is the LCD's.
fn path_is_lcd(path: &[u16]) -> bool {
    String::from_utf16_lossy(path)
        .to_uppercase()
        .contains(HARDWARE_ID)
}

/// Step 1: the interface GUID the driver registered, read from the LCD's hardware key (enumeration and
/// registry reads only). The error says how far it got and the Windows error codes.
fn find_guid() -> Result<GUID, String> {
    unsafe {
        let set = SetupDiGetClassDevsW(
            std::ptr::null(),
            wide("USB").as_ptr(),
            std::ptr::null_mut(),
            DIGCF_ALLCLASSES | DIGCF_PRESENT,
        );
        if set as isize == -1 {
            return Err(format!(
                "LCD not found: cannot list USB devices (error {})",
                last_error()
            ));
        }
        let (mut listed, mut matched, mut key_err, mut value_err) = (0, 0, 0, None);
        let mut i = 0;
        let found = loop {
            let mut dev: SP_DEVINFO_DATA = std::mem::zeroed();
            dev.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, i, &mut dev) == 0 {
                break None;
            }
            i += 1;
            listed += 1;
            let mut ids = [0u16; 512];
            let mut got = 0u32;
            let ok = SetupDiGetDeviceRegistryPropertyW(
                set,
                &dev,
                SPDRP_HARDWAREID,
                std::ptr::null_mut(),
                ids.as_mut_ptr().cast(),
                size_of_val(&ids) as u32,
                &mut got,
            ) != 0;
            if !ok || !lists_lcd(&ids[..(got as usize / 2).min(ids.len())]) {
                continue;
            }
            matched += 1;
            let key = SetupDiOpenDevRegKey(set, &dev, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_READ);
            if key.is_null() || key as isize == -1 {
                key_err = last_error();
                continue;
            }
            // The inbox winusb.inf writes the singular REG_SZ; a custom INF writes the plural multi-string.
            let guid = ["DeviceInterfaceGUID", "DeviceInterfaceGUIDs"]
                .iter()
                .find_map(|n| {
                    let mut buf = [0u16; 80];
                    let mut bytes = size_of_val(&buf) as u32;
                    let mut kind = 0u32;
                    let name = wide(n);
                    let rc = RegQueryValueExW(
                        key,
                        name.as_ptr(),
                        std::ptr::null(),
                        &mut kind,
                        buf.as_mut_ptr().cast(),
                        &mut bytes,
                    );
                    if rc != 0 {
                        value_err = Some(format!("{n}: error {rc}"));
                        return None;
                    }
                    let g = parse_guid(&buf[..(bytes as usize / 2).min(buf.len())]);
                    if g.is_none() {
                        value_err = Some(format!("{n}: type {kind}, {bytes} bytes, not a GUID"));
                    }
                    g
                });
            RegCloseKey(key);
            if guid.is_some() {
                break guid;
            }
        };
        SetupDiDestroyDeviceInfoList(set);
        found.ok_or_else(|| {
            format!(
                "LCD not found: {listed} USB devices, {matched} matched {HARDWARE_ID}, key open error {key_err}, value {}",
                value_err.unwrap_or_else(|| "not read".into())
            )
        })
    }
}

/// Step 2: the interface path. The device set must be made from the interface GUID with
/// DIGCF_DEVICEINTERFACE, or `SetupDiEnumDeviceInterfaces` finds nothing.
fn find_path() -> Result<Vec<u16>, String> {
    let guid = find_guid()?;
    unsafe {
        let set = SetupDiGetClassDevsW(
            &guid,
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if set as isize == -1 {
            return Err(format!(
                "LCD not found: cannot list its interfaces (error {})",
                last_error()
            ));
        }
        let mut seen = 0;
        let mut found = None;
        for i in 0.. {
            let mut itf: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            itf.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &guid, i, &mut itf) == 0 {
                break;
            }
            seen += 1;
            // The detail struct is a u32 size followed by the path; 1 KiB of u32s is ample and aligned.
            let mut buf = [0u32; 256];
            let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(
                set,
                &itf,
                detail,
                size_of_val(&buf) as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
            {
                continue;
            }
            let p = (*detail).DevicePath.as_ptr();
            let len = (0..).take_while(|n| *p.add(*n) != 0).count();
            let path = std::slice::from_raw_parts(p, len + 1);
            if path_is_lcd(&path[..len]) {
                found = Some(path.to_vec());
                break;
            }
        }
        let error = last_error();
        SetupDiDestroyDeviceInfoList(set);
        found.ok_or_else(|| {
            format!("LCD not found: {seen} interfaces of its GUID, none for {HARDWARE_ID} (error {error})")
        })
    }
}

/// `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}` at the start of a UTF-16 multi-string.
fn parse_guid(w: &[u16]) -> Option<GUID> {
    let s = String::from_utf16_lossy(w);
    let s = s.trim_start_matches('{').split('}').next()?;
    let p: Vec<&str> = s.split('-').collect();
    let [a, b, c, d, e] = p[..] else { return None };
    let tail = u64::from_str_radix(&format!("{d}{e}"), 16)
        .ok()?
        .to_be_bytes();
    Some(GUID {
        data1: u32::from_str_radix(a, 16).ok()?,
        data2: u16::from_str_radix(b, 16).ok()?,
        data3: u16::from_str_radix(c, 16).ok()?,
        data4: tail,
    })
}

impl Transport for WinUsb {
    fn connect(&mut self) -> Result<(), String> {
        self.close();
        let path = find_path()?;
        unsafe {
            let file = CreateFileW(
                path.as_ptr(),
                GENERIC_WRITE | GENERIC_READ,
                FILE_SHARE_WRITE | FILE_SHARE_READ,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            );
            if file == INVALID_HANDLE_VALUE {
                return Err("cannot open the LCD (is TRCC running?)".into());
            }
            self.file = Some(file);
            let mut iface = std::mem::zeroed();
            if WinUsb_Initialize(file, &mut iface) == 0 {
                self.close();
                return Err("WinUSB cannot use the LCD".into());
            }
            self.iface = Some(iface);
            // Clear any stalled endpoint left behind if the previous core process was killed mid-frame.
            let _ = WinUsb_ResetPipe(iface, BULK_OUT);
            let _ = WinUsb_ResetPipe(iface, BULK_IN);
            // Host-side only: a frame of a multiple of 512 bytes ends with a zero-length packet, as TRCC's does.
            let on = 1u8;
            if WinUsb_SetPipePolicy(
                iface,
                BULK_OUT,
                SHORT_PACKET_TERMINATE,
                size_of::<u8>() as u32,
                (&on as *const u8).cast::<c_void>(),
            ) == 0
            {
                self.close();
                return Err("cannot set short-packet termination on the LCD".into());
            }
        }
        Ok(())
    }

    fn disconnect(&mut self) {
        self.close();
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, String> {
        let iface = self.iface.ok_or("not connected")?;
        let ms = timeout.as_millis() as u32;
        let mut got = 0u32;
        let ok = unsafe {
            WinUsb_SetPipePolicy(
                iface,
                BULK_IN,
                PIPE_TRANSFER_TIMEOUT,
                size_of::<u32>() as u32,
                (&ms as *const u32).cast::<c_void>(),
            ) != 0
                && WinUsb_ReadPipe(
                    iface,
                    BULK_IN,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut got,
                    std::ptr::null(),
                ) != 0
        };
        if ok {
            Ok(got as usize)
        } else {
            self.close();
            Err("no handshake reply from the LCD".into())
        }
    }

    fn send(
        &mut self,
        token: super::frame::SendToken<'_>,
        timeout: Duration,
    ) -> Result<(), String> {
        let transfer = token.bytes();
        let iface = self.iface.ok_or("not connected")?;
        let ms = timeout.as_millis() as u32;
        let mut done = 0u32;
        let ok = unsafe {
            WinUsb_SetPipePolicy(
                iface,
                BULK_OUT,
                PIPE_TRANSFER_TIMEOUT,
                size_of::<u32>() as u32,
                (&ms as *const u32).cast::<c_void>(),
            ) != 0
                && WinUsb_WritePipe(
                    iface,
                    BULK_OUT,
                    transfer.as_ptr(),
                    transfer.len() as u32,
                    &mut done,
                    std::ptr::null(),
                ) != 0
        };
        if ok && done as usize == transfer.len() {
            Ok(())
        } else {
            self.close();
            Err("transfer to the LCD failed".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{find_guid, find_path, lists_lcd, parse_guid, path_is_lcd};

    #[test]
    fn a_single_guid_string_parses() {
        let w: Vec<u16> = "{1D4B2365-4749-48EA-B38A-7C6FDDDD7E26}\0"
            .encode_utf16()
            .collect();
        let g = parse_guid(&w).unwrap();
        assert_eq!((g.data1, g.data2, g.data3), (0x1D4B2365, 0x4749, 0x48EA));
        assert_eq!(g.data4, [0xB3, 0x8A, 0x7C, 0x6F, 0xDD, 0xDD, 0x7E, 0x26]);
        assert!(parse_guid(&[0u16; 4]).is_none());
    }

    fn multi(ids: &[&str]) -> Vec<u16> {
        let mut v: Vec<u16> = ids
            .iter()
            .flat_map(|s| s.encode_utf16().chain(Some(0)))
            .collect();
        v.push(0);
        v
    }

    #[test]
    fn the_hardware_id_is_found_in_a_multi_string_and_the_path() {
        let b = char::from(92u8); // a backslash
        let id = |rest: &str| format!("USB{b}{rest}");
        let ids = multi(&[&id("VID_87AD&PID_70DB&REV_0200"), &id("VID_87AD&PID_70DB")]);
        assert!(lists_lcd(&ids));
        assert!(
            lists_lcd(&multi(&[&id("vid_87ad&pid_70db")])),
            "case does not matter"
        );
        assert!(!lists_lcd(&multi(&[
            &id("VID_87AD&PID_1234"),
            &id("VID_1111&PID_70DB")
        ])));
        assert!(!lists_lcd(&[]));
        let path = |vid: &str| -> Vec<u16> {
            format!("{b}{b}?{b}usb#{vid}#1f33171919200003#{{1d4b2365}}")
                .encode_utf16()
                .collect()
        };
        assert!(path_is_lcd(&path("vid_87ad&pid_70db")));
        assert!(!path_is_lcd(&path("vid_046d&pid_c52b")));
    }

    #[test]
    fn a_reg_sz_guid_parses_with_or_without_its_terminator() {
        let mut w: Vec<u16> = "{1D4B2365-4749-48EA-B38A-7C6FDDDD7E26}"
            .encode_utf16()
            .collect();
        assert!(parse_guid(&w).is_some(), "no terminator");
        w.push(0);
        assert!(parse_guid(&w).is_some(), "one terminator");
        w.push(0);
        assert!(parse_guid(&w).is_some(), "multi-string terminator");
        assert!(parse_guid(&"{not-a-guid}".encode_utf16().collect::<Vec<_>>()).is_none());
    }

    /// Enumeration and registry reads only: it never opens the device. Run it with
    /// `cargo test -p sysvane-core usb::tests::where_the_lookup -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads the real machine's device list"]
    fn where_the_lookup_stops() {
        println!(
            "step 1 (GUID from the hardware key): {:?}",
            find_guid().map(|g| format!("{:08x}-{:04x}-{:04x}", g.data1, g.data2, g.data3))
        );
        println!(
            "step 2 (interface path): {:?}",
            find_path().map(|p| String::from_utf16_lossy(&p))
        );
    }
}
