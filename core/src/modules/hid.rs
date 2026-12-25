//! Shared HID transport for peripheral drivers (ROG Omni Receiver, SteelSeries headsets, etc.).
//!
//! Safety: raw `HidDevice` write methods stay private to this module. Callers only receive a
//! `GuardedHid` bound to a declarative `HidAllowlist` (report kind, report ID, optional command byte,
//! length bounds, and whether the rule is a read query vs a write command). An empty allowlist
//! (`HidAllowlist::READ_ONLY`) forbids all writes and queries. Note: a driver that calls `windows-sys`
//! directly outside this module can only be caught in code review.
//!
//! Win32 references:
//! - Overlapped I/O & cancellation: https://learn.microsoft.com/en-us/windows/win32/fileio/cancelioex-func
//! - `GetOverlappedResult`: https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-getoverlappedresult
//! - `SetupDiGetDeviceInterfaceDetailW`: https://learn.microsoft.com/en-us/windows/win32/api/setupapi/nf-setupapi-setupdigetdeviceinterfacedetailw
//! - HID report lengths (`hidclass.sys`): https://learn.microsoft.com/en-us/windows-hardware/drivers/hid/obtaining-hid-reports
//! - `IOCTL_HID_GET_FEATURE` / `SET_FEATURE` / `SET_OUTPUT_REPORT`: https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidclass/ni-hidclass-ioctl_hid_get_feature

// shortcut: no real HID driver wired yet (next: ROG Omni Receiver, SteelSeries Arctis Nova 3P); remove once one exists.
#![allow(dead_code)]

use crate::modules::registry::MatchRule;
use std::fmt;
use std::time::Duration;
use sysvane_wire::StableId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HidError {
    NotFound,
    PermissionDenied,
    Timeout,
    Disconnected,
    Refused(String),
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
            Self::Refused(msg) => write!(f, "HID command refused: {msg}"),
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

/// Which HID transfer channel a command rule applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidReportKind {
    /// Interrupt OUT (`WriteFile`), padded to `OutputReportByteLength`.
    Output,
    /// Feature report (`IOCTL_HID_SET_FEATURE`), padded to `FeatureReportByteLength`.
    Feature,
    /// Control-pipe output report (`IOCTL_HID_SET_OUTPUT_REPORT`), padded to `OutputReportByteLength`.
    ControlOutput,
}

/// One allowlisted HID outbound packet declared per model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidCommandRule {
    pub kind: HidReportKind,
    pub report_id: u8,
    /// Optional command opcode check at `data[cmd_offset]`.
    pub cmd_offset: Option<usize>,
    pub cmd_byte: Option<u8>,
    /// Inclusive outbound payload length bounds before report padding.
    pub min_len: usize,
    pub max_len: usize,
    /// `true` for request-response read queries (for example, asking for battery level),
    /// `false` for state-mutating writes. `GuardedHid::query` accepts only `true`;
    /// `GuardedHid::send` accepts only `false`.
    pub read_query: bool,
}

impl HidCommandRule {
    fn matches(&self, kind: HidReportKind, data: &[u8], read_query: bool) -> bool {
        if self.kind != kind || self.read_query != read_query {
            return false;
        }
        if data.is_empty() || data[0] != self.report_id {
            return false;
        }
        if data.len() < self.min_len || data.len() > self.max_len {
            return false;
        }
        match (self.cmd_offset, self.cmd_byte) {
            (Some(off), Some(expected)) => data.get(off) == Some(&expected),
            _ => true,
        }
    }
}

/// Declarative outbound allowlist attached to a `GuardedHid`. Empty means strictly read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidAllowlist {
    rules: &'static [HidCommandRule],
}

impl HidAllowlist {
    pub const READ_ONLY: Self = Self { rules: &[] };

    pub const fn new(rules: &'static [HidCommandRule]) -> Self {
        Self { rules }
    }

    pub fn check(
        &self,
        kind: HidReportKind,
        data: &[u8],
        read_query: bool,
    ) -> Result<(), HidError> {
        if self.rules.iter().any(|r| r.matches(kind, data, read_query)) {
            Ok(())
        } else {
            let role = if read_query { "read query" } else { "write" };
            let rid = data.first().copied().unwrap_or(0);
            Err(HidError::Refused(format!(
                "{role} on {kind:?} report_id=0x{rid:02X} len={} is not in allowlist",
                data.len()
            )))
        }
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
        }
    }

    /// True when the device reports a non-empty, non-zero serial number.
    pub fn has_stable_serial(&self) -> bool {
        self.serial.as_deref().is_some_and(|s| {
            let t = s.trim();
            !t.is_empty() && t.chars().any(|c| c != '0' && c != ' ')
        })
    }

    /// Groups multiple HID collections (`&mi_XX`, `&colXX`) of one physical device under a single key.
    /// When a real serial is absent, falls back to the Windows path instance segment (not port-stable).
    pub fn physical_key(&self) -> String {
        if self.has_stable_serial() {
            return format!(
                "hid:{:04x}:{:04x}:{}",
                self.vid,
                self.pid,
                StableId::sanitize_segment(self.serial.as_deref().unwrap_or_default())
            );
        }
        let instance = parse_instance_from_path(&self.path)
            .map(StableId::sanitize_segment)
            .unwrap_or_else(|| "noserial".to_owned());
        format!("hid:{:04x}:{:04x}:inst-{instance}", self.vid, self.pid)
    }

    /// Deterministic `StableId` for this physical device (never panics on long serials).
    pub fn stable_id(&self) -> StableId {
        let prefix = format!("hid:{:04x}:{:04x}", self.vid, self.pid);
        if self.has_stable_serial() {
            StableId::from_parts(&prefix, self.serial.as_deref().unwrap_or_default())
        } else {
            let seg = parse_instance_from_path(&self.path)
                .map(|s| format!("inst-{}", StableId::sanitize_segment(s)))
                .unwrap_or_else(|| "unknown".to_owned());
            StableId::from_parts(&prefix, &seg)
        }
    }
}

/// Extracts `(VID, PID)` straight from a Windows HID device interface path without opening the device.
/// Example: `\\?\hid#vid_0b05&pid_1ace&mi_02&col01#...` -> `Some((0x0B05, 0x1ACE))`.
pub fn parse_vid_pid_from_path(path: &str) -> Option<(u16, u16)> {
    let lower = path.to_ascii_lowercase();
    let v_idx = lower.find("vid_")?;
    let vid = u16::from_str_radix(lower.get(v_idx + 4..v_idx + 8)?, 16).ok()?;
    let p_idx = lower.find("pid_")?;
    let pid = u16::from_str_radix(lower.get(p_idx + 4..p_idx + 8)?, 16).ok()?;
    Some((vid, pid))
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

/// Extracts a physical-device container token from the Windows HID instance ID
/// (`\\?\hid#vid_0b05&pid_1ace&mi_02&col01#7&123456&0&0000#{guid}` -> `Some("7&123456")`).
fn parse_instance_from_path(path: &str) -> Option<&str> {
    let mut parts = path.split('#');
    let _prefix = parts.next()?;
    let _hw = parts.next()?;
    let instance = parts.next()?;
    if instance.is_empty() {
        return None;
    }
    // Strip trailing `&XXXX` interface/collection counters so sibling collections share one key.
    let trimmed = match instance.rfind('&') {
        Some(pos) => {
            let tail = &instance[pos + 1..];
            if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_hexdigit()) {
                &instance[..pos]
            } else {
                instance
            }
        }
        None => instance,
    };
    Some(trimmed)
}

/// Validates and zero-pads an outbound report to match Windows `hidclass.sys` exact report-length rules.
fn validate_and_pad_write(expected: u16, data: &[u8]) -> Result<Vec<u8>, HidError> {
    let exp = expected as usize;
    if exp == 0 {
        return Err(HidError::InvalidReport(
            "device declares report length 0".into(),
        ));
    }
    if data.is_empty() {
        return Err(HidError::InvalidReport("empty report buffer".into()));
    }
    if data.len() > exp {
        return Err(HidError::InvalidReport(format!(
            "report length {} exceeds declared {exp}",
            data.len()
        )));
    }
    let mut padded = vec![0u8; exp];
    padded[..data.len()].copy_from_slice(data);
    Ok(padded)
}

/// Validates an inbound report buffer against Windows `hidclass.sys` minimum buffer length rules.
fn validate_read_buf(expected: u16, buf: &[u8]) -> Result<usize, HidError> {
    let exp = expected as usize;
    if exp == 0 {
        return Err(HidError::InvalidReport(
            "device declares report length 0".into(),
        ));
    }
    if buf.len() < exp {
        return Err(HidError::InvalidReport(format!(
            "read buffer length {} is shorter than declared {exp}",
            buf.len()
        )));
    }
    Ok(exp)
}

/// Private raw HID handle trait. Only `GuardedHid` inside this module can invoke write operations.
trait HidDevice: Send {
    fn info(&self) -> &HidDeviceInfo;
    fn write_raw(&mut self, data: &[u8], timeout: Duration) -> Result<usize, HidError>;
    fn read_raw(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, HidError>;
    fn get_feature_raw(
        &mut self,
        report_id: u8,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<usize, HidError>;
    fn send_feature_raw(&mut self, data: &[u8], timeout: Duration) -> Result<usize, HidError>;
    fn send_output_raw(&mut self, data: &[u8], timeout: Duration) -> Result<usize, HidError>;
}

/// The only HID handle exposed to drivers. Every outbound transfer passes through `HidAllowlist`.
pub struct GuardedHid {
    inner: Box<dyn HidDevice>,
    allowlist: HidAllowlist,
}

impl GuardedHid {
    fn new(inner: Box<dyn HidDevice>, allowlist: HidAllowlist) -> Self {
        Self { inner, allowlist }
    }

    pub fn info(&self) -> &HidDeviceInfo {
        self.inner.info()
    }

    /// Reads an interrupt IN report into `buf` (must be at least `info().input_report_len` bytes).
    pub fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, HidError> {
        self.inner.read_raw(buf, timeout)
    }

    /// Reads a feature report (must be at least `info().feature_report_len` bytes).
    pub fn get_feature_report(
        &mut self,
        report_id: u8,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<usize, HidError> {
        self.inner.get_feature_raw(report_id, buf, timeout)
    }

    /// Sends a request-response **read query** (for example, asking for battery %).
    /// Requires a matching rule with `read_query == true`.
    pub fn query(
        &mut self,
        kind: HidReportKind,
        data: &[u8],
        timeout: Duration,
    ) -> Result<usize, HidError> {
        self.allowlist.check(kind, data, true)?;
        self.dispatch_write(kind, data, timeout)
    }

    /// Sends a state-changing **write command**.
    /// Requires a matching rule with `read_query == false`.
    pub fn send(
        &mut self,
        kind: HidReportKind,
        data: &[u8],
        timeout: Duration,
    ) -> Result<usize, HidError> {
        self.allowlist.check(kind, data, false)?;
        self.dispatch_write(kind, data, timeout)
    }

    fn dispatch_write(
        &mut self,
        kind: HidReportKind,
        data: &[u8],
        timeout: Duration,
    ) -> Result<usize, HidError> {
        match kind {
            HidReportKind::Output => self.inner.write_raw(data, timeout),
            HidReportKind::Feature => self.inner.send_feature_raw(data, timeout),
            HidReportKind::ControlOutput => self.inner.send_output_raw(data, timeout),
        }
    }
}

/// Enumerates and opens HID devices. Swappable with `FakeHid` in tests.
pub trait HidEnumerator: Send + Sync {
    /// Lists only devices matching one of `vid_pids`. When `vid_pids` is empty, returns empty immediately
    /// without opening or querying any device.
    fn list_filtered(&self, vid_pids: &[(u16, u16)]) -> Result<Vec<HidDeviceInfo>, HidError>;
    /// Opens a HID collection wrapped in a `GuardedHid` enforcing `allowlist`.
    fn open(&self, path: &str, allowlist: HidAllowlist) -> Result<GuardedHid, HidError>;
}

#[cfg(windows)]
#[allow(dead_code)] // shortcut: exercised on real hardware once ROG/SteelSeries drivers land.
mod win {
    use super::*;
    use std::ffi::c_void;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::IO::{
        CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 0x102;
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_PATH_NOT_FOUND: u32 = 3;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_GEN_FAILURE: u32 = 31;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_NO_SUCH_DEVICE: u32 = 433;
    const ERROR_OPERATION_ABORTED: u32 = 995;
    const ERROR_IO_PENDING: u32 = 997;
    const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
    const ERROR_DEVICE_REMOVED: u32 = 1617;

    // Documented WDK `hidclass.h` CTL_CODE definitions:
    // FILE_DEVICE_KEYBOARD (0x000B), FILE_ANY_ACCESS (0).
    const IOCTL_HID_SET_FEATURE: u32 = (0x000B << 16) | (100 << 2) | 1;
    const IOCTL_HID_GET_FEATURE: u32 = (0x000B << 16) | (100 << 2) | 2;
    const IOCTL_HID_SET_OUTPUT_REPORT: u32 = (0x000B << 16) | (101 << 2) | 1;

    fn map_err(code: u32) -> HidError {
        match code {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => HidError::NotFound,
            ERROR_ACCESS_DENIED => HidError::PermissionDenied,
            ERROR_DEVICE_NOT_CONNECTED
            | ERROR_GEN_FAILURE
            | ERROR_DEVICE_REMOVED
            | ERROR_NO_SUCH_DEVICE => HidError::Disconnected,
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

    /// Reads the NUL-terminated UTF-16 `DevicePath` from `SetupDiGetDeviceInterfaceDetailW` without
    /// creating a `[u16; 1]` reference (avoids Stacked/Tree Borrows UB) and strictly bounded by `buf_bytes`.
    fn read_interface_path(
        detail: *const SP_DEVICE_INTERFACE_DETAIL_DATA_W,
        buf_bytes: usize,
    ) -> Option<String> {
        let offset = std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
        if buf_bytes <= offset {
            return None;
        }
        let max_u16 = (buf_bytes - offset) / size_of::<u16>();
        // SAFETY: raw pointer projection stays inside the allocated `Vec<u32>` buffer.
        let p = unsafe { std::ptr::addr_of!((*detail).DevicePath).cast::<u16>() };
        let slice = unsafe { std::slice::from_raw_parts(p, max_u16) };
        let len = slice.iter().position(|&c| c == 0)?;
        Some(String::from_utf16_lossy(&slice[..len]))
    }

    pub struct WinHidDevice {
        handle: HANDLE,
        /// Reused manual-reset event handle for overlapped transfers (Neon N-2).
        event: HANDLE,
        info: HidDeviceInfo,
    }

    // SAFETY: `WinHidDevice` is exclusively owned by a single driver thread, and `wait_overlapped`
    // always drains/cancels pending kernel I/O before returning.
    unsafe impl Send for WinHidDevice {}

    impl Drop for WinHidDevice {
        fn drop(&mut self) {
            // SAFETY: both handles are valid and owned solely by this struct.
            unsafe {
                CloseHandle(self.event);
                CloseHandle(self.handle);
            }
        }
    }

    impl WinHidDevice {
        fn fresh_overlapped(&self) -> Result<OVERLAPPED, HidError> {
            // SAFETY: manual-reset event owned solely by `self`.
            if unsafe { ResetEvent(self.event) } == 0 {
                return Err(map_err(last_err()));
            }
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = self.event;
            Ok(ov)
        }

        fn wait_overlapped(
            &self,
            ov: &mut OVERLAPPED,
            timeout: Duration,
        ) -> Result<usize, HidError> {
            // Cap below `u32::MAX` (`INFINITE`) so `Duration::MAX` never hangs forever.
            let ms = timeout.as_millis().min((u32::MAX - 1) as u128) as u32;
            let wait = unsafe { WaitForSingleObject(ov.hEvent, ms) };
            let mut transferred = 0u32;
            if wait == WAIT_OBJECT_0 {
                let ok = unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, 0) } != 0;
                return if ok {
                    Ok(transferred as usize)
                } else {
                    Err(map_err(last_err()))
                };
            }
            // On WAIT_TIMEOUT OR WAIT_FAILED: ALWAYS cancel and wait synchronously so the kernel stops
            // touching stack `ov` and caller `buf` before return (prevents UAF/UB — Neon B-3).
            unsafe { CancelIoEx(self.handle, ov) };
            let ok = unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, 1) } != 0;
            if ok {
                // Transfer completed right before cancellation — return it instead of swallowing data.
                return Ok(transferred as usize);
            }
            let err = last_err();
            if wait == WAIT_TIMEOUT && err == ERROR_OPERATION_ABORTED {
                Err(HidError::Timeout)
            } else {
                Err(map_err(err))
            }
        }

        fn finish_immediate_or_wait(
            &self,
            immediate_ok: bool,
            ov: &mut OVERLAPPED,
            timeout: Duration,
        ) -> Result<usize, HidError> {
            if immediate_ok {
                let mut transferred = 0u32;
                let ok = unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, 0) } != 0;
                return if ok {
                    Ok(transferred as usize)
                } else {
                    Err(map_err(last_err()))
                };
            }
            let err = last_err();
            if err == ERROR_IO_PENDING {
                self.wait_overlapped(ov, timeout)
            } else {
                Err(map_err(err))
            }
        }

        fn ioctl_overlapped(
            &mut self,
            code: u32,
            in_buf: *const c_void,
            in_len: u32,
            out_buf: *mut c_void,
            out_len: u32,
            timeout: Duration,
        ) -> Result<usize, HidError> {
            let mut ov = self.fresh_overlapped()?;
            let ok = unsafe {
                DeviceIoControl(
                    self.handle,
                    code,
                    in_buf,
                    in_len,
                    out_buf,
                    out_len,
                    std::ptr::null_mut(),
                    &mut ov,
                )
            } != 0;
            self.finish_immediate_or_wait(ok, &mut ov, timeout)
        }
    }

    impl HidDevice for WinHidDevice {
        fn info(&self) -> &HidDeviceInfo {
            &self.info
        }

        fn write_raw(&mut self, data: &[u8], timeout: Duration) -> Result<usize, HidError> {
            let padded = validate_and_pad_write(self.info.output_report_len, data)?;
            let mut ov = self.fresh_overlapped()?;
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    padded.as_ptr(),
                    padded.len() as u32,
                    std::ptr::null_mut(),
                    &mut ov,
                )
            } != 0;
            self.finish_immediate_or_wait(ok, &mut ov, timeout)
        }

        fn read_raw(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, HidError> {
            let expected = validate_read_buf(self.info.input_report_len, buf)?;
            let mut ov = self.fresh_overlapped()?;
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr(),
                    expected as u32,
                    std::ptr::null_mut(),
                    &mut ov,
                )
            } != 0;
            self.finish_immediate_or_wait(ok, &mut ov, timeout)
        }

        fn get_feature_raw(
            &mut self,
            report_id: u8,
            buf: &mut [u8],
            timeout: Duration,
        ) -> Result<usize, HidError> {
            let expected = validate_read_buf(self.info.feature_report_len, buf)?;
            buf[0] = report_id;
            self.ioctl_overlapped(
                IOCTL_HID_GET_FEATURE,
                std::ptr::null(),
                0,
                buf.as_mut_ptr().cast(),
                expected as u32,
                timeout,
            )
        }

        fn send_feature_raw(&mut self, data: &[u8], timeout: Duration) -> Result<usize, HidError> {
            let padded = validate_and_pad_write(self.info.feature_report_len, data)?;
            self.ioctl_overlapped(
                IOCTL_HID_SET_FEATURE,
                padded.as_ptr().cast(),
                padded.len() as u32,
                std::ptr::null_mut(),
                0,
                timeout,
            )
        }

        fn send_output_raw(&mut self, data: &[u8], timeout: Duration) -> Result<usize, HidError> {
            let padded = validate_and_pad_write(self.info.output_report_len, data)?;
            self.ioctl_overlapped(
                IOCTL_HID_SET_OUTPUT_REPORT,
                padded.as_ptr().cast(),
                padded.len() as u32,
                std::ptr::null_mut(),
                0,
                timeout,
            )
        }
    }

    /// Windows SetupAPI + HidD enumerator.
    #[derive(Default)]
    pub struct WinHid;

    impl HidEnumerator for WinHid {
        fn list_filtered(&self, vid_pids: &[(u16, u16)]) -> Result<Vec<HidDeviceInfo>, HidError> {
            if vid_pids.is_empty() {
                return Ok(Vec::new());
            }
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
                // Two-step query allocates exact required size (Neon S-1).
                let mut required = 0u32;
                let _ = unsafe {
                    SetupDiGetDeviceInterfaceDetailW(
                        set,
                        &itf,
                        std::ptr::null_mut(),
                        0,
                        &mut required,
                        std::ptr::null_mut(),
                    )
                };
                let err = last_err();
                if required == 0 || (err != 0 && err != ERROR_INSUFFICIENT_BUFFER) {
                    continue;
                }
                let mut buf = vec![0u32; (required as usize).div_ceil(size_of::<u32>()).max(2)];
                let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
                unsafe {
                    (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                    if SetupDiGetDeviceInterfaceDetailW(
                        set,
                        &itf,
                        detail,
                        (buf.len() * size_of::<u32>()) as u32,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    ) == 0
                    {
                        continue;
                    }
                }
                let Some(path) = read_interface_path(detail, buf.len() * size_of::<u32>()) else {
                    continue;
                };
                // Filter strictly by VID:PID from the path string BEFORE opening any device.
                let Some(vp) = parse_vid_pid_from_path(&path) else {
                    continue;
                };
                if !vid_pids.contains(&vp) {
                    continue;
                }
                if let Ok(info) = query_info(&path) {
                    out.push(info);
                }
            }
            unsafe { SetupDiDestroyDeviceInfoList(set) };
            Ok(out)
        }

        fn open(&self, path: &str, allowlist: HidAllowlist) -> Result<GuardedHid, HidError> {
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
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                let err = map_err(last_err());
                unsafe { CloseHandle(handle) };
                return Err(err);
            }
            Ok(GuardedHid::new(
                Box::new(WinHidDevice {
                    handle,
                    event,
                    info,
                }),
                allowlist,
            ))
        }
    }
}

#[cfg(windows)]
pub use win::WinHid;

/// Fake HID enumerator & device for unit tests (enforces the same report-length rules as `hidclass.sys`).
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

    struct FakeHidDevice {
        info: HidDeviceInfo,
        state: Arc<Mutex<FakeHidState>>,
    }

    impl FakeHidDevice {
        fn new(state: Arc<Mutex<FakeHidState>>) -> Self {
            let info = state.lock().unwrap().info.clone();
            Self { info, state }
        }
    }

    impl HidDevice for FakeHidDevice {
        fn info(&self) -> &HidDeviceInfo {
            &self.info
        }

        fn write_raw(&mut self, data: &[u8], _timeout: Duration) -> Result<usize, HidError> {
            let padded = validate_and_pad_write(self.info.output_report_len, data)?;
            let mut s = self.state.lock().unwrap();
            if !s.connected {
                return Err(HidError::Disconnected);
            }
            if let Some(err) = s.fail_write.take() {
                return Err(err);
            }
            let len = padded.len();
            s.writes.push(padded);
            Ok(len)
        }

        fn read_raw(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<usize, HidError> {
            let _expected = validate_read_buf(self.info.input_report_len, buf)?;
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

        fn get_feature_raw(
            &mut self,
            report_id: u8,
            buf: &mut [u8],
            _timeout: Duration,
        ) -> Result<usize, HidError> {
            let _expected = validate_read_buf(self.info.feature_report_len, buf)?;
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

        fn send_feature_raw(&mut self, data: &[u8], _timeout: Duration) -> Result<usize, HidError> {
            let padded = validate_and_pad_write(self.info.feature_report_len, data)?;
            let mut s = self.state.lock().unwrap();
            if !s.connected {
                return Err(HidError::Disconnected);
            }
            let len = padded.len();
            s.feature_out.push(padded);
            Ok(len)
        }

        fn send_output_raw(&mut self, data: &[u8], _timeout: Duration) -> Result<usize, HidError> {
            let padded = validate_and_pad_write(self.info.output_report_len, data)?;
            let mut s = self.state.lock().unwrap();
            if !s.connected {
                return Err(HidError::Disconnected);
            }
            let len = padded.len();
            s.output_reports.push(padded);
            Ok(len)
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
        fn list_filtered(&self, vid_pids: &[(u16, u16)]) -> Result<Vec<HidDeviceInfo>, HidError> {
            if vid_pids.is_empty() {
                return Ok(Vec::new());
            }
            Ok(self
                .devices
                .lock()
                .unwrap()
                .iter()
                .map(|d| d.lock().unwrap().info.clone())
                .filter(|info| vid_pids.contains(&(info.vid, info.pid)))
                .collect())
        }

        fn open(&self, path: &str, allowlist: HidAllowlist) -> Result<GuardedHid, HidError> {
            let found = self
                .devices
                .lock()
                .unwrap()
                .iter()
                .find(|d| d.lock().unwrap().info.path == path)
                .cloned()
                .ok_or(HidError::NotFound)?;
            Ok(GuardedHid::new(
                Box::new(FakeHidDevice::new(found)),
                allowlist,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeHid;
    use super::*;

    const TEST_RULES: &[HidCommandRule] = &[
        HidCommandRule {
            kind: HidReportKind::Output,
            report_id: 0x00,
            cmd_offset: Some(1),
            cmd_byte: Some(0x12),
            min_len: 3,
            max_len: 65,
            read_query: false,
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            report_id: 0x00,
            cmd_offset: Some(1),
            cmd_byte: Some(0xB0),
            min_len: 2,
            max_len: 65,
            read_query: true,
        },
        HidCommandRule {
            kind: HidReportKind::Feature,
            report_id: 0x02,
            cmd_offset: None,
            cmd_byte: None,
            min_len: 2,
            max_len: 65,
            read_query: false,
        },
        HidCommandRule {
            kind: HidReportKind::ControlOutput,
            report_id: 0x03,
            cmd_offset: None,
            cmd_byte: None,
            min_len: 2,
            max_len: 65,
            read_query: false,
        },
    ];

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
    fn parses_windows_hid_path_fields() {
        let p = r"\\?\hid#vid_0b05&pid_1ace&mi_02&col01#7&123456&0&0000#{guid}";
        assert_eq!(parse_vid_pid_from_path(p), Some((0x0B05, 0x1ACE)));
        assert_eq!(parse_interface_from_path(p), Some(2));
        assert_eq!(parse_instance_from_path(p), Some("7&123456&0"));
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
    fn physical_key_groups_sibling_collections_and_handles_long_serial() {
        let a = sample_info(
            r"\\?\hid#vid_0b05&pid_1ace&mi_02&col01#7&abc&0&0000#{g}",
            0x0B05,
            0x1ACE,
        );
        let b = sample_info(
            r"\\?\hid#vid_0b05&pid_1ace&mi_02&col02#7&abc&0&0001#{g}",
            0x0B05,
            0x1ACE,
        );
        assert_eq!(a.physical_key(), b.physical_key());

        let mut no_ser_a = a.clone();
        no_ser_a.serial = None;
        let mut no_ser_b = b.clone();
        no_ser_b.serial = Some("0000".into());
        assert!(!no_ser_a.has_stable_serial());
        assert!(!no_ser_b.has_stable_serial());
        assert_eq!(no_ser_a.physical_key(), no_ser_b.physical_key());

        let mut long_ser = a;
        long_ser.serial = Some("S".repeat(120));
        assert!(long_ser.stable_id().as_str().len() <= 96);
    }

    #[test]
    fn guarded_hid_enforces_allowlist_and_read_only_mode() {
        let bus = FakeHid::default();
        let path = r"\\?\hid#vid_0b05&pid_1ace&mi_02#1";
        bus.add(sample_info(path, 0x0B05, 0x1ACE));

        let mut ro = bus.open(path, HidAllowlist::READ_ONLY).unwrap();
        assert!(matches!(
            ro.send(
                HidReportKind::Output,
                &[0x00, 0x12, 0x34],
                Duration::from_millis(20)
            ),
            Err(HidError::Refused(_))
        ));
        assert!(matches!(
            ro.query(
                HidReportKind::Output,
                &[0x00, 0xB0],
                Duration::from_millis(20)
            ),
            Err(HidError::Refused(_))
        ));

        let mut dev = bus.open(path, HidAllowlist::new(TEST_RULES)).unwrap();
        // Write rule rejects query call and vice versa.
        assert!(matches!(
            dev.query(
                HidReportKind::Output,
                &[0x00, 0x12, 0x34],
                Duration::from_millis(20)
            ),
            Err(HidError::Refused(_))
        ));
        assert!(matches!(
            dev.send(
                HidReportKind::Output,
                &[0x00, 0xB0],
                Duration::from_millis(20)
            ),
            Err(HidError::Refused(_))
        ));
        // Unlisted opcode (e.g. OTA/firmware) is refused.
        assert!(matches!(
            dev.send(
                HidReportKind::Output,
                &[0x00, 0xFF, 0x01],
                Duration::from_millis(20)
            ),
            Err(HidError::Refused(_))
        ));
        // Allowed query and write succeed and are zero-padded to declared 65 bytes.
        assert_eq!(
            dev.query(
                HidReportKind::Output,
                &[0x00, 0xB0],
                Duration::from_millis(20)
            ),
            Ok(65)
        );
        assert_eq!(
            dev.send(
                HidReportKind::Output,
                &[0x00, 0x12, 0x34],
                Duration::from_millis(20)
            ),
            Ok(65)
        );
    }

    #[test]
    fn fake_hid_enforces_windows_report_length_rules_and_disconnects() {
        let bus = FakeHid::default();
        let path = r"\\?\hid#vid_0b05&pid_1ace&mi_02#1";
        let state = bus.add(sample_info(path, 0x0B05, 0x1ACE));
        // Empty filter returns empty immediately.
        assert!(bus.list_filtered(&[]).unwrap().is_empty());
        // Unmatched filter excludes device.
        assert!(bus.list_filtered(&[(0x1038, 0x2269)]).unwrap().is_empty());
        let listed = bus.list_filtered(&[(0x0B05, 0x1ACE)]).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].interface, Some(2));

        let mut dev = bus.open(path, HidAllowlist::new(TEST_RULES)).unwrap();
        assert_eq!((dev.info().vid, dev.info().pid), (0x0B05, 0x1ACE));
        // Short read buffer rejected just like hidclass.sys (Neon B-4).
        let mut short = [0u8; 8];
        assert!(matches!(
            dev.read(&mut short, Duration::from_millis(10)),
            Err(HidError::InvalidReport(_))
        ));
        assert!(matches!(
            dev.get_feature_report(0x02, &mut short, Duration::from_millis(10)),
            Err(HidError::InvalidReport(_))
        ));

        // Proper 65-byte buffer times out when empty, then returns queued report.
        let mut buf = [0u8; 65];
        assert_eq!(
            dev.read(&mut buf, Duration::from_millis(10)),
            Err(HidError::Timeout)
        );
        state
            .lock()
            .unwrap()
            .reads
            .push_back(Ok(vec![0x01, 0x55, 0xAA]));
        assert_eq!(dev.read(&mut buf, Duration::from_millis(50)), Ok(3));
        assert_eq!(&buf[..3], &[0x01, 0x55, 0xAA]);

        // Feature and control-output reports are padded to 65 bytes.
        state
            .lock()
            .unwrap()
            .feature_in
            .insert(0x02, vec![0x02, 0x42]);
        assert_eq!(
            dev.get_feature_report(0x02, &mut buf, Duration::from_millis(20)),
            Ok(2)
        );
        assert_eq!(&buf[..2], &[0x02, 0x42]);
        assert_eq!(
            dev.send(
                HidReportKind::Feature,
                &[0x02, 0x99],
                Duration::from_millis(20)
            ),
            Ok(65)
        );
        assert_eq!(
            dev.send(
                HidReportKind::ControlOutput,
                &[0x03, 0x77],
                Duration::from_millis(20)
            ),
            Ok(65)
        );
        assert_eq!(state.lock().unwrap().feature_out[0].len(), 65);
        assert_eq!(&state.lock().unwrap().feature_out[0][..2], &[0x02, 0x99]);
        assert_eq!(state.lock().unwrap().output_reports[0].len(), 65);
        assert_eq!(&state.lock().unwrap().output_reports[0][..2], &[0x03, 0x77]);

        // Removal disconnects open handles and removes from list.
        bus.remove(path);
        assert!(bus.list_filtered(&[(0x0B05, 0x1ACE)]).unwrap().is_empty());
        assert_eq!(
            dev.send(
                HidReportKind::Output,
                &[0x00, 0x12, 0x34],
                Duration::from_millis(10)
            ),
            Err(HidError::Disconnected)
        );
        assert!(bus.open(path, HidAllowlist::READ_ONLY).is_err());
    }
}
