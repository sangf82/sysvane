//! Read-only fan driver for the ASUS TUF GAMING B850M-PLUS WIFI: speeds, duty and mode from the fan
//! chip (`lpc`), and what the BIOS has set for each header through its WMI class. The settings are the
//! BIOS's, not necessarily what is running now (ASUS's Fan Xpert loads its own curves into the chip).
//!
//! Nothing is read unless the Fan page is on screen: the UI renews a lease with the core, the core
//! passes it to the `--fan-worker` child on its stdin (a firmware or driver call can hang), and the
//! child stops, and locks the chip again, when the lease runs out or the pipe closes. The chip is read
//! while ASUS's service is stopped, or running and settled; the BIOS only while it is stopped.

use super::lpc::{self, ChipError, Sample};
use super::safety::floor_pct;
use super::wmi::{Arg, Com, GET_FAN_CURVE, GET_FAN_POLICY, Method, Transport, Value, WmiError};
use super::{READ_ONLY_REASON, reject_write};
use crate::modules::DeviceDriver;
use crate::modules::device::{CapabilityKind, CapabilitySnapshot, StableId};
use crate::system::mode::Mode;
use crate::system::win;
use crate::system::worker::{self, Worker};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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
/// The policy read is an SMI, so it is rare.
const POLICY_EVERY: u32 = 60;
const SPEEDS_EVERY: u32 = 4;
/// Worker ticks between a failure of the BIOS and the next connection.
const RETRY_AFTER: u32 = 30;
/// How long one renewal of the UI's lease lasts. The UI renews every 2 seconds.
const LEASE: Duration = Duration::from_secs(6);
/// A running ASUS service, and the machine, must be this old: the service loads its curves into the
/// chip after boot and after waking.
const SETTLE: Duration = Duration::from_secs(60);
const LEFT_UNLOCKED: &str = "WARNING: the fan chip could not be locked again. Fan speeds are not \
                             read until SysVane's core restarts. Shut the PC down (not Restart) to \
                             reset the chip.";
/// ASUS's service writes the same chip (at boot and resume), and neither side locks the other out.
const ASUS_SERVICE: &str = "AsusFanControlService";

struct Channel {
    /// The fan chip's channel number, also the header id.
    channel: u8,
    name: &'static str,
    kind: FanKind,
    /// `FanType` of the BIOS policy methods; `None` when this BIOS has none for the header.
    fan_type: Option<u8>,
}

const fn channel(channel: u8, name: &'static str, kind: FanKind, fan_type: Option<u8>) -> Channel {
    Channel {
        channel,
        name,
        kind,
        fan_type,
    }
}

// Names and chip channels: this board's `AsusFanControlService` log. `FanType` 0..=3 answered on this
// board on 2026-12-26; 4 was refused (ErrorCode 3), so the pump has no BIOS policy here.
const CHANNELS: [Channel; 5] = [
    channel(0, "CHA_FAN1", FanKind::ChassisFan, Some(1)),
    channel(1, "CPU_FAN", FanKind::CpuFan, Some(0)),
    channel(2, "CHA_FAN2", FanKind::ChassisFan, Some(2)),
    channel(3, "CHA_FAN3", FanKind::ChassisFan, Some(3)),
    channel(6, "AIO_PUMP", FanKind::Pump, None),
];

/// One line from the worker.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Report {
    Read {
        headers: Vec<FanHeader>,
        /// Why readings are missing, when they are.
        note: Option<String>,
    },
    /// CR 0x28 could not be put back: the chip is not read again.
    LeftUnlocked { headers: Vec<FanHeader> },
}

fn bios_problem(e: WmiError) -> String {
    match e {
        WmiError::Absent => "The ASUS fan interface is gone".to_owned(),
        WmiError::Denied => "Reading the ASUS fans needs administrator rights".to_owned(),
        WmiError::Busy => format!("{ASUS_SERVICE} started while the BIOS was being asked"),
        WmiError::Failed(why) => format!("The ASUS fan interface failed: {why}"),
    }
}

/// What may be touched now.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Gate {
    /// Nobody is looking at the page.
    Unwatched,
    NotElevated,
    /// The machine or ASUS's service has only just started.
    Settling,
    /// The service is starting or stopping, or Windows could not be asked.
    Changing,
    /// The service is running and settled: the chip, not the BIOS.
    Shared,
    /// The service is stopped or not installed.
    Free,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Service {
    Free,
    /// How long its process has run.
    Running(Duration),
    Other,
}

fn gate_of(service: Service, awake: Option<Duration>) -> Gate {
    match (service, awake) {
        (Service::Free, _) => Gate::Free,
        (Service::Running(age), Some(awake)) if age >= SETTLE && awake >= SETTLE => Gate::Shared,
        (Service::Running(_), Some(_)) => Gate::Settling,
        _ => Gate::Changing,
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

/// Reads the chip's speeds; `lpc::hardware`, or a fake.
type Chip = Box<dyn FnMut(fn() -> bool) -> Result<Vec<Sample>, ChipError>>;

/// The worker's state between ticks.
struct Reader<T> {
    /// Asked before every register of the chip.
    may_read: fn() -> bool,
    /// Asked before every BIOS call.
    may_ask: fn() -> bool,
    bios: Option<Guarded<T>>,
    policies: [Policy; 5],
    /// Ticks until the BIOS is asked again.
    policy_in: u32,
    policy_note: Option<String>,
    chip: Chip,
    /// Ticks until the chip is read again.
    speed_in: u32,
    samples: Vec<Sample>,
    speed_note: Option<String>,
    left_unlocked: bool,
}

impl<T: Transport> Reader<T> {
    fn new(may_read: fn() -> bool, may_ask: fn() -> bool, chip: Chip) -> Self {
        Self {
            may_read,
            may_ask,
            bios: None,
            policies: Default::default(),
            policy_in: 0,
            policy_note: None,
            chip,
            speed_in: 0,
            samples: Vec::new(),
            speed_note: None,
            left_unlocked: false,
        }
    }

    /// Drops everything read, so that no old number stays on screen.
    fn forget(&mut self) {
        self.bios = None;
        self.policies = Default::default();
        (self.policy_in, self.policy_note) = (0, None);
        (self.speed_in, self.speed_note) = (0, None);
        self.samples.clear();
    }

    fn tick(&mut self, gate: Gate, connect: impl FnOnce() -> Result<T, WmiError>) -> Report {
        if self.left_unlocked {
            return Report::LeftUnlocked {
                headers: self.headers(),
            };
        }
        let idle = match gate {
            Gate::Unwatched => Some(None),
            Gate::NotElevated => Some(Some(
                "Reading the ASUS fans needs administrator rights".to_owned(),
            )),
            Gate::Settling => Some(Some(
                "Waiting a minute after starting or waking before reading the fan chip".to_owned(),
            )),
            Gate::Changing => Some(Some(format!(
                "{ASUS_SERVICE} is starting or stopping, or its state is unknown: \
                 the fan chip is not read"
            ))),
            Gate::Shared | Gate::Free => None,
        };
        if let Some(note) = idle {
            self.forget();
            return Report::Read {
                headers: self.headers(),
                note,
            };
        }
        if gate == Gate::Free {
            self.read_bios(connect);
        } else {
            self.bios = None;
            self.policies = Default::default();
            self.policy_in = 0;
            self.policy_note = Some(format!(
                "BIOS settings are shown only while {ASUS_SERVICE} (Armoury Crate) is stopped"
            ));
        }
        if self.speed_in == 0 {
            self.speed_in = SPEEDS_EVERY;
            self.speed_note = None;
            match (self.chip)(self.may_read) {
                Ok(samples) => self.samples = samples,
                // The gate closed mid-read; the next tick says why.
                Err(ChipError::Busy) => self.samples.clear(),
                Err(ChipError::Failed(why)) => {
                    self.samples.clear();
                    self.speed_note = Some(why);
                }
                Err(ChipError::LeftUnlocked) => {
                    self.samples.clear();
                    self.left_unlocked = true;
                    return Report::LeftUnlocked {
                        headers: self.headers(),
                    };
                }
            }
        }
        self.speed_in -= 1;
        Report::Read {
            headers: self.headers(),
            note: self.speed_note.clone().or_else(|| self.policy_note.clone()),
        }
    }

    fn read_bios(&mut self, connect: impl FnOnce() -> Result<T, WmiError>) {
        if self.policy_in > 0 {
            self.policy_in -= 1;
            return;
        }
        match self.read_policies(connect) {
            Ok(()) => (self.policy_in, self.policy_note) = (POLICY_EVERY - 1, None),
            Err(e) => {
                self.bios = None;
                self.policies = Default::default();
                (self.policy_in, self.policy_note) = (RETRY_AFTER, Some(bios_problem(e)));
            }
        }
    }

    fn read_policies(
        &mut self,
        connect: impl FnOnce() -> Result<T, WmiError>,
    ) -> Result<(), WmiError> {
        if !(self.may_ask)() {
            return Err(WmiError::Busy);
        }
        let bios = match &mut self.bios {
            Some(bios) => bios,
            None => self.bios.insert(Guarded {
                bios: connect()?,
                quiet: self.may_ask,
                blocked: false,
            }),
        };
        for (channel, policy) in CHANNELS.iter().zip(&mut self.policies) {
            if let Some(fan_type) = channel.fan_type {
                *policy = read_policy(bios, fan_type)?;
            }
        }
        Ok(())
    }

    fn sample(&self, channel: u8) -> Option<&Sample> {
        self.samples.iter().find(|s| s.channel == channel)
    }

    fn headers(&self) -> Vec<FanHeader> {
        CHANNELS
            .iter()
            .zip(&self.policies)
            .map(|(channel, policy)| (channel, policy, self.sample(channel.channel)))
            .map(|(channel, policy, sample)| FanHeader {
                id: channel.channel,
                name: channel.name.to_owned(),
                kind: channel.kind,
                rpm: sample.and_then(|s| s.rpm),
                duty_pct: sample.and_then(|s| s.duty_pct),
                mode: sample.and_then(|s| s.mode),
                temp_source: policy.source.unwrap_or(FanTempSource::Unknown),
                min_duty_pct: floor_pct(channel.kind),
                profile: policy.profile,
                curve: policy.curve.clone(),
                write_denied_reason: Some(READ_ONLY_REASON.to_owned()),
            })
            .collect()
    }
}

/// How long ASUS's service has been in its state, or that it is not there.
fn service() -> Service {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_SERVICE_DOES_NOT_EXIST, FILETIME, GetLastError,
    };
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_MANAGER_CONNECT,
        SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS_PROCESS,
        SERVICE_STOPPED,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    // Age of a process, from its creation time.
    let age = |pid: u32| {
        // SAFETY: the handle is checked and closed; the times are read only after the call filled them.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut times = [std::mem::zeroed::<FILETIME>(); 4];
            let [created, exited, kernel, user] = &mut times;
            let ok = GetProcessTimes(process, created, exited, kernel, user) != 0;
            CloseHandle(process);
            let mut now = std::mem::zeroed::<FILETIME>();
            GetSystemTimeAsFileTime(&mut now);
            ok.then(|| Duration::from_nanos(ticks(now).saturating_sub(ticks(times[0])) * 100))
        }
    };
    let name = win::wide(ASUS_SERVICE);
    // SAFETY: handles are checked for null and closed on every path; `name` is NUL-terminated and
    // `status` is read only after QueryServiceStatusEx filled it.
    unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return Service::Other;
        }
        let handle = OpenServiceW(manager, name.as_ptr(), SERVICE_QUERY_STATUS);
        let found = if handle.is_null() {
            if GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST {
                Service::Free
            } else {
                Service::Other
            }
        } else {
            let mut status: SERVICE_STATUS_PROCESS = std::mem::zeroed();
            let mut needed = 0;
            let asked = QueryServiceStatusEx(
                handle,
                SC_STATUS_PROCESS_INFO,
                (&raw mut status).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            ) != 0;
            CloseServiceHandle(handle);
            match status.dwCurrentState {
                _ if !asked => Service::Other,
                SERVICE_STOPPED => Service::Free,
                SERVICE_RUNNING => age(status.dwProcessId).map_or(Service::Other, Service::Running),
                _ => Service::Other,
            }
        };
        CloseServiceHandle(manager);
        found
    }
}

/// How long since the machine started or woke. A fast-startup boot counts as waking.
fn awake() -> Option<Duration> {
    use windows_sys::Win32::System::Power::{CallNtPowerInformation, LastWakeTime};
    use windows_sys::Win32::System::WindowsProgramming::QueryInterruptTime;
    let (mut woke, mut now) = (0u64, 0u64);
    // SAFETY: both outputs are u64s of the size passed; interrupt time is in 100 ns units.
    let status = unsafe {
        QueryInterruptTime(&mut now);
        CallNtPowerInformation(
            LastWakeTime,
            std::ptr::null(),
            0,
            (&raw mut woke).cast(),
            size_of::<u64>() as u32,
        )
    };
    (status == 0 && woke <= now).then(|| Duration::from_nanos((now - woke) * 100))
}

/// True only when `AsusFanControlService` is stopped or not installed. Every other state, and any
/// failure to ask, is false.
pub(super) fn chip_is_free() -> bool {
    service() == Service::Free
}

/// The lease as the worker holds it, and whether the core has closed the pipe.
static WATCHED_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
static CORE_GONE: AtomicBool = AtomicBool::new(false);

fn watched() -> bool {
    !CORE_GONE.load(Ordering::Acquire)
        && WATCHED_UNTIL
            .lock()
            .is_ok_and(|until| until.is_some_and(|until| Instant::now() < until))
}

fn may_read() -> bool {
    watched() && matches!(gate_of(service(), awake()), Gate::Shared | Gate::Free)
}

fn may_ask_bios() -> bool {
    watched() && chip_is_free()
}

/// A line from the core: `watch <milliseconds>`, at most one lease long. Anything else is ignored.
fn lease_from(line: &str) -> Option<Duration> {
    let millis = line.strip_prefix("watch ")?.parse().ok()?;
    Some(Duration::from_millis(millis)).filter(|d| *d <= LEASE)
}

/// The `--fan-worker` process.
pub fn worker_main() {
    // Also here: running the flag by hand must not reach the hardware while the driver is off.
    if !ENABLED {
        return;
    }
    std::thread::spawn(|| {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if let (Some(lease), Ok(mut until)) = (lease_from(&line), WATCHED_UNTIL.lock()) {
                *until = Some(Instant::now() + lease);
            }
        }
        CORE_GONE.store(true, Ordering::Release);
    });
    let elevated = crate::ipc::access::is_elevated();
    let mut reader = Reader::<Com>::new(may_read, may_ask_bios, Box::new(lpc::hardware()));
    worker::run_while(
        || !CORE_GONE.load(Ordering::Acquire),
        || {
            let gate = if !watched() {
                Gate::Unwatched
            } else if !elevated {
                Gate::NotElevated
            } else {
                gate_of(service(), awake())
            };
            Some(reader.tick(gate, Com::connect))
        },
    );
}

/// Tells the worker how much of the lease is left and gets its newest report; `None` when there is no
/// fresh one.
type Source = Box<dyn FnMut(Duration) -> Option<Report> + Send>;

pub struct AsusFan {
    source: Source,
    headers: Vec<FanHeader>,
    problem: Option<String>,
    watched_until: Option<Instant>,
    /// Kept for the life of the core, also if the worker is started again.
    left_unlocked: bool,
}

impl AsusFan {
    fn new(source: Source) -> Self {
        Self {
            source,
            headers: Vec::new(),
            problem: None,
            watched_until: None,
            left_unlocked: false,
        }
    }

    /// Takes the newest report. An error is returned once, when it changes, so it is not logged
    /// again on every poll; `clear_error` removes it after recovery.
    fn poll(&mut self) -> Result<(), String> {
        let lease = self
            .watched_until
            .filter(|_| !self.left_unlocked)
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .unwrap_or_default();
        let (mut headers, mut problem) = match (self.source)(lease) {
            Some(Report::Read { headers, note }) => (headers, note),
            Some(Report::LeftUnlocked { headers }) => {
                self.left_unlocked = true;
                (headers, None)
            }
            None => (
                Vec::new(),
                Some("The ASUS fan reader is not answering".to_owned()),
            ),
        };
        if self.left_unlocked {
            for h in &mut headers {
                (h.rpm, h.duty_pct, h.mode) = (None, None, None);
            }
            problem = Some(LEFT_UNLOCKED.to_owned());
        }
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
    /// The only command taken: the UI's lease on the Fan page (`Preview`). Nothing is written.
    fn set(&mut self, control: ControlId, value: ControlValue) -> Result<(), String> {
        match (control, value) {
            (ControlId::Preview, ControlValue::Bool(on)) => {
                self.watched_until = on.then(|| Instant::now() + LEASE);
                self.poll()
            }
            (control, value) => reject_write(control, &value),
        }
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
    Some(AsusFan::new(Box::new(move |lease| {
        worker.send(format!("watch {}", lease.as_millis()));
        worker.latest()
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers as this board did on 2026-12-26.
    struct FakeBios {
        error_code: u32,
        profile: &'static str,
        drive: &'static str,
        /// `None` is the real board: empty for the CPU header, `CPU` for the others.
        source: Option<&'static str>,
        fail: Option<fn() -> WmiError>,
        calls: Vec<&'static str>,
        fan_types: Vec<u8>,
    }

    impl Default for FakeBios {
        fn default() -> Self {
            Self {
                error_code: 0,
                profile: "STANDARD",
                drive: "AUTO",
                source: None,
                fail: None,
                calls: Vec::new(),
                fan_types: Vec::new(),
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
            let Some((_, Arg::Byte(fan_type))) = args.first() else {
                panic!("bad arguments");
            };
            assert!(*fan_type < 4, "this BIOS refuses FanType 4: never asked");
            self.fan_types.push(*fan_type);
            let source = self
                .source
                .unwrap_or(if *fan_type == 0 { "" } else { "CPU" });
            Ok(out
                .iter()
                .map(|name| match *name {
                    "ErrorCode" => Value::Num(self.error_code),
                    "Mode" => Value::Text(self.drive.to_owned()),
                    "Profile" => Value::Text(self.profile.to_owned()),
                    "Source" => Value::Text(source.to_owned()),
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

    fn never() -> bool {
        false
    }

    thread_local! {
        /// How many more times `counted` says yes.
        static FREE_FOR: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    fn counted() -> bool {
        FREE_FOR.with(|left| {
            let free = left.get() > 0;
            left.set(left.get().saturating_sub(1));
            free
        })
    }

    /// A chip that answers nothing.
    fn no_chip() -> Chip {
        Box::new(|_| Ok(Vec::new()))
    }

    /// A chip that answers the pump, or `error`, and counts its visits.
    fn chip(error: Option<fn() -> ChipError>) -> (Chip, std::rc::Rc<std::cell::Cell<u32>>) {
        let visits = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = visits.clone();
        let chip: Chip = Box::new(move |_| {
            count.set(count.get() + 1);
            match error {
                Some(error) => Err(error()),
                None => Ok(vec![Sample {
                    channel: 6,
                    rpm: Some(2400),
                    duty_pct: Some(80),
                    mode: Some(super::super::backend::FanMode::Bios),
                    raw: [0; 4],
                }]),
            }
        });
        (chip, visits)
    }

    fn unused() -> Result<FakeBios, WmiError> {
        panic!("the BIOS is not to be asked")
    }

    fn read(report: Report) -> (Vec<FanHeader>, Option<String>) {
        match report {
            Report::Read { headers, note } => (headers, note),
            other => panic!("{other:?}"),
        }
    }

    fn headers(bios: FakeBios) -> (Vec<FanHeader>, Option<String>) {
        let mut reader = Reader::new(free, free, no_chip());
        match reader.tick(Gate::Free, || Ok(bios)) {
            Report::Read { headers, note } => (headers, note),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_real_answers_fill_cpu_and_chassis_and_leave_the_pump_empty() {
        let (headers, note) = headers(FakeBios::default());
        assert_eq!(note, None);
        assert_eq!(headers.len(), 5);
        let cpu = &headers[1];
        assert_eq!(cpu.name, "CPU_FAN");
        assert_eq!(cpu.profile, Some(FanProfile::Standard));
        assert_eq!(cpu.temp_source, FanTempSource::Unknown);
        assert_eq!((cpu.rpm, cpu.duty_pct, cpu.mode), (None, None, None));
        for i in [0, 2, 3] {
            assert_eq!(headers[i].profile, Some(FanProfile::Standard));
            assert_eq!(headers[i].temp_source, FanTempSource::Cpu);
        }
        let pump = &headers[4];
        assert_eq!((pump.id, pump.kind, pump.profile), (6, FanKind::Pump, None));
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
                source: Some(""),
                ..Default::default()
            },
        ] {
            let (headers, _) = headers(bios);
            let chassis = &headers[0];
            assert_eq!(chassis.profile, None);
            assert_eq!(chassis.temp_source, FanTempSource::Unknown);
            assert!(chassis.curve.is_empty());
        }
    }

    #[test]
    fn the_chip_is_read_only_when_the_service_is_stopped_or_settled() {
        let old = Duration::from_secs(60);
        let young = Duration::from_secs(59);
        for (service, awake, gate) in [
            (Service::Free, None, Gate::Free),
            (Service::Free, Some(young), Gate::Free),
            (Service::Running(old), Some(old), Gate::Shared),
            (Service::Running(young), Some(old), Gate::Settling),
            (Service::Running(old), Some(young), Gate::Settling),
            (Service::Running(old), None, Gate::Changing),
            (Service::Other, Some(old), Gate::Changing),
        ] {
            assert_eq!(gate_of(service, awake), gate, "{service:?} {awake:?}");
        }
    }

    #[test]
    fn without_a_watched_and_settled_page_nothing_is_touched() {
        for gate in [
            Gate::Unwatched,
            Gate::NotElevated,
            Gate::Settling,
            Gate::Changing,
        ] {
            let (chip, visits) = chip(None);
            let mut reader = Reader::<FakeBios>::new(free, free, chip);
            for _ in 0..10 {
                let (headers, note) = read(reader.tick(gate, unused));
                assert_eq!(headers.len(), 5);
                assert!(headers.iter().all(|h| h.rpm.is_none()));
                assert_eq!(note.is_none(), gate == Gate::Unwatched);
            }
            assert_eq!(visits.get(), 0, "{gate:?}");
        }
    }

    #[test]
    fn a_running_service_gives_speeds_without_asking_the_bios() {
        let (chip, visits) = chip(None);
        let mut reader = Reader::<FakeBios>::new(free, free, chip);
        for _ in 0..=SPEEDS_EVERY {
            let (headers, note) = read(reader.tick(Gate::Shared, unused));
            assert_eq!((headers[4].rpm, headers[1].profile), (Some(2400), None));
            assert!(note.unwrap().contains("BIOS settings"));
        }
        assert_eq!(visits.get(), 2, "one visit every few ticks");
        // Old numbers go as soon as the page does.
        let (headers, _) = read(reader.tick(Gate::Unwatched, unused));
        assert_eq!(headers[4].rpm, None);
    }

    #[test]
    fn a_chip_failure_keeps_the_bios_settings_and_a_busy_chip_shows_no_old_numbers() {
        let (broken, _) = chip(Some(|| ChipError::Failed("locked".to_owned())));
        let mut reader = Reader::new(free, free, broken);
        let (headers, note) = read(reader.tick(Gate::Free, || Ok(FakeBios::default())));
        assert_eq!(note.as_deref(), Some("locked"));
        assert_eq!(headers[1].profile, Some(FanProfile::Standard));

        let (busy, _) = chip(Some(|| ChipError::Busy));
        let mut reader = Reader::new(free, free, busy);
        let (headers, _) = read(reader.tick(Gate::Free, || Ok(FakeBios::default())));
        assert_eq!(headers[4].rpm, None);
    }

    #[test]
    fn a_lock_left_open_stops_every_read_for_good() {
        let (chip, visits) = chip(Some(|| ChipError::LeftUnlocked));
        let mut reader = Reader::<FakeBios>::new(free, free, chip);
        for _ in 0..3 * SPEEDS_EVERY {
            assert!(matches!(
                reader.tick(Gate::Shared, unused),
                Report::LeftUnlocked { .. }
            ));
        }
        assert_eq!(visits.get(), 1);

        // The core keeps the warning and stops asking, also if a new worker reports readings.
        let (headers, note) = headers(FakeBios::default());
        let leases = std::sync::Arc::new(Mutex::new(Vec::new()));
        let asked = leases.clone();
        let mut reports = vec![
            Some(Report::LeftUnlocked {
                headers: headers.clone(),
            }),
            Some(Report::Read { headers, note }),
        ]
        .into_iter();
        let mut fan = AsusFan::new(Box::new(move |lease| {
            asked.lock().unwrap().push(lease);
            reports.next().flatten()
        }));
        assert!(fan.start().unwrap_err().starts_with("WARNING"));
        assert!(
            fan.set(ControlId::Preview, ControlValue::Bool(true))
                .is_ok()
        );
        assert_eq!(*leases.lock().unwrap(), [Duration::ZERO; 2]);
        assert!(!fan.clear_error());
    }

    #[test]
    fn a_service_that_starts_between_two_calls_stops_the_read() {
        FREE_FOR.set(3);
        let mut reader = Reader::new(free, counted, no_chip());
        let (headers, note) = read(reader.tick(Gate::Free, || Ok(FakeBios::default())));
        assert!(note.unwrap().contains(ASUS_SERVICE));
        assert_eq!(headers[1].profile, None);
        let mut refused = Reader::<FakeBios>::new(free, never, no_chip());
        read(refused.tick(Gate::Free, unused));
    }

    #[test]
    fn a_failed_bios_is_asked_again_after_a_pause_and_answers_are_spaced_out() {
        let mut reader = Reader::new(free, free, no_chip());
        let mut connects = 0;
        for _ in 0..=RETRY_AFTER {
            let (_, note) = read(reader.tick(Gate::Free, || {
                connects += 1;
                Err(WmiError::Failed("gone".to_owned()))
            }));
            assert!(note.unwrap().contains("gone"));
        }
        assert_eq!(connects, 1);
        read(reader.tick(Gate::Free, || Ok(FakeBios::default())));
        assert!(reader.policy_note.is_none());
        for _ in 1..POLICY_EVERY {
            reader.tick(Gate::Free, unused);
        }
        let bios = |r: &Reader<FakeBios>| r.bios.as_ref().unwrap().bios.fan_types.clone();
        assert_eq!(bios(&reader), [1, 0, 2, 3], "one policy read");
        reader.tick(Gate::Free, unused);
        assert_eq!(bios(&reader).len(), 8);
        let guarded = reader.bios.as_mut().unwrap();
        assert!(
            call(guarded, "SetFanPolicy", &[], &[]).is_err()
                && call(guarded, "asio_hw_fun21", &[], &[]).is_err()
                && guarded.bios.calls.len() == 8
        );
    }

    #[test]
    fn missing_class_and_missing_rights_are_reported() {
        for (error, said) in [
            (WmiError::Absent, "gone"),
            (WmiError::Denied, "administrator"),
        ] {
            let mut reader = Reader::<FakeBios>::new(free, free, no_chip());
            let (_, note) = read(reader.tick(Gate::Free, || Err(error)));
            assert!(note.unwrap().contains(said));
        }
    }

    #[test]
    fn the_lease_reaches_the_worker_and_runs_out() {
        let leases = std::sync::Arc::new(Mutex::new(Vec::new()));
        let asked = leases.clone();
        let mut fan = AsusFan::new(Box::new(move |lease| {
            asked.lock().unwrap().push(lease);
            None
        }));
        let _ = fan.start();
        let _ = fan.set(ControlId::Preview, ControlValue::Bool(true));
        fan.watched_until = Some(Instant::now() - Duration::from_secs(1));
        let _ = fan.tick();
        let _ = fan.set(ControlId::Preview, ControlValue::Bool(false));
        let leases = leases.lock().unwrap();
        assert!(leases[1] > Duration::from_secs(5) && leases[1] <= LEASE);
        assert_eq!([leases[0], leases[2], leases[3]], [Duration::ZERO; 3]);

        assert_eq!(lease_from("watch 1500"), Some(Duration::from_millis(1500)));
        for line in ["watch 6001", "watch -1", "watch", "write 1", ""] {
            assert_eq!(lease_from(line), None, "{line}");
        }
    }

    #[test]
    fn a_silent_worker_clears_the_readings_and_errors_once() {
        let (headers, note) = headers(FakeBios::default());
        let mut reports = vec![Some(Report::Read { headers, note }), None, None].into_iter();
        let mut fan = AsusFan::new(Box::new(move |_| reports.next().flatten()));
        assert!(fan.start().is_ok());
        assert_eq!(fan.snapshot_caps().fans.len(), 5);
        assert!(fan.tick().unwrap_err().contains("not answering"));
        assert!(fan.snapshot_caps().fans.is_empty(), "no frozen numbers");
        assert!(fan.tick().is_ok(), "same problem is not repeated");
        assert!(!fan.clear_error());
    }

    #[test]
    fn the_driver_refuses_writes_and_only_this_board_matches() {
        let mut fan = AsusFan::new(Box::new(|_| None));
        assert!(
            fan.set(ControlId::FanSpeed(0), ControlValue::Int(50))
                .is_err()
        );
        assert!(board_matches("ASUSTeK COMPUTER INC.", BOARD));
        assert!(!board_matches("ASUSTeK COMPUTER INC.", "PRIME B650-PLUS"));
        assert!(!board_matches("Micro-Star", BOARD));
    }
}
