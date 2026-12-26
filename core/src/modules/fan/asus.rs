//! Read-only fan driver for the ASUS TUF GAMING B850M-PLUS WIFI, through the BIOS's WMI class.
//!
//! The WMI calls run in a `--fan-worker` child (a firmware call can hang and cannot be cancelled);
//! the driver only takes its newest report. Register numbers are hardware facts from Linux
//! `drivers/hwmon/nct6775-{core,platform}.c` (GPL-2.0-or-later, torvalds/linux a79543c) and
//! LibreHardwareMonitor `Lpc/Nct677X.cs` (MPL-2.0, c1b6a53). No code was copied.

use super::backend::{FanMode, FanReadBackend};
use super::safety::floor_pct;
use super::wmi::{
    Arg, Com, GET_FAN_CURVE, GET_FAN_POLICY, Method, READ_REGISTER, Transport, Value, WmiError,
};
use super::{READ_ONLY_REASON, reject_write};
use crate::modules::DeviceDriver;
use crate::modules::device::{CapabilityKind, CapabilitySnapshot, StableId};
use crate::system::mode::Mode;
use crate::system::win;
use crate::system::worker::{self, Worker};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use sysvane_wire::{
    Control, ControlId, ControlValue, DeviceId, FanCurvePoint, FanHeader, FanKind, FanProfile,
    FanTempSource,
};

/// Off until the owner approves the first read on the real machine. `true` turns the driver on.
pub const ENABLED: bool = false;

const BOARD: &str = "TUF GAMING B850M-PLUS WIFI";

const POLL: Duration = Duration::from_secs(2);
const FIRST_REPORT: Duration = Duration::from_secs(5);
/// Register reads happen every this many worker ticks, BIOS policy reads (an SMI) far less often.
const REGISTERS_EVERY: u32 = 2;
const POLICY_EVERY: u32 = 60;
/// Worker ticks between a failure and the next connection.
const RETRY_AFTER: u32 = 30;
/// ASUS's service writes the same chip (at boot and resume), and neither side locks the other out.
const ASUS_SERVICE: &str = "AsusFanControlService";

/// `bank << 8 | index`.
const VENDOR_HIGH: u16 = 0x804F;
const VENDOR_LOW: u16 = 0x004F;
const CHIP_ID: u16 = 0x0058;
// The tables below are indexed by the chip's channel (NCT6701D has seven).
/// 13-bit tachometer count, high byte then low.
const TACH: [u16; 7] = [0x4B0, 0x4B2, 0x4B4, 0x4B6, 0x4B8, 0x4BA, 0x4CC];
/// PWM output, 0..=255 (LibreHardwareMonitor's NCT6701D table).
const DUTY: [u16; 7] = [0x001, 0x003, 0x011, 0x013, 0x015, 0x017, 0x029];
const FAN_MODE: [u16; 7] = [0x102, 0x202, 0x302, 0x802, 0x902, 0xA02, 0xB02];
const MAX_RPM: u32 = 10_000;

struct Channel {
    /// The chip's channel number, also the header id.
    channel: u8,
    name: &'static str,
    kind: FanKind,
    /// `FanType` of the BIOS policy methods.
    fan_type: u8,
}

const fn channel(channel: u8, name: &'static str, kind: FanKind, fan_type: u8) -> Channel {
    Channel {
        channel,
        name,
        kind,
        fan_type,
    }
}

// Names and chip channels: this board's `AsusFanControlService` log (five fans; it writes their curves
// to banks 2, 1, 3, 8 and 11). The `FanType` numbers are UNCONFIRMED: one third-party project
// (MathisBrProton/opengear, `cooling.rs`), in the same order as the service's list.
const CHANNELS: [Channel; 5] = [
    channel(0, "CHA_FAN1", FanKind::ChassisFan, 1),
    channel(1, "CPU_FAN", FanKind::CpuFan, 0),
    channel(2, "CHA_FAN2", FanKind::ChassisFan, 2),
    channel(3, "CHA_FAN3", FanKind::ChassisFan, 3),
    channel(6, "AIO_PUMP", FanKind::Pump, 4),
];

/// One line from the worker.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Report {
    Absent,
    Denied,
    Busy,
    Failed(String),
    Read {
        headers: Vec<FanHeader>,
        /// Why readings are missing, when they are.
        note: Option<String>,
    },
}

impl From<WmiError> for Report {
    fn from(e: WmiError) -> Self {
        match e {
            WmiError::Absent => Report::Absent,
            WmiError::Denied => Report::Denied,
            WmiError::Busy => Report::Busy,
            WmiError::Failed(why) => Report::Failed(why),
        }
    }
}

fn call<T: Transport>(
    bios: &mut T,
    method: &str,
    args: &[(&str, Arg)],
    out: &[&str],
) -> Result<Vec<Value>, WmiError> {
    let method = Method::new(method)
        .ok_or_else(|| WmiError::Failed(format!("{method} is not a read method")))?;
    let values = bios.exec(method, args, out)?;
    if values.len() == out.len() {
        Ok(values)
    } else {
        Err(WmiError::Failed("short answer".to_owned()))
    }
}

fn byte(value: &Value) -> Option<u8> {
    match value {
        Value::Num(n) => u8::try_from(*n).ok(),
        Value::Text(_) => None,
    }
}

fn register<T: Transport>(bios: &mut T, address: u16) -> Result<u8, WmiError> {
    let [bank, index] = address.to_be_bytes();
    let out = call(
        bios,
        READ_REGISTER,
        &[("Bank", Arg::Byte(bank)), ("Index", Arg::Byte(index))],
        &["Data"],
    )?;
    byte(&out[0]).ok_or_else(|| WmiError::Failed(format!("register {address:#05x} unreadable")))
}

/// The Super I/O hardware monitor as a `FanReadBackend`; `header` is the channel number.
struct Chip<'a, T>(&'a mut T);

impl<T: Transport> FanReadBackend for Chip<'_, T> {
    fn read_mode(&mut self, header: u8) -> Result<FanMode, String> {
        let address = FAN_MODE.get(usize::from(header)).ok_or("no such header")?;
        let value = register(self.0, *address).map_err(|e| format!("{e:?}"))?;
        // Linux nct6775 `reg_to_pwm_enable`: 0 is manual, 1..=4 are the chip's automatic modes.
        match value >> 4 {
            0 => Ok(FanMode::Manual),
            1..=4 => Ok(FanMode::Bios),
            other => Err(format!("unknown fan mode {other}")),
        }
    }

    fn read_rpm(&mut self, header: u8) -> Result<u32, String> {
        let address = TACH.get(usize::from(header)).ok_or("no such header")?;
        let high = register(self.0, *address).map_err(|e| format!("{e:?}"))?;
        let low = register(self.0, *address + 1).map_err(|e| format!("{e:?}"))?;
        // The low byte holds five bits; anything above them is a bad read, not a stopped fan.
        if low & 0xE0 != 0 {
            return Err(format!("tachometer low byte {low:#04x}"));
        }
        let count = u32::from(high) << 5 | u32::from(low);
        match count {
            0x1FFF.. => Ok(0),
            // Too fast to be a fan.
            _ if count < 1_350_000 / MAX_RPM => Err(format!("tachometer count {count}")),
            _ => Ok(1_350_000 / count),
        }
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
struct Policy {
    /// `PWM` or `DC`, as the BIOS wrote it.
    drive: Option<String>,
    profile: Option<FanProfile>,
    source: Option<FanTempSource>,
    curve: Vec<FanCurvePoint>,
}

fn text(value: &Value) -> &str {
    match value {
        Value::Text(t) => t.trim(),
        Value::Num(_) => "",
    }
}

/// The BIOS policy of one `FanType`. Anything unexpected is left empty.
fn read_policy<T: Transport>(bios: &mut T, fan_type: u8) -> Result<Policy, WmiError> {
    let out = call(
        bios,
        GET_FAN_POLICY,
        &[("FanType", Arg::Byte(fan_type))],
        &["ErrorCode", "Mode", "Profile", "Source"],
    )?;
    let mut policy = Policy::default();
    if out[0] != Value::Num(0) {
        return Ok(policy);
    }
    let drive = text(&out[1]);
    if ["PWM", "DC", "AUTO"].contains(&drive) {
        policy.drive = Some(drive.to_owned());
    }
    let profile = text(&out[2]).to_ascii_lowercase().replace([' ', '_'], "");
    policy.profile = match profile.as_str() {
        "silent" => Some(FanProfile::Silent),
        "standard" => Some(FanProfile::Standard),
        "turbo" => Some(FanProfile::Turbo),
        "fullspeed" => Some(FanProfile::FullSpeed),
        _ => None,
    };
    policy.source = text(&out[3])
        .eq_ignore_ascii_case("CPU")
        .then_some(FanTempSource::Cpu);
    // The manual curve is what runs only when the profile is manual.
    if profile == "manual" && policy.drive.is_some() {
        policy.curve = read_curve(bios, fan_type, drive)?;
    }
    Ok(policy)
}

fn read_curve<T: Transport>(
    bios: &mut T,
    fan_type: u8,
    drive: &str,
) -> Result<Vec<FanCurvePoint>, WmiError> {
    let out = call(
        bios,
        GET_FAN_CURVE,
        &[("FanType", Arg::Byte(fan_type)), ("Mode", Arg::Text(drive))],
        &[
            "ErrorCode",
            "LowTemp",
            "LowDuty",
            "MidTemp",
            "MidDuty",
            "HighTemp",
            "HighDuty",
        ],
    )?;
    if out[0] != Value::Num(0) {
        return Ok(Vec::new());
    }
    let points: Vec<FanCurvePoint> = out[1..]
        .as_chunks::<2>()
        .0
        .iter()
        .filter_map(|pair| {
            let (temp, duty) = (byte(&pair[0])?, byte(&pair[1])?);
            ((20..=100).contains(&temp) && duty <= 100).then(|| FanCurvePoint {
                temp_c: f32::from(temp),
                duty_pct: duty,
            })
        })
        .collect();
    let rising = points
        .windows(2)
        .all(|w| w[0].temp_c < w[1].temp_c && w[0].duty_pct <= w[1].duty_pct);
    Ok(if points.len() == 3 && rising {
        points
    } else {
        Vec::new()
    })
}

/// Makes no call unless `quiet` says, right before it, that nobody else is using the chip.
struct Guarded<T> {
    bios: T,
    quiet: fn() -> bool,
    blocked: bool,
}

impl<T: Transport> Transport for Guarded<T> {
    fn exec(
        &mut self,
        method: Method,
        args: &[(&str, Arg)],
        out: &[&str],
    ) -> Result<Vec<Value>, WmiError> {
        if self.blocked || !(self.quiet)() {
            self.blocked = true;
            return Err(WmiError::Busy);
        }
        self.bios.exec(method, args, out)
    }
}

/// The worker's state between ticks.
struct Reader<T> {
    bios: Guarded<T>,
    ticks: u32,
    policies: [Policy; 5],
    last: Option<Report>,
}

impl<T: Transport> Reader<T> {
    fn new(bios: T, quiet: fn() -> bool) -> Self {
        Self {
            bios: Guarded {
                bios,
                quiet,
                blocked: false,
            },
            ticks: 0,
            policies: Default::default(),
            last: None,
        }
    }

    fn tick(&mut self) -> Report {
        let n = self.ticks;
        self.ticks = self.ticks.wrapping_add(1);
        if !n.is_multiple_of(REGISTERS_EVERY)
            && let Some(last) = &self.last
        {
            return last.clone();
        }
        let report = self
            .read(n.is_multiple_of(POLICY_EVERY))
            .unwrap_or_else(Report::from);
        self.last = Some(report.clone());
        report
    }

    fn read(&mut self, policies: bool) -> Result<Report, WmiError> {
        // Recorded, not required: the NCT6701D need not answer Nuvoton's vendor id here
        // (LibreHardwareMonitor skips that check). All zeros or all ones means nothing answered.
        let identity = [
            register(&mut self.bios, VENDOR_HIGH)?,
            register(&mut self.bios, VENDOR_LOW)?,
            register(&mut self.bios, CHIP_ID)?,
        ];
        let known = identity != [0; 3] && identity != [0xFF; 3];
        if policies {
            for (channel, policy) in CHANNELS.iter().zip(&mut self.policies) {
                *policy = match read_policy(&mut self.bios, channel.fan_type) {
                    Err(WmiError::Failed(_)) => Policy::default(),
                    other => other?,
                };
            }
        }
        let headers = CHANNELS
            .iter()
            .zip(&self.policies)
            .map(|(channel, policy)| {
                let id = channel.channel;
                let mut chip = Chip(&mut self.bios);
                let rpm = known.then(|| chip.read_rpm(id).ok()).flatten();
                let mode = known.then(|| chip.read_mode(id).ok()).flatten();
                let duty_pct = DUTY
                    .get(usize::from(id))
                    .filter(|_| known)
                    .and_then(|a| register(&mut self.bios, *a).ok())
                    // A header whose other registers are unreadable has no duty either.
                    .filter(|_| rpm.is_some() || mode.is_some())
                    .map(|raw| ((u32::from(raw) * 100 + 127) / 255) as u8);
                FanHeader {
                    id,
                    name: match &policy.drive {
                        Some(drive) => format!("{} ({drive})", channel.name),
                        None => channel.name.to_owned(),
                    },
                    kind: channel.kind,
                    rpm,
                    duty_pct,
                    mode,
                    temp_source: policy.source.unwrap_or(FanTempSource::Unknown),
                    min_duty_pct: floor_pct(channel.kind),
                    profile: policy.profile,
                    curve: policy.curve.clone(),
                    write_denied_reason: Some(READ_ONLY_REASON.to_owned()),
                }
            })
            .collect();
        // A call refused halfway is swallowed above; do not pass that off as a reading.
        if std::mem::take(&mut self.bios.blocked) {
            return Err(WmiError::Busy);
        }
        let note = (!known).then(|| "The fan chip does not answer: speeds are not read".to_owned());
        Ok(Report::Read { headers, note })
    }
}

/// The connection to the BIOS: made only while the chip is free, and made again after a failure.
struct Link<T> {
    reader: Option<Reader<T>>,
    quiet: fn() -> bool,
    wait: u32,
    failure: Report,
}

impl<T: Transport> Link<T> {
    fn new(quiet: fn() -> bool) -> Self {
        Self {
            reader: None,
            quiet,
            wait: 0,
            failure: Report::Absent,
        }
    }

    fn tick(&mut self, connect: impl FnOnce() -> Result<T, WmiError>) -> Report {
        if !(self.quiet)() {
            // Start afresh afterwards: the service may have changed every setting.
            self.reader = None;
            return Report::Busy;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return self.failure.clone();
        }
        let report = match &mut self.reader {
            Some(reader) => reader.tick(),
            None => match connect() {
                Ok(bios) => self.reader.insert(Reader::new(bios, self.quiet)).tick(),
                Err(e) => Report::from(e),
            },
        };
        match &report {
            Report::Read { .. } => {}
            Report::Busy => self.reader = None,
            Report::Absent | Report::Denied | Report::Failed(_) => {
                self.reader = None;
                self.wait = RETRY_AFTER;
                self.failure = report.clone();
            }
        }
        report
    }
}

/// True only when `AsusFanControlService` is stopped or not installed. Every other state, and any
/// failure to ask, is false.
fn chip_is_free() -> bool {
    use windows_sys::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, GetLastError};
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
        SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOPPED,
    };
    let name = win::wide(ASUS_SERVICE);
    // SAFETY: handles are checked for null and closed on every path; `name` is NUL-terminated and
    // `status` is read only after QueryServiceStatus filled it.
    unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return false;
        }
        let service = OpenServiceW(manager, name.as_ptr(), SERVICE_QUERY_STATUS);
        let free = if service.is_null() {
            GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST
        } else {
            let mut status: SERVICE_STATUS = std::mem::zeroed();
            let stopped = QueryServiceStatus(service, &mut status) != 0
                && status.dwCurrentState == SERVICE_STOPPED;
            CloseServiceHandle(service);
            stopped
        };
        CloseServiceHandle(manager);
        free
    }
}

/// The `--fan-worker` process.
pub fn worker_main() {
    // Also here: running the flag by hand must not reach the BIOS while the driver is off.
    if !ENABLED {
        return;
    }
    let mut link = Link::new(chip_is_free);
    worker::run(|| Some(link.tick(Com::connect)));
}

/// Where the driver gets the worker's newest report; `None` when there is no fresh one.
type Source = Box<dyn FnMut() -> Option<Report> + Send>;

pub struct AsusFan {
    source: Source,
    headers: Vec<FanHeader>,
    problem: Option<String>,
}

impl AsusFan {
    fn new(source: Source) -> Self {
        Self {
            source,
            headers: Vec::new(),
            problem: None,
        }
    }

    /// Takes the newest report. An error is returned once, when it changes, so it is not logged
    /// again on every poll; `clear_error` removes it after recovery.
    fn poll(&mut self) -> Result<(), String> {
        let (headers, problem) = match (self.source)() {
            Some(Report::Read { headers, note }) => (headers, note),
            Some(Report::Denied) => (
                Vec::new(),
                Some("Reading the ASUS fans needs administrator rights".to_owned()),
            ),
            Some(Report::Absent) => (
                Vec::new(),
                Some("The ASUS fan interface is gone".to_owned()),
            ),
            Some(Report::Busy) => (
                Vec::new(),
                Some(format!(
                    "Fan speeds are paused while {ASUS_SERVICE} (Armoury Crate) is running, \
                     so that only one program uses the fan chip at a time"
                )),
            ),
            Some(Report::Failed(why)) => (
                Vec::new(),
                Some(format!("The ASUS fan interface failed: {why}")),
            ),
            None => (
                Vec::new(),
                Some("The ASUS fan reader is not answering".to_owned()),
            ),
        };
        self.headers = headers;
        let new = problem != self.problem;
        self.problem = problem;
        match &self.problem {
            Some(problem) if new => Err(problem.clone()),
            _ => Ok(()),
        }
    }
}

impl DeviceDriver for AsusFan {
    fn id(&self) -> DeviceId {
        DeviceId::Fan(0)
    }
    fn stable_id(&self) -> StableId {
        StableId::new("fan:asus-wmi:0")
    }
    fn is_stable(&self) -> bool {
        true
    }
    fn declared_capabilities(&self) -> &'static [CapabilityKind] {
        &[CapabilityKind::Fan]
    }
    fn name(&self) -> String {
        "Motherboard fans".to_owned()
    }
    fn model(&self) -> Option<String> {
        Some(BOARD.to_owned())
    }
    fn start(&mut self) -> Result<(), String> {
        self.poll()
    }
    fn controls(&self) -> Vec<Control> {
        Vec::new()
    }
    fn snapshot_caps(&self) -> CapabilitySnapshot {
        CapabilitySnapshot {
            fans: self.headers.clone(),
            ..Default::default()
        }
    }
    fn clear_error(&self) -> bool {
        self.problem.is_none()
    }
    fn wake(&self) -> Option<Duration> {
        Some(POLL)
    }
    fn tick(&mut self) -> Result<(), String> {
        self.poll()
    }
    fn set(&mut self, control: ControlId, value: ControlValue) -> Result<(), String> {
        reject_write(control, &value)
    }
    fn reapply(&mut self) -> Result<(), String> {
        Ok(())
    }
}

fn board_matches(manufacturer: &str, product: &str) -> bool {
    manufacturer == "ASUSTeK COMPUTER INC." && product == BOARD
}

/// The board's name from the firmware, as Windows keeps it in the registry.
fn bios_value(name: &str) -> String {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = win::wide(r"HARDWARE\DESCRIPTION\System\BIOS");
    let name = win::wide(name);
    let mut buf = [0u16; 128];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: NUL-terminated names; `buf` holds `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return String::new();
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_owned()
}

/// The fan device for this PC, or `None`: driver off, another board, or no WMI class.
pub fn detect() -> Option<AsusFan> {
    if !ENABLED
        || !board_matches(
            &bios_value("BaseBoardManufacturer"),
            &bios_value("BaseBoardProduct"),
        )
    {
        return None;
    }
    let mut worker: Worker<Report> = Worker::start(Mode::FanWorker)?;
    let started = Instant::now();
    let mut first = worker.latest();
    while first.is_none() && started.elapsed() < FIRST_REPORT {
        std::thread::sleep(Duration::from_millis(100));
        first = worker.latest();
    }
    (first != Some(Report::Absent)).then(|| AsusFan::new(Box::new(move || worker.latest())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct FakeBios {
        registers: HashMap<u16, u32>,
        error_code: u32,
        profile: &'static str,
        drive: &'static str,
        source: &'static str,
        fail: Option<fn() -> WmiError>,
        calls: Vec<&'static str>,
    }

    impl Default for FakeBios {
        fn default() -> Self {
            let mut registers =
                HashMap::from([(VENDOR_HIGH, 0x5C), (VENDOR_LOW, 0xA3), (CHIP_ID, 0x12)]);
            for i in 0..7 {
                // 1350 counts = 1000 RPM.
                registers.insert(TACH[i], 1350 >> 5);
                registers.insert(TACH[i] + 1, 1350 & 0x1F);
                registers.insert(FAN_MODE[i], 0x40);
            }
            for address in DUTY {
                registers.insert(address, 128);
            }
            Self {
                registers,
                error_code: 0,
                profile: "Standard",
                drive: "PWM",
                source: "CPU",
                fail: None,
                calls: Vec::new(),
            }
        }
    }

    impl Transport for FakeBios {
        fn exec(
            &mut self,
            method: Method,
            args: &[(&str, Arg)],
            out: &[&str],
        ) -> Result<Vec<Value>, WmiError> {
            self.calls.push(method.name());
            if let Some(fail) = self.fail {
                return Err(fail());
            }
            if method.name() == READ_REGISTER {
                let [(_, Arg::Byte(bank)), (_, Arg::Byte(index))] = args else {
                    panic!("bad arguments");
                };
                let address = u16::from_be_bytes([*bank, *index]);
                return Ok(vec![Value::Num(self.registers[&address])]);
            }
            Ok(out
                .iter()
                .map(|name| match *name {
                    "ErrorCode" => Value::Num(self.error_code),
                    "Mode" => Value::Text(self.drive.to_owned()),
                    "Profile" => Value::Text(self.profile.to_owned()),
                    "Source" => Value::Text(self.source.to_owned()),
                    "LowTemp" => Value::Num(30),
                    "LowDuty" => Value::Num(30),
                    "MidTemp" => Value::Num(60),
                    "MidDuty" => Value::Num(60),
                    "HighTemp" => Value::Num(80),
                    "HighDuty" => Value::Num(100),
                    other => panic!("unexpected output {other}"),
                })
                .collect())
        }
    }

    fn free() -> bool {
        true
    }

    thread_local! {
        /// How many more times `counted` says the chip is free.
        static FREE_FOR: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    fn counted() -> bool {
        FREE_FOR.with(|left| {
            let free = left.get() > 0;
            left.set(left.get().saturating_sub(1));
            free
        })
    }

    fn headers(bios: FakeBios) -> (Vec<FanHeader>, Option<String>) {
        match Reader::new(bios, free).tick() {
            Report::Read { headers, note } => (headers, note),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn normal_data_fills_every_header() {
        let (headers, note) = headers(FakeBios::default());
        assert_eq!(note, None);
        assert_eq!(headers.len(), 5);
        let cpu = &headers[1];
        assert_eq!(cpu.name, "CPU_FAN (PWM)");
        assert_eq!((cpu.rpm, cpu.duty_pct), (Some(1000), Some(50)));
        assert_eq!(cpu.mode, Some(FanMode::Bios));
        assert_eq!(cpu.profile, Some(FanProfile::Standard));
        assert_eq!(cpu.temp_source, FanTempSource::Cpu);
        assert!(cpu.curve.is_empty(), "not the manual profile");
        let pump = &headers[4];
        assert_eq!((pump.id, pump.kind), (6, FanKind::Pump), "seventh channel");
        assert_eq!(pump.duty_pct, Some(50));
        assert!(headers.iter().all(|h| h.write_denied_reason.is_some()));
    }

    #[test]
    fn manual_profile_reads_the_curve() {
        let (headers, _) = headers(FakeBios {
            profile: "Manual",
            ..Default::default()
        });
        assert_eq!(headers[1].curve.len(), 3);
        assert_eq!(headers[1].profile, None);
    }

    #[test]
    fn error_code_and_strange_strings_leave_fields_empty() {
        for bios in [
            FakeBios {
                error_code: 2,
                ..Default::default()
            },
            FakeBios {
                profile: "\u{202e}?",
                drive: "<script>",
                source: "",
                ..Default::default()
            },
        ] {
            let (headers, _) = headers(bios);
            let cpu = &headers[1];
            assert_eq!(cpu.name, "CPU_FAN");
            assert_eq!(cpu.profile, None);
            assert_eq!(cpu.temp_source, FanTempSource::Unknown);
            assert!(cpu.curve.is_empty());
            assert_eq!(cpu.rpm, Some(1000), "registers do not depend on the policy");
        }
    }

    #[test]
    fn out_of_range_readings_are_empty_not_invented() {
        let mut bios = FakeBios::default();
        bios.registers.insert(TACH[0], 0);
        bios.registers.insert(TACH[0] + 1, 1);
        bios.registers.insert(TACH[1], 0xFF);
        bios.registers.insert(TACH[1] + 1, 0x1F);
        bios.registers.insert(DUTY[0], 0xFFFF_FFFF);
        bios.registers.insert(FAN_MODE[0], 0xF0);
        let (headers, _) = headers(bios);
        let first = &headers[0];
        assert_eq!((first.rpm, first.duty_pct, first.mode), (None, None, None));
        assert_eq!(headers[1].rpm, Some(0), "stopped");
    }

    #[test]
    fn a_silent_chip_gives_no_speeds_and_says_why() {
        for silent in [0, 0xFF] {
            let mut bios = FakeBios::default();
            for address in [VENDOR_HIGH, VENDOR_LOW, CHIP_ID] {
                bios.registers.insert(address, silent);
            }
            let (headers, note) = headers(bios);
            assert!(
                headers
                    .iter()
                    .all(|h| h.rpm.is_none() && h.duty_pct.is_none() && h.mode.is_none())
            );
            assert!(note.unwrap().contains("does not answer"));
        }
    }

    #[test]
    fn another_vendor_id_still_reads_speeds() {
        let mut bios = FakeBios::default();
        bios.registers.insert(VENDOR_HIGH, 0);
        bios.registers.insert(VENDOR_LOW, 0);
        let (headers, note) = headers(bios);
        assert_eq!((note, headers[1].rpm), (None, Some(1000)));
    }

    #[test]
    fn a_read_of_all_ones_is_blank_not_a_stopped_fan_at_full_duty() {
        let mut bios = FakeBios::default();
        for address in [TACH[1], TACH[1] + 1, DUTY[1], FAN_MODE[1]] {
            bios.registers.insert(address, 0xFF);
        }
        let (headers, _) = headers(bios);
        let cpu = &headers[1];
        assert_eq!((cpu.rpm, cpu.duty_pct, cpu.mode), (None, None, None));
    }

    #[test]
    fn nothing_is_called_while_the_asus_service_runs() {
        FREE_FOR.set(0);
        let mut link = Link::new(counted);
        let report = link.tick(|| -> Result<FakeBios, WmiError> { panic!("no connection") });
        assert_eq!(report, Report::Busy);

        let mut fan = AsusFan::new(Box::new(|| Some(Report::Busy)));
        assert!(fan.start().unwrap_err().contains(ASUS_SERVICE));
        assert!(fan.snapshot_caps().fans.is_empty());
    }

    #[test]
    fn a_service_that_starts_between_two_calls_stops_the_read() {
        FREE_FOR.set(5);
        let mut reader = Reader::new(FakeBios::default(), counted);
        assert_eq!(reader.tick(), Report::Busy);
        assert_eq!(reader.bios.bios.calls.len(), 5);
    }

    #[test]
    fn a_failed_connection_is_made_again_after_a_pause() {
        let mut link = Link::new(free);
        let mut connects = 0;
        for _ in 0..=RETRY_AFTER {
            let report = link.tick(|| -> Result<FakeBios, WmiError> {
                connects += 1;
                Err(WmiError::Failed("gone".to_owned()))
            });
            assert_eq!(report, Report::Failed("gone".to_owned()));
        }
        assert_eq!(connects, 1);
        let report = link.tick(|| {
            connects += 1;
            Ok(FakeBios::default())
        });
        assert!(matches!(report, Report::Read { .. }) && connects == 2);

        // A failure of an open connection drops it too.
        link.reader.as_mut().unwrap().bios.bios.fail = Some(|| WmiError::Failed("lost".to_owned()));
        link.tick(|| panic!("cached tick"));
        link.tick(|| panic!("still connected"));
        assert!(link.reader.is_none() && link.wait > 0);
    }

    #[test]
    fn missing_class_and_missing_rights_are_reported() {
        let absent = FakeBios {
            fail: Some(|| WmiError::Absent),
            ..Default::default()
        };
        assert_eq!(Reader::new(absent, free).tick(), Report::Absent);
        let denied = FakeBios {
            fail: Some(|| WmiError::Denied),
            ..Default::default()
        };
        assert_eq!(Reader::new(denied, free).tick(), Report::Denied);
    }

    #[test]
    fn the_reader_only_calls_read_methods_and_spaces_them_out() {
        let bios = FakeBios {
            profile: "Manual",
            ..Default::default()
        };
        let mut reader = Reader::new(bios, free);
        reader.tick();
        let first = reader.bios.bios.calls.len();
        reader.tick();
        assert_eq!(reader.bios.bios.calls.len(), first, "cached tick");
        reader.tick();
        assert!(
            !reader.bios.bios.calls[first..].contains(&GET_FAN_POLICY),
            "no SMI between policy reads"
        );
        assert!(
            call(&mut reader.bios, "SetFanPolicy", &[], &[]).is_err()
                && !reader.bios.bios.calls.contains(&"SetFanPolicy")
        );
    }

    #[test]
    fn a_silent_worker_clears_the_readings_and_errors_once() {
        let (headers, note) = headers(FakeBios::default());
        let mut reports = vec![
            Some(Report::Read { headers, note }),
            None,
            None,
            Some(Report::Denied),
        ]
        .into_iter();
        let mut fan = AsusFan::new(Box::new(move || reports.next().flatten()));
        assert!(fan.start().is_ok());
        assert_eq!(fan.snapshot_caps().fans.len(), 5);
        assert!(fan.tick().unwrap_err().contains("not answering"));
        assert!(fan.snapshot_caps().fans.is_empty(), "no frozen numbers");
        assert!(fan.tick().is_ok(), "same problem is not repeated");
        assert!(!fan.clear_error());
        assert!(fan.tick().unwrap_err().contains("administrator"));
    }

    #[test]
    fn the_driver_refuses_writes_and_only_this_board_matches() {
        let mut fan = AsusFan::new(Box::new(|| None));
        assert!(
            fan.set(ControlId::FanSpeed(0), ControlValue::Int(50))
                .is_err()
        );
        assert!(board_matches("ASUSTeK COMPUTER INC.", BOARD));
        assert!(!board_matches("ASUSTeK COMPUTER INC.", "PRIME B650-PLUS"));
        assert!(!board_matches("Micro-Star", BOARD));
    }
}
