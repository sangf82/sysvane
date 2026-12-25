//! Shared HID transport for peripheral drivers (ROG Omni Receiver, SteelSeries headsets, etc.).
//! Provides enumeration, open, overlapped read/write with timeout, feature/output reports, and a fake
//! implementation for unit tests. Uses `windows-sys` directly — no extra crate dependency.
// shortcut: no real HID driver wired yet (next: ROG Omni Receiver, SteelSeries Arctis Nova 3P); remove this allow once one exists.
#![allow(dead_code)]

use crate::modules::registry::MatchRule;
use std::fmt;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HidError {
    NotFound,
    PermissionDenied,
    Timeout,
    Disconnected,
    InvalidReport(String),
    Io(String),
}

impl fmt::Display for HidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("HID device not found"),
            Self::PermissionDenied => f.write_str("HID access denied"),
            Self::Timeout => f.write_str("HID transfer timed out"),
            Self::Disconnected => f.write_str("HID device disconnected"),
            Self::InvalidReport(msg) => write!(f, "invalid HID report: {msg}"),
            Self::Io(msg) => write!(f, "HID I/O error: {msg}"),
        }
    }
}

impl From<HidError> for String {
    fn from(err: HidError) -> Self {
        err.to_string()
    }
}

/// Metadata collected during HID enumeration without claiming exclusive read/write access.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HidDeviceInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub version: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub interface: Option<i32>,
    pub input_report_len: u16,
    pub output_report_len: u16,
    pub feature_report_len: u16,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial: Option<String>,
}

impl HidDeviceInfo {
    pub fn matches(&self, rule: &MatchRule) -> bool {
        match *rule {
            MatchRule::Hid {
                vid,
                pid,
                usage_page,
                usage,
                interface,
            } => {
                self.vid == vid
                    && self.pid == pid
                    && usage_page.is_none_or(|p| self.usage_page == p)
                    && usage.is_none_or(|u| self.usage == u)
                    && interface.is_none_or(|i| self.interface == Some(i))
            }
            _ => false,
        }
    }
}

/// Extracts the USB interface index (`MI_XX`) from a Windows HID device interface path.
/// Example: `\\?\hid#vid_0b05&pid_1ace&mi_02&col01#...` -> `Some(2)`.
pub fn parse_interface_from_path(path: &str) -> Option<i32> {
    let lower = path.to_ascii_lowercase();
    let idx = lower.find("&mi_")?;
    let rest = &lower[idx + 4..];
    let hex_len = rest.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
    if hex_len == 0 {
        return None;
    }
    i32::from_str_radix(&rest[..hex_len.min(4)], 16).ok()
}

/// One opened HID device handle owned by a single driver thread.
pub trait HidDevice: Send {
    fn info(&self) -> &HidDeviceInfo;
    /// Writes an interrupt OUT report. The first byte is the report ID (`0` when unnumbered).
    fn write(&mut self, data: &[u8], timeout: Duration) -> Result<usize, HidError>;
    /// Reads an interrupt IN report into `buf`, waiting up to `timeout`.
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, HidError>;
    /// Reads a feature report. `buf` must be non-empty; `buf[0]` is set to `report_id`.
    fn get_feature_report(&mut self, report_id: u8, buf: &mut [u8]) -> Result<usize, HidError>;
    /// Sends a feature report. `data[0]` is the report ID.
    fn send_feature_report(&mut self, data: &[u8]) -> Result<(), HidError>;
    /// Sends an output report via control transfer (`HidD_SetOutputReport`).
    fn send_output_report(&mut self, data: &[u8]) -> Result<(), HidError>;
}

/// Enumerates and opens HID devices. Swappable with `FakeHid` in tests.
pub trait HidEnumerator: Send + Sync {
    fn list(&self) -> Result<Vec<HidDeviceInfo>, HidError>;
    fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, HidError>;
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 0x102;
    const ERROR_IO_PENDING: u32 = 997;
    const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_ACCESS_DENIED: u32 = 5;

    fn map_err(code: u32) -> HidError {
        match code {
            ERROR_FILE_NOT_FOUND => HidError::NotFound,
            ERROR_ACCESS_DENIED => HidError::PermissionDenied,
            ERROR_DEVICE_NOT_CONNECTED => HidError::Disconnected,
            other => HidError::Io(format!("Windows error {other}")),
        }
    }

    fn last_err() -> u32 {
        // SAFETY: plain Win32 error lookup.
        unsafe { GetLastError() }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn hid_string(
        handle: HANDLE,
        f: unsafe extern "system" fn(HANDLE, *mut c_void, u32) -> bool,
    ) -> Option<String> {
        let mut buf = [0u16; 128];
        // SAFETY: buffer is writable for `size_of_val(&buf)` bytes.
        let ok = unsafe { f(handle, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32) };
        if !ok {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..len]).trim().to_owned();
        (!s.is_empty()).then_some(s)
    }

    fn query_info(path: &str) -> Result<HidDeviceInfo, HidError> {
        let wpath = wide(path);
        // Open with access 0 so Windows lets us read metadata even on exclusive keyboard/mouse collections.
        // SAFETY: valid NUL-terminated path.
        let handle = unsafe {
            CreateFileW(
                wpath.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(map_err(last_err()));
        }
        let mut attrs = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            VendorID: 0,
            ProductID: 0,
            VersionNumber: 0,
        };
        let info = unsafe {
            let ok = HidD_GetAttributes(handle, &mut attrs);
            if !ok {
                let err = map_err(last_err());
                CloseHandle(handle);
                return Err(err);
            }
            let (mut usage_page, mut usage, mut in_len, mut out_len, mut feat_len) =
                (0u16, 0u16, 0u16, 0u16, 0u16);
            let mut preparsed = 0isize;
            if HidD_GetPreparsedData(handle, &mut preparsed) {
                let mut caps: HIDP_CAPS = std::mem::zeroed();
                if HidP_GetCaps(preparsed, &mut caps) == HIDP_STATUS_SUCCESS {
                    usage_page = caps.UsagePage;
                    usage = caps.Usage;
                    in_len = caps.InputReportByteLength;
                    out_len = caps.OutputReportByteLength;
                    feat_len = caps.FeatureReportByteLength;
                }
                HidD_FreePreparsedData(preparsed);
            }
            let manufacturer = hid_string(handle, HidD_GetManufacturerString);
            let product = hid_string(handle, HidD_GetProductString);
            let serial = hid_string(handle, HidD_GetSerialNumberString);
            CloseHandle(handle);
            HidDeviceInfo {
                path: path.to_owned(),
                vid: attrs.VendorID,
                pid: attrs.ProductID,
                version: attrs.VersionNumber,
                usage_page,
                usage,
                interface: parse_interface_from_path(path),
                input_report_len: in_len,
                output_report_len: out_len,
                feature_report_len: feat_len,
                manufacturer,
                product,
                serial,
            }
        };
        Ok(info)
    }

    pub struct WinHidDevice {
        handle: HANDLE,
        info: HidDeviceInfo,
    }

    // SAFETY: `WinHidDevice` is exclusively owned by a single driver thread.
    unsafe impl Send for WinHidDevice {}

    impl Drop for WinHidDevice {
        fn drop(&mut self) {
            // SAFETY: valid handle owned solely by this struct.
            unsafe { CloseHandle(self.handle) };
        }
    }

    impl WinHidDevice {
        fn wait_overlapped(
            &self,
            ov: &mut OVERLAPPED,
            timeout: Duration,
        ) -> Result<usize, HidError> {
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let wait = unsafe { WaitForSingleObject(ov.hEvent, ms) };
            let mut transferred = 0u32;
            if wait == WAIT_TIMEOUT {
                // Always cancel and wait synchronously so the kernel stops referencing our buffer before return.
                unsafe {
                    CancelIoEx(self.handle, ov);
                    GetOverlappedResult(self.handle, ov, &mut transferred, 1);
                }
                return Err(HidError::Timeout);
            }
            if wait != WAIT_OBJECT_0 {
                return Err(map_err(last_err()));
            }
            let ok = unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, 0) } != 0;
            if !ok {
                return Err(map_err(last_err()));
            }
            Ok(transferred as usize)
        }
    }

    impl HidDevice for WinHidDevice {
        fn info(&self) -> &HidDeviceInfo {
            &self.info
        }

        fn write(&mut self, data: &[u8], timeout: Duration) -> Result<usize, HidError> {
            if data.is_empty() {
                return Err(HidError::InvalidReport("empty write buffer".into()));
            }
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                return Err(map_err(last_err()));
            }
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = event;
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    data.as_ptr(),
                    data.len() as u32,
                    &mut written,
                    &mut ov,
                )
            } != 0;
            let res = if ok {
                Ok(written as usize)
            } else {
                let err = last_err();
                if err == ERROR_IO_PENDING {
                    self.wait_overlapped(&mut ov, timeout)
                } else {
                    Err(map_err(err))
                }
            };
            unsafe { CloseHandle(event) };
            res
        }

        fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, HidError> {
            if buf.is_empty() {
                return Err(HidError::InvalidReport("empty read buffer".into()));
            }
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                return Err(map_err(last_err()));
            }
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = event;
            let mut got = 0u32;
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut got,
                    &mut ov,
                )
            } != 0;
            let res = if ok {
                Ok(got as usize)
            } else {
                let err = last_err();
                if err == ERROR_IO_PENDING {
                    self.wait_overlapped(&mut ov, timeout)
                } else {
                    Err(map_err(err))
                }
            };
            unsafe { CloseHandle(event) };
            res
        }

        fn get_feature_report(&mut self, report_id: u8, buf: &mut [u8]) -> Result<usize, HidError> {
            if buf.is_empty() {
                return Err(HidError::InvalidReport("empty feature buffer".into()));
            }
            buf[0] = report_id;
            let ok =
                unsafe { HidD_GetFeature(self.handle, buf.as_mut_ptr().cast(), buf.len() as u32) };
            if ok {
                Ok(buf.len())
            } else {
                Err(map_err(last_err()))
            }
        }

        fn send_feature_report(&mut self, data: &[u8]) -> Result<(), HidError> {
            if data.is_empty() {
                return Err(HidError::InvalidReport("empty feature report".into()));
            }
            let ok =
                unsafe { HidD_SetFeature(self.handle, data.as_ptr().cast(), data.len() as u32) };
            if ok { Ok(()) } else { Err(map_err(last_err())) }
        }

        fn send_output_report(&mut self, data: &[u8]) -> Result<(), HidError> {
            if data.is_empty() {
                return Err(HidError::InvalidReport("empty output report".into()));
            }
            let ok = unsafe {
                HidD_SetOutputReport(self.handle, data.as_ptr().cast(), data.len() as u32)
            };
            if ok { Ok(()) } else { Err(map_err(last_err())) }
        }
    }

    /// Windows SetupAPI + HidD enumerator.
    #[derive(Default)]
    pub struct WinHid;

    impl HidEnumerator for WinHid {
        fn list(&self) -> Result<Vec<HidDeviceInfo>, HidError> {
            let mut guid = unsafe { std::mem::zeroed() };
            unsafe { HidD_GetHidGuid(&mut guid) };
            let set = unsafe {
                SetupDiGetClassDevsW(
                    &guid,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
                )
            };
            if set as isize == -1 {
                return Err(map_err(last_err()));
            }
            let mut out = Vec::new();
            for i in 0.. {
                let mut itf: SP_DEVICE_INTERFACE_DATA = unsafe { std::mem::zeroed() };
                itf.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
                if unsafe { SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &guid, i, &mut itf) }
                    == 0
                {
                    break;
                }
                let mut buf = [0u32; 256];
                let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
                unsafe {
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
                    let path = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                    if let Ok(info) = query_info(&path) {
                        out.push(info);
                    }
                }
            }
            unsafe { SetupDiDestroyDeviceInfoList(set) };
            Ok(out)
        }

        fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, HidError> {
            let info = query_info(path)?;
            let wpath = wide(path);
            let handle = unsafe {
                CreateFileW(
                    wpath.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(map_err(last_err()));
            }
            Ok(Box::new(WinHidDevice { handle, info }))
        }
    }
}

// shortcut: re-exported for upcoming ROG Omni & SteelSeries drivers.
#[cfg(windows)]
#[allow(unused_imports)]
pub use win::{WinHid, WinHidDevice};

/// Fake HID enumerator & device for unit tests (never touches real hardware).
#[cfg(test)]
pub mod fake {
    use super::*;
    use std::collections::{BTreeMap, VecDeque};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub struct FakeHidState {
        pub info: HidDeviceInfo,
        pub connected: bool,
        pub reads: VecDeque<Result<Vec<u8>, HidError>>,
        pub writes: Vec<Vec<u8>>,
        pub feature_in: BTreeMap<u8, Vec<u8>>,
        pub feature_out: Vec<Vec<u8>>,
        pub output_reports: Vec<Vec<u8>>,
        pub fail_write: Option<HidError>,
    }

    pub struct FakeHidDevice {
        info: HidDeviceInfo,
        state: Arc<Mutex<FakeHidState>>,
    }

    impl FakeHidDevice {
        pub fn new(state: Arc<Mutex<FakeHidState>>) -> Self {
            let info = state.lock().unwrap().info.clone();
            Self { info, state }
        }
    }

    impl HidDevice for FakeHidDevice {
        fn info(&self) -> &HidDeviceInfo {
            &self.info
        }

        fn write(&mut self, data: &[u8], _timeout: Duration) -> Result<usize, HidError> {
            if data.is_empty() {
                return Err(HidError::InvalidReport("empty write buffer".into()));
            }
            let mut s = self.state.lock().unwrap();
            if !s.connected {
                return Err(HidError::Disconnected);
            }
            if let Some(err) = s.fail_write.take() {
                return Err(err);
            }
            s.writes.push(data.to_vec());
            Ok(data.len())
        }

        fn read(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<usize, HidError> {
            if buf.is_empty() {
                return Err(HidError::InvalidReport("empty read buffer".into()));
            }
            let mut s = self.state.lock().unwrap();
            if !s.connected {
                return Err(HidError::Disconnected);
            }
            match s.reads.pop_front() {
                Some(Ok(data)) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    Ok(n)
                }
                Some(Err(err)) => Err(err),
                None => Err(HidError::Timeout),
            }
        }

        fn get_feature_report(&mut self, report_id: u8, buf: &mut [u8]) -> Result<usize, HidError> {
            if buf.is_empty() {
                return Err(HidError::InvalidReport("empty feature buffer".into()));
            }
            let s = self.state.lock().unwrap();
            if !s.connected {
                return Err(HidError::Disconnected);
            }
            let Some(data) = s.feature_in.get(&report_id) else {
                return Err(HidError::NotFound);
            };
            let n = data.len().min(buf.len());
            buf[..n].copy_from_slice(&data[..n]);
            Ok(n)
        }

        fn send_feature_report(&mut self, data: &[u8]) -> Result<(), HidError> {
            if data.is_empty() {
                return Err(HidError::InvalidReport("empty feature report".into()));
            }
            let mut s = self.state.lock().unwrap();
            if !s.connected {
                return Err(HidError::Disconnected);
            }
            s.feature_out.push(data.to_vec());
            Ok(())
        }

        fn send_output_report(&mut self, data: &[u8]) -> Result<(), HidError> {
            if data.is_empty() {
                return Err(HidError::InvalidReport("empty output report".into()));
            }
            let mut s = self.state.lock().unwrap();
            if !s.connected {
                return Err(HidError::Disconnected);
            }
            s.output_reports.push(data.to_vec());
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    pub struct FakeHid {
        devices: Arc<Mutex<Vec<Arc<Mutex<FakeHidState>>>>>,
    }

    impl FakeHid {
        pub fn add(&self, info: HidDeviceInfo) -> Arc<Mutex<FakeHidState>> {
            let state = Arc::new(Mutex::new(FakeHidState {
                info,
                connected: true,
                ..Default::default()
            }));
            self.devices.lock().unwrap().push(state.clone());
            state
        }

        pub fn remove(&self, path: &str) {
            let mut devs = self.devices.lock().unwrap();
            for d in devs.iter() {
                if d.lock().unwrap().info.path == path {
                    d.lock().unwrap().connected = false;
                }
            }
            devs.retain(|d| d.lock().unwrap().info.path != path);
        }
    }

    impl HidEnumerator for FakeHid {
        fn list(&self) -> Result<Vec<HidDeviceInfo>, HidError> {
            Ok(self
                .devices
                .lock()
                .unwrap()
                .iter()
                .map(|d| d.lock().unwrap().info.clone())
                .collect())
        }

        fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, HidError> {
            let found = self
                .devices
                .lock()
                .unwrap()
                .iter()
                .find(|d| d.lock().unwrap().info.path == path)
                .cloned()
                .ok_or(HidError::NotFound)?;
            Ok(Box::new(FakeHidDevice::new(found)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeHid;
    use super::*;

    fn sample_info(path: &str, vid: u16, pid: u16) -> HidDeviceInfo {
        HidDeviceInfo {
            path: path.into(),
            vid,
            pid,
            version: 0x0100,
            usage_page: 0xFF00,
            usage: 0x0001,
            interface: parse_interface_from_path(path),
            input_report_len: 65,
            output_report_len: 65,
            feature_report_len: 65,
            manufacturer: Some("ASUS".into()),
            product: Some("ROG OMNI".into()),
            serial: Some("0001".into()),
        }
    }

    #[test]
    fn parses_windows_hid_interface_number() {
        assert_eq!(
            parse_interface_from_path(r"\\?\hid#vid_0b05&pid_1ace&mi_02&col01#7&1234"),
            Some(2)
        );
        assert_eq!(
            parse_interface_from_path(r"\\?\hid#vid_1038&pid_2269&MI_0a#7&5678"),
            Some(0x0A)
        );
        assert_eq!(
            parse_interface_from_path(r"\\?\hid#vid_046d&pid_c52b#7&9999"),
            None
        );
    }

    #[test]
    fn fake_hid_lists_opens_exchanges_reports_times_out_and_disconnects() {
        let bus = FakeHid::default();
        let path = r"\\?\hid#vid_0b05&pid_1ace&mi_02#1";
        let state = bus.add(sample_info(path, 0x0B05, 0x1ACE));
        let listed = bus.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].interface, Some(2));

        let mut dev = bus.open(path).unwrap();
        assert_eq!((dev.info().vid, dev.info().pid), (0x0B05, 0x1ACE));
        assert_eq!(
            dev.write(&[0x00, 0x12, 0x34], Duration::from_millis(50)),
            Ok(3)
        );
        assert_eq!(state.lock().unwrap().writes, vec![vec![0x00, 0x12, 0x34]]);

        // Empty queue returns Timeout.
        let mut buf = [0u8; 8];
        assert_eq!(
            dev.read(&mut buf, Duration::from_millis(10)),
            Err(HidError::Timeout)
        );

        // Queued report arrives intact.
        state
            .lock()
            .unwrap()
            .reads
            .push_back(Ok(vec![0x01, 0x55, 0xAA]));
        assert_eq!(dev.read(&mut buf, Duration::from_millis(50)), Ok(3));
        assert_eq!(&buf[..3], &[0x01, 0x55, 0xAA]);

        // Feature and output reports round-trip.
        state
            .lock()
            .unwrap()
            .feature_in
            .insert(0x02, vec![0x02, 0x42]);
        assert_eq!(dev.get_feature_report(0x02, &mut buf), Ok(2));
        assert_eq!(&buf[..2], &[0x02, 0x42]);
        assert_eq!(dev.send_feature_report(&[0x02, 0x99]), Ok(()));
        assert_eq!(dev.send_output_report(&[0x03, 0x77]), Ok(()));
        assert_eq!(state.lock().unwrap().feature_out, vec![vec![0x02, 0x99]]);
        assert_eq!(state.lock().unwrap().output_reports, vec![vec![0x03, 0x77]]);

        // Removal disconnects open handles and removes from list.
        bus.remove(path);
        assert!(bus.list().unwrap().is_empty());
        assert_eq!(
            dev.write(&[0x00, 0x01], Duration::from_millis(10)),
            Err(HidError::Disconnected)
        );
        assert!(bus.open(path).is_err());
    }
}
