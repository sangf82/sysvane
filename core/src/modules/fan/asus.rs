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

/// `bank << 8 | index`.
const VENDOR_HIGH: u16 = 0x804F;
const VENDOR_LOW: u16 = 0x004F;
const NUVOTON: u16 = 0x5CA3;
const CHIP_ID: u16 = 0x0058;
const NCT6799_CHIP_ID: u8 = 0xC1;
/// 13-bit tachometer count, high byte then low.
const TACH: [u16; 6] = [0x4B0, 0x4B2, 0x4B4, 0x4B6, 0x4B8, 0x4BA];
/// PWM output, 0..=255. The sixth depends on the chip, so it is separate.
const DUTY: [u16; 5] = [0x001, 0x003, 0x011, 0x013, 0x015];
const NCT6799_DUTY_6: u16 = 0xA09;
const FAN_MODE: [u16; 6] = [0x102, 0x202, 0x302, 0x802, 0x902, 0xA02];
const MAX_RPM: u32 = 10_000;

struct Channel {
    name: &'static str,
    kind: FanKind,
    /// `FanType` of the BIOS policy methods; `None` when not known.
    fan_type: Option<u8>,
}

const fn channel(name: &'static str, kind: FanKind, fan_type: Option<u8>) -> Channel {
    Channel {
        name,
        kind,
        fan_type,
    }
}

// Both mappings are UNCONFIRMED on this board; the first read checks them before `ENABLED`.
// Channel order is LibreHardwareMonitor's for the sister board B850M-PLUS II; `FanType` numbers
// come from one third-party project (MathisBrProton/opengear, `cooling.rs`).
const CHANNELS: [Channel; 6] = [
    channel("CHA_FAN1", FanKind::ChassisFan, Some(1)),
    channel("CPU_FAN", FanKind::CpuFan, Some(0)),
    channel("CHA_FAN2", FanKind::ChassisFan, Some(2)),
    channel("CHA_FAN3", FanKind::ChassisFan, Some(3)),
    channel("CPU_OPT", FanKind::CpuFan, None),
    channel("AIO_PUMP", FanKind::Pump, Some(4)),
];

/// One line from the worker.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Report {
    Absent,
    Denied,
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
    // The BIOS answers all ones when it cannot take its own lock.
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
        let count = u32::from(high) << 5 | u32::from(low & 0x1F);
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

/// The worker's state between ticks.
struct Reader<T> {
    bios: T,
    ticks: u32,
    policies: [Policy; 6],
    last: Option<Report>,
}

impl<T: Transport> Reader<T> {
    fn new(bios: T) -> Self {
        Self {
            bios,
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
        // Read-only, and it says whether the registers below mean anything.
        let vendor = u16::from_be_bytes([
            register(&mut self.bios, VENDOR_HIGH)?,
            register(&mut self.bios, VENDOR_LOW)?,
        ]);
        let chip_id = register(&mut self.bios, CHIP_ID)?;
        let known = vendor == NUVOTON;
        if policies {
            for (channel, policy) in CHANNELS.iter().zip(&mut self.policies) {
                if let Some(fan_type) = channel.fan_type {
                    *policy = match read_policy(&mut self.bios, fan_type) {
                        Err(WmiError::Failed(_)) => Policy::default(),
                        other => other?,
                    };
                }
            }
        }
        let headers = (0u8..)
            .zip(CHANNELS.iter().zip(&self.policies))
            .map(|(id, (channel, policy))| {
                let index = usize::from(id);
                let duty_address = DUTY
                    .get(index)
                    .copied()
                    .or_else(|| (chip_id == NCT6799_CHIP_ID).then_some(NCT6799_DUTY_6));
                let mut chip = Chip(&mut self.bios);
                let rpm = known.then(|| chip.read_rpm(id).ok()).flatten();
                let mode = known.then(|| chip.read_mode(id).ok()).flatten();
                let duty_pct = duty_address
                    .filter(|_| known)
                    .and_then(|a| register(&mut self.bios, a).ok())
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
        let note = (!known).then(|| {
            format!(
                "Unknown fan chip (vendor {vendor:#06x}, id {chip_id:#04x}): speeds are not read"
            )
        });
        Ok(Report::Read { headers, note })
    }
}

/// The `--fan-worker` process.
pub fn worker_main() {
    // Also here: running the flag by hand must not reach the BIOS while the driver is off.
    if !ENABLED {
        return;
    }
    let mut reader: Option<Reader<Com>> = None;
    worker::run(|| {
        if reader.is_none() {
            match Com::connect() {
                Ok(bios) => reader = Some(Reader::new(bios)),
                Err(e) => return Some(Report::from(e)),
            }
        }
        reader.as_mut().map(Reader::tick)
    });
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
            let mut registers = HashMap::from([
                (VENDOR_HIGH, 0x5C),
                (VENDOR_LOW, 0xA3),
                (CHIP_ID, u32::from(NCT6799_CHIP_ID)),
            ]);
            for i in 0..6 {
                // 1350 counts = 1000 RPM.
                registers.insert(TACH[i], 1350 >> 5);
                registers.insert(TACH[i] + 1, 1350 & 0x1F);
                registers.insert(FAN_MODE[i], 0x40);
            }
            for address in DUTY.into_iter().chain([NCT6799_DUTY_6]) {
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

    fn headers(bios: FakeBios) -> (Vec<FanHeader>, Option<String>) {
        match Reader::new(bios).tick() {
            Report::Read { headers, note } => (headers, note),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn normal_data_fills_every_header() {
        let (headers, note) = headers(FakeBios::default());
        assert_eq!(note, None);
        assert_eq!(headers.len(), 6);
        let cpu = &headers[1];
        assert_eq!(cpu.name, "CPU_FAN (PWM)");
        assert_eq!((cpu.rpm, cpu.duty_pct), (Some(1000), Some(50)));
        assert_eq!(cpu.mode, Some(FanMode::Bios));
        assert_eq!(cpu.profile, Some(FanProfile::Standard));
        assert_eq!(cpu.temp_source, FanTempSource::Cpu);
        assert!(cpu.curve.is_empty(), "not the manual profile");
        assert_eq!(headers[4].name, "CPU_OPT", "no FanType known");
        assert_eq!(headers[5].duty_pct, Some(50));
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
        bios.registers.insert(CHIP_ID, 0x12);
        let (headers, _) = headers(bios);
        let first = &headers[0];
        assert_eq!((first.rpm, first.duty_pct, first.mode), (None, None, None));
        assert_eq!(headers[1].rpm, Some(0), "stopped");
        assert_eq!(headers[5].duty_pct, None, "sixth register unknown");
    }

    #[test]
    fn an_unknown_chip_gives_no_speeds_and_says_why() {
        let mut bios = FakeBios::default();
        bios.registers.insert(VENDOR_LOW, 0);
        let (headers, note) = headers(bios);
        assert!(
            headers
                .iter()
                .all(|h| h.rpm.is_none() && h.duty_pct.is_none() && h.mode.is_none())
        );
        assert!(note.unwrap().contains("0x5c00"));
    }

    #[test]
    fn missing_class_and_missing_rights_are_reported() {
        let absent = FakeBios {
            fail: Some(|| WmiError::Absent),
            ..Default::default()
        };
        assert_eq!(Reader::new(absent).tick(), Report::Absent);
        let denied = FakeBios {
            fail: Some(|| WmiError::Denied),
            ..Default::default()
        };
        assert_eq!(Reader::new(denied).tick(), Report::Denied);
    }

    #[test]
    fn the_reader_only_calls_read_methods_and_spaces_them_out() {
        let mut reader = Reader::new(FakeBios {
            profile: "Manual",
            ..Default::default()
        });
        reader.tick();
        let first = reader.bios.calls.len();
        reader.tick();
        assert_eq!(reader.bios.calls.len(), first, "cached tick");
        reader.tick();
        assert!(
            !reader.bios.calls[first..].contains(&GET_FAN_POLICY),
            "no SMI between policy reads"
        );
        assert!(
            call(&mut reader.bios, "SetFanPolicy", &[], &[]).is_err()
                && !reader.bios.calls.contains(&"SetFanPolicy")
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
        assert_eq!(fan.snapshot_caps().fans.len(), 6);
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
