//! Fan speeds from this board's Nuvoton NCT6701D, read through PawnIO's signed `LpcIO` module
//! (namazso/PawnIO.Modules 0.2.12, LGPL-2.1, see `core/assets/pawnio/COPYING`).
//!
//! The module lets its caller write any Super I/O configuration register and any port of the
//! monitor, fan duty included. So everything SysVane writes goes through `write`, which can only
//! name: enter and leave configuration mode, select the monitor's logical device, set the index
//! port, and set the bank. `ioctl_find_bars` also writes, inside the module: it selects each logical
//! device in turn to learn which ports to allow.
//!
//! Access sequence and register numbers are hardware facts from LibreHardwareMonitor c1b6a53
//! (`LpcIO.cs`, `Nct677X.cs`, `RawSuperIoRegister.cs`, MPL-2.0) and this board's ACPI `RHWM`;
//! no code was copied. LibreHardwareMonitor also enables the monitor if it has to; SysVane does not,
//! and reports it instead.
//!
//! This board locks the monitor's I/O space (CR 0x28 bit 4). `visit` opens it, reads and puts CR 0x28
//! back as it was on every way out. Linux `nct6791_enable_io_mapping` and LibreHardwareMonitor
//! `NuvotonDisableIOSpaceLock` clear the same bit and leave it so; this board's ACPI `RHWM` restores it.

use super::backend::FanMode;
use crate::sensors::cputemp::PawnIo;
use crate::system::win::wide;
use std::ffi::CStr;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

static MODULE: &[u8] = include_bytes!("../../../assets/pawnio/LpcIO.bin");
/// SHA-256 of `LpcIO.bin` in the official `release_0_2_12.zip`.
const MODULE_SHA256: [u128; 2] = [
    0xb3896a1cab0d808fca31fe2ebcae045d,
    0x59dac690da87b17c858bb8da357eb45e,
];

const SELECT_SLOT: &CStr = c"ioctl_select_slot";
const FIND_BARS: &CStr = c"ioctl_find_bars";
const PIO_IN: &CStr = c"ioctl_pio_inb";
const PIO_OUT: &CStr = c"ioctl_pio_outb";
const CONFIG_IN: &CStr = c"ioctl_superio_inb";
const CONFIG_IN_WORD: &CStr = c"ioctl_superio_inw";
const CONFIG_OUT: &CStr = c"ioctl_superio_outb";

/// Super I/O configuration port of slot 0.
const CONFIG_PORT: u64 = 0x2E;
/// The monitor's base on this board (ACPI `IOHW`, and where ASUS's service writes).
const HWM_BASE: u16 = 0x290;
const INDEX_PORT: u64 = HWM_BASE as u64 + 5;
const DATA_PORT: u64 = HWM_BASE as u64 + 6;
const BANK_SELECT: u8 = 0x4E;
const HWM_DEVICE: u64 = 0x0B;
const CHIP_NCT6701D: u16 = 0xD806;
/// CR 0x28: the monitor's I/O space is locked.
const IO_LOCK: u8 = 0x10;
const LOCK_REGISTER: u64 = 0x28;

/// CR 0x28 as it was read while locked: the only value that can be put back.
#[derive(Clone, Copy)]
struct Locked(u8);

impl Locked {
    fn new(value: u8) -> Option<Self> {
        (value & IO_LOCK != 0).then_some(Self(value))
    }
}

/// Channel, tachometer (13 bits, high then low), duty out of 255, mode; `bank << 8 | index`.
const FANS: [(u8, u16, u16, u16); 5] = [
    (0, 0x4B0, 0x001, 0x102),
    (1, 0x4B2, 0x003, 0x202),
    (2, 0x4B4, 0x011, 0x302),
    (3, 0x4B6, 0x013, 0x802),
    (6, 0x4CC, 0x029, 0xB02),
];
const MAX_RPM: u32 = 10_000;

/// One call of the loaded module; the error is its HRESULT.
pub trait Port {
    fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32>;
}

impl Port for PawnIo {
    fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
        self.execute(name, input, out)
    }
}

#[derive(Debug, PartialEq)]
pub enum ChipError {
    /// Another program has the chip.
    Busy,
    Failed(String),
    /// CR 0x28 could not be put back. Nothing may read the chip again in this run of the core.
    LeftUnlocked,
}

/// What `visit` did to the lock, as it happens.
pub enum LockStep {
    /// About to write: from here on CR 0x28 must be put back.
    Opening {
        before: u8,
    },
    Opened {
        now: u16,
    },
    Closed {
        back: Option<u16>,
        ok: bool,
    },
}

impl<P: Port + ?Sized> Port for &mut P {
    fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
        (**self).call(name, input, out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub channel: u8,
    pub rpm: Option<u32>,
    pub duty_pct: Option<u8>,
    pub mode: Option<FanMode>,
    /// Tachometer high and low, duty, mode, as read.
    pub raw: [u8; 4],
}

/// The configuration registers `open` saw, kept also when it refuses the chip.
#[derive(Default, Debug, PartialEq)]
pub struct Config {
    pub id: Option<u16>,
    /// Monitor device, register 0x30: bit 0 is enabled.
    pub enable: Option<u16>,
    /// CR 0x28: bit 4 is the I/O space lock.
    pub lock: Option<u16>,
    pub base: Option<u16>,
    pub base_again: Option<u16>,
    /// CR 0x64 and its second read: LibreHardwareMonitor's other address for this chip.
    /// Recorded only; the module opens no ports for it.
    pub base_alt: Option<u16>,
    pub base_alt_again: Option<u16>,
}

/// Everything SysVane can write. Nothing here reaches a fan setting.
#[derive(Clone, Copy)]
enum Write {
    EnterConfig,
    ExitConfig,
    SelectMonitor,
    Index(u8),
    /// The data port is only ever written right after the index port is set to the bank register.
    Bank(u8),
    /// CR 0x28 with the I/O space lock bit cleared and every other bit as it was.
    Unlock(Locked),
    /// CR 0x28 exactly as it was.
    Relock(Locked),
}

fn call<P: Port>(
    port: &mut P,
    name: &CStr,
    input: &[u64],
    out: &mut [u64],
) -> Result<(), ChipError> {
    port.call(name, input, out).map_err(|status| {
        ChipError::Failed(format!(
            "{}: HRESULT {status:#010X}",
            name.to_string_lossy()
        ))
    })
}

fn write<P: Port>(port: &mut P, what: Write) -> Result<(), ChipError> {
    let mut out = |name, input: [u64; 2]| call(port, name, &input, &mut []);
    match what {
        Write::EnterConfig => {
            out(PIO_OUT, [CONFIG_PORT, 0x87])?;
            out(PIO_OUT, [CONFIG_PORT, 0x87])
        }
        Write::ExitConfig => out(PIO_OUT, [CONFIG_PORT, 0xAA]),
        Write::SelectMonitor => out(CONFIG_OUT, [0x07, HWM_DEVICE]),
        Write::Index(index) => out(PIO_OUT, [INDEX_PORT, index.into()]),
        Write::Bank(bank) => {
            out(PIO_OUT, [INDEX_PORT, BANK_SELECT.into()])?;
            out(PIO_OUT, [DATA_PORT, bank.into()])
        }
        Write::Unlock(Locked(was)) => out(CONFIG_OUT, [LOCK_REGISTER, (was & !IO_LOCK).into()]),
        Write::Relock(Locked(was)) => out(CONFIG_OUT, [LOCK_REGISTER, was.into()]),
    }
}

fn read<P: Port>(port: &mut P, name: &CStr, arg: u64) -> Result<u16, ChipError> {
    let mut out = [0];
    call(port, name, &[arg], &mut out)?;
    Ok(out[0] as u16)
}

/// The monitor, found and left as it was.
pub struct Lpc<P> {
    port: P,
}

impl<P: Port> Lpc<P> {
    /// Checks the chip is the one this board has, unlocked, enabled and where expected. Every
    /// configuration value is read into `seen` before any of them is judged. `find` also has the
    /// module learn the monitor's ports, which it keeps until the slot is selected again.
    #[cfg(test)]
    fn open(port: P, quiet: fn() -> bool, seen: &mut Config) -> Result<Self, ChipError> {
        Self::open_with(port, quiet, true, seen, |_, _| {
            Err(ChipError::Failed(
                "The fan chip's monitor is locked".to_owned(),
            ))
        })
    }

    /// `locked` is asked what to do with a locked monitor: in configuration mode, after every other
    /// check has passed, with CR 0x28 as read.
    fn open_with(
        mut port: P,
        quiet: fn() -> bool,
        find: bool,
        seen: &mut Config,
        locked: impl FnOnce(&mut P, u8) -> Result<(), ChipError>,
    ) -> Result<Self, ChipError> {
        if !quiet() {
            return Err(ChipError::Busy);
        }
        if find {
            call(&mut port, SELECT_SLOT, &[0], &mut [])?;
        }
        let checked = write(&mut port, Write::EnterConfig)
            .and_then(|()| Self::check(&mut port, find, seen, locked));
        // Leave configuration mode whatever happened, also after a half-sent entry.
        let left = write(&mut port, Write::ExitConfig);
        checked?;
        left?;
        Ok(Self { port })
    }

    fn check(
        port: &mut P,
        find: bool,
        seen: &mut Config,
        locked: impl FnOnce(&mut P, u8) -> Result<(), ChipError>,
    ) -> Result<(), ChipError> {
        let fail = |why: String| Err(ChipError::Failed(why));
        let id = read(port, CONFIG_IN_WORD, 0x20)?;
        seen.id = Some(id);
        write(port, Write::SelectMonitor)?;
        let enable = read(port, CONFIG_IN, 0x30)?;
        seen.enable = Some(enable);
        let lock = read(port, CONFIG_IN, LOCK_REGISTER)?;
        seen.lock = Some(lock);
        let base = read(port, CONFIG_IN_WORD, 0x60)?;
        seen.base = Some(base);
        let again = read(port, CONFIG_IN_WORD, 0x60)?;
        seen.base_again = Some(again);
        seen.base_alt = Some(read(port, CONFIG_IN_WORD, 0x64)?);
        seen.base_alt_again = Some(read(port, CONFIG_IN_WORD, 0x64)?);
        if id == 0xFFFF {
            return fail(
                "The fan chip answers 0xFFFF: the wrong configuration slot, or configuration mode \
                 was closed"
                    .to_owned(),
            );
        }
        if id != CHIP_NCT6701D {
            return fail(format!("Unknown fan chip {id:#06x}"));
        }
        if enable & 1 == 0 {
            return fail("The fan chip's monitor is switched off".to_owned());
        }
        if base != HWM_BASE || again != base {
            return fail(format!(
                "The fan chip's monitor is at {base:#06x}, not {HWM_BASE:#06x}"
            ));
        }
        if lock as u8 & IO_LOCK != 0 {
            locked(port, lock as u8)?;
        }
        // Lets the module reach the monitor's ports.
        if find {
            call(port, FIND_BARS, &[], &mut [])
        } else {
            Ok(())
        }
    }

    /// The index port and the bank as they are now; the index is put back.
    pub fn position(&mut self) -> Result<(u8, u8), ChipError> {
        let index = read(&mut self.port, PIO_IN, INDEX_PORT)? as u8;
        write(&mut self.port, Write::Index(BANK_SELECT))?;
        let bank = read(&mut self.port, PIO_IN, DATA_PORT)? as u8;
        write(&mut self.port, Write::Index(index))?;
        Ok((index, bank))
    }

    fn register(&mut self, address: u16) -> Result<u8, ChipError> {
        let [bank, index] = address.to_be_bytes();
        write(&mut self.port, Write::Bank(bank))?;
        write(&mut self.port, Write::Index(index))?;
        Ok(read(&mut self.port, PIO_IN, DATA_PORT)? as u8)
    }

    /// Reads every header, then puts the index and bank back as they were found. `quiet` is asked
    /// before each register; once it says no, nothing more is touched.
    pub fn read(&mut self, quiet: fn() -> bool) -> Result<Vec<Sample>, ChipError> {
        self.read_table(quiet, &FANS)
    }

    fn read_table(
        &mut self,
        quiet: fn() -> bool,
        table: &[(u8, u16, u16, u16)],
    ) -> Result<Vec<Sample>, ChipError> {
        if !quiet() {
            return Err(ChipError::Busy);
        }
        let (index, bank) = self.position()?;
        let samples = self.samples(quiet, table);
        if samples != Err(ChipError::Busy) && quiet() {
            write(&mut self.port, Write::Bank(bank))?;
            write(&mut self.port, Write::Index(index))?;
        }
        samples
    }

    fn samples(
        &mut self,
        quiet: fn() -> bool,
        table: &[(u8, u16, u16, u16)],
    ) -> Result<Vec<Sample>, ChipError> {
        let mut get = |address| {
            if quiet() {
                self.register(address)
            } else {
                Err(ChipError::Busy)
            }
        };
        table
            .iter()
            .map(|&(channel, tach, duty, mode)| {
                let raw = [get(tach)?, get(tach + 1)?, get(duty)?, get(mode)?];
                Ok(decode(channel, raw))
            })
            .collect()
    }
}

/// One visit to the chip: check it, open the lock if `unlock` allows and it is set, run `body`, and
/// put CR 0x28 back. Whatever way this ends, an unwinding panic included, a monitor opened here is
/// locked again. Only a killed process or a driver call that never returns skips that.
///
/// `found` says the module already knows the monitor's ports; it is set once it does.
#[allow(clippy::too_many_arguments)]
fn visit<P: Port + ?Sized, T>(
    port: &mut P,
    quiet: fn() -> bool,
    unlock: bool,
    found: &mut bool,
    seen: &mut Config,
    on: &mut dyn FnMut(LockStep),
    body: impl FnOnce(&mut Lpc<&mut P>, &Config) -> Result<T, ChipError>,
) -> Result<T, ChipError> {
    let mut opened_by_us = None;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let opened = Lpc::open_with(&mut *port, quiet, !*found, seen, |port, value| {
            let refused = |why: String| Err(ChipError::Failed(why));
            let Some(was) = Locked::new(value).filter(|_| unlock) else {
                return refused("The fan chip's monitor is locked".to_owned());
            };
            // This value is what gets written back, so one bad read of it must not be believed.
            let again = read(port, CONFIG_IN, LOCK_REGISTER)?;
            if value == 0xFF || again != u16::from(value) {
                return refused(format!(
                    "CR 0x28 read {value:#04x} then {again:#04x}: not written"
                ));
            }
            if !quiet() {
                return Err(ChipError::Busy);
            }
            // Noted before the write: from here on the register must be put back.
            opened_by_us = Some(was);
            on(LockStep::Opening { before: value });
            write(port, Write::Unlock(was))?;
            let now = read(port, CONFIG_IN, LOCK_REGISTER)?;
            on(LockStep::Opened { now });
            if now != u16::from(value & !IO_LOCK) {
                return refused("The fan chip's monitor did not unlock".to_owned());
            }
            Ok(())
        });
        let mut lpc = opened?;
        *found = true;
        body(&mut lpc, seen)
    }));
    let mut left_open = false;
    if let Some(was) = opened_by_us {
        let back = relock(port, was);
        left_open = back != Some(was.0.into());
        on(LockStep::Closed {
            back,
            ok: !left_open,
        });
    }
    if left_open {
        return Err(ChipError::LeftUnlocked);
    }
    outcome.unwrap_or_else(|panic| resume_unwind(panic))
}

/// Puts CR 0x28 back and reads it, up to three times. It does not ask `quiet`: leaving the chip as
/// found comes first. Returns the last value read.
fn relock<P: Port + ?Sized>(mut port: &mut P, was: Locked) -> Option<u16> {
    let mut back = None;
    for _ in 0..3 {
        let done = write(&mut port, Write::EnterConfig)
            .and_then(|()| write(&mut port, Write::Relock(was)))
            .and_then(|()| read(&mut port, CONFIG_IN, LOCK_REGISTER));
        let left = write(&mut port, Write::ExitConfig);
        back = done.ok();
        if back == Some(was.0.into()) && left.is_ok() {
            break;
        }
    }
    back
}

fn decode(channel: u8, raw: [u8; 4]) -> Sample {
    let [high, low, duty, mode] = raw;
    // All zeros or all ones is a read that reached nothing, not a manual fan at 0%.
    let blank = raw == [0; 4] || raw == [0xFF; 4];
    let rpm = if blank { None } else { rpm(high, low) };
    // As Linux `nct6775`: 0 is manual, 1..=4 are the chip's automatic modes.
    let mode = match mode >> 4 {
        _ if blank => None,
        0 => Some(FanMode::Manual),
        1..=4 => Some(FanMode::Bios),
        _ => None,
    };
    Sample {
        channel,
        rpm,
        // A header whose other registers are unreadable has no duty either.
        duty_pct: (rpm.is_some() || mode.is_some())
            .then(|| ((u32::from(duty) * 100 + 127) / 255) as u8),
        mode,
        raw,
    }
}

/// An error when not one header could be read.
fn answered(samples: Vec<Sample>) -> Result<Vec<Sample>, ChipError> {
    if samples
        .iter()
        .all(|s| s.rpm.is_none() && s.duty_pct.is_none() && s.mode.is_none())
    {
        Err(ChipError::Failed(
            "The fan chip does not answer: speeds are not read".to_owned(),
        ))
    } else {
        Ok(samples)
    }
}

fn rpm(high: u8, low: u8) -> Option<u32> {
    // The low byte holds five bits; anything above them is a bad read, not a stopped fan.
    if low & 0xE0 != 0 {
        return None;
    }
    match u32::from(high) << 5 | u32::from(low) {
        0x1FFF.. => Some(0),
        // Too fast to be a fan.
        count if count < 1_350_000 / MAX_RPM => None,
        count => Some(1_350_000 / count),
    }
}

/// `module`, only if it is byte for byte the released one.
fn verified(module: &[u8]) -> Option<&[u8]> {
    let mut hash = [0u8; 32];
    // SAFETY: both buffers live for the call and are passed with their lengths.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            module.as_ptr(),
            module.len() as u32,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    let expected = MODULE_SHA256.map(u128::to_be_bytes).concat();
    (status >= 0 && hash[..] == expected[..]).then_some(module)
}

/// The ISA bus lock that HWiNFO, LibreHardwareMonitor and others share. ASUS's software is not known
/// to take it.
struct IsaLock(HANDLE);

const ISA_LOCK: &str = "Global\\Access_ISABUS.HTP.Method";

impl IsaLock {
    fn take(name: &str, wait_ms: u32) -> Option<Self> {
        let name = wide(name);
        // SAFETY: NUL-terminated name; the handle is closed here or by `drop`.
        unsafe {
            let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if mutex.is_null() {
                return None;
            }
            if matches!(
                WaitForSingleObject(mutex, wait_ms),
                WAIT_OBJECT_0 | WAIT_ABANDONED
            ) {
                Some(Self(mutex))
            } else {
                CloseHandle(mutex);
                None
            }
        }
    }
}

impl Drop for IsaLock {
    fn drop(&mut self) {
        // SAFETY: this thread holds the mutex that `take` opened.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// The released module, loaded into PawnIO; the error names the step that failed.
fn load() -> Result<PawnIo, String> {
    let module = verified(MODULE).ok_or("module hash: LpcIO.bin is not the released file")?;
    PawnIo::open(module)
}

/// The real chip: one visit per call, under the ISA lock.
pub fn hardware() -> impl FnMut(fn() -> bool) -> Result<Vec<Sample>, ChipError> {
    let mut port: Option<PawnIo> = None;
    let mut found = false;
    move |quiet| {
        let _lock = IsaLock::take(ISA_LOCK, 200)
            .ok_or_else(|| ChipError::Failed("Another program is using the fan chip".to_owned()))?;
        if port.is_none() {
            port = Some(
                load()
                    .map_err(|why| {
                        format!(
                            "Fan speeds need PawnIO, which is not installed or did not load ({why})"
                        )
                    })
                    .map_err(ChipError::Failed)?,
            );
            found = false;
        }
        let Some(port) = port.as_mut() else {
            return Err(ChipError::Busy);
        };
        read_once(port, quiet, &mut found)
    }
}

/// What the driver does each time: every header, with the lock put back before it returns.
fn read_once<P: Port>(
    port: &mut P,
    quiet: fn() -> bool,
    found: &mut bool,
) -> Result<Vec<Sample>, ChipError> {
    let mut seen = Config::default();
    visit(
        port,
        quiet,
        true,
        found,
        &mut seen,
        &mut |_| {},
        |lpc, _| lpc.read(quiet),
    )
    .and_then(answered)
}

#[cfg(test)]
mod probe;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    /// A Super I/O as the module shows it, recording every write.
    pub(super) struct Fake {
        pub(super) config: HashMap<u64, u16>,
        pub(super) hwm: HashMap<u16, u8>,
        /// A value of CR 0x28 the chip does not take.
        pub(super) refuses: Option<u16>,
        index: u8,
        bank: u8,
        pub(super) in_config: bool,
        /// Writes of the data port that did not select a bank: a fan setting changed.
        pub(super) forbidden: Vec<(u16, u64)>,
        pub(super) config_writes: Vec<(u64, u64)>,
        port_writes: Vec<(u64, u64)>,
        pub(super) calls: u32,
    }

    impl Default for Fake {
        fn default() -> Self {
            let mut hwm = HashMap::new();
            for (_, tach, duty, mode) in FANS {
                // 1350 counts = 1000 RPM.
                hwm.insert(tach, (1350 >> 5) as u8);
                hwm.insert(tach + 1, (1350u32 & 0x1F) as u8);
                hwm.insert(duty, 128);
                hwm.insert(mode, 0x40);
            }
            Self {
                config: HashMap::from([
                    (0x20, CHIP_NCT6701D),
                    (0x30, 1),
                    (0x28, 0),
                    (0x60, 0x290),
                    (0x64, 0),
                ]),
                hwm,
                refuses: None,
                index: 0x21,
                bank: 7,
                in_config: false,
                forbidden: Vec::new(),
                config_writes: Vec::new(),
                port_writes: Vec::new(),
                calls: 0,
            }
        }
    }

    impl Port for Fake {
        fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
            self.calls += 1;
            match (name, input) {
                (n, [0]) if n == SELECT_SLOT => {}
                (n, []) if n == FIND_BARS => assert!(self.in_config),
                (n, &[register]) if n == CONFIG_IN || n == CONFIG_IN_WORD => {
                    assert!(self.in_config);
                    out[0] = self.config[&register].into();
                }
                (n, &[register, value]) if n == CONFIG_OUT => {
                    assert!(self.in_config);
                    self.config_writes.push((register, value));
                    if register == LOCK_REGISTER && self.refuses != Some(value as u16) {
                        self.config.insert(register, value as u16);
                    }
                }
                (n, &[port]) if n == PIO_IN => {
                    out[0] = match port {
                        INDEX_PORT => self.index.into(),
                        DATA_PORT if self.index == BANK_SELECT => self.bank.into(),
                        // A locked monitor answers nothing.
                        DATA_PORT if self.config[&LOCK_REGISTER] as u8 & IO_LOCK != 0 => 0xFF,
                        DATA_PORT => {
                            let address = u16::from_be_bytes([self.bank, self.index]);
                            self.hwm[&address].into()
                        }
                        other => panic!("read of port {other:#x}"),
                    }
                }
                (n, &[port, value]) if n == PIO_OUT => {
                    self.port_writes.push((port, value));
                    match port {
                        CONFIG_PORT => self.in_config = value == 0x87,
                        INDEX_PORT => self.index = value as u8,
                        DATA_PORT if self.index == BANK_SELECT => self.bank = value as u8,
                        _ => self.forbidden.push((u16::from(self.index), value)),
                    }
                }
                other => panic!("unexpected call {other:?}"),
            }
            Ok(())
        }
    }

    pub(super) fn free() -> bool {
        true
    }

    thread_local! {
        pub(super) static FREE_FOR: Cell<u32> = const { Cell::new(0) };
    }

    pub(super) fn counted() -> bool {
        FREE_FOR.with(|left| {
            let free = left.get() > 0;
            left.set(left.get().saturating_sub(1));
            free
        })
    }

    #[test]
    fn a_read_writes_only_the_allowed_things_and_restores_the_chip() {
        let before = Fake::default().hwm;
        let mut lpc = Lpc::open(Fake::default(), free, &mut Config::default()).unwrap();
        let samples = lpc.read(free).unwrap();
        assert_eq!(samples.len(), 5);
        assert_eq!(
            samples[1],
            Sample {
                channel: 1,
                rpm: Some(1000),
                duty_pct: Some(50),
                mode: Some(FanMode::Bios),
                raw: [42, 6, 128, 0x40],
            }
        );
        let fake = lpc.port;
        assert_eq!(fake.forbidden, []);
        assert_eq!(fake.hwm, before);
        assert_eq!(
            fake.config_writes,
            [(0x07, HWM_DEVICE)],
            "only the device select"
        );
        assert_eq!((fake.index, fake.bank, fake.in_config), (0x21, 7, false));
        assert!(fake.port_writes.iter().all(|&(port, value)| match port {
            CONFIG_PORT => value == 0x87 || value == 0xAA,
            INDEX_PORT | DATA_PORT => true,
            _ => false,
        }));
    }

    #[test]
    fn a_chip_that_is_not_as_expected_is_left_alone() {
        for (register, value, why) in [
            (0x20, 0xC803, "Unknown fan chip"),
            (0x30, 0, "switched off"),
            (0x28, u16::from(IO_LOCK), "locked"),
            (0x60, 0x2A0, "not 0x0290"),
            (0x20, 0xFFFF, "wrong configuration slot"),
        ] {
            let mut fake = Fake::default();
            fake.config.insert(register, value);
            let mut seen = Config::default();
            match Lpc::open(fake, free, &mut seen) {
                Err(ChipError::Failed(said)) => assert!(said.contains(why), "{said}"),
                _ => panic!("{why}"),
            }
            assert!(
                [
                    seen.id,
                    seen.enable,
                    seen.lock,
                    seen.base,
                    seen.base_again,
                    seen.base_alt,
                    seen.base_alt_again
                ]
                .iter()
                .all(Option::is_some),
                "every value is kept: {seen:?}"
            );
        }
    }

    #[test]
    fn a_service_that_starts_mid_read_gets_no_further_access() {
        let mut lpc = Lpc::open(Fake::default(), free, &mut Config::default()).unwrap();
        FREE_FOR.set(3);
        assert_eq!(lpc.read(counted), Err(ChipError::Busy));
        // Saved state (3 calls) and two registers (4 calls each); no restore.
        let after_open = lpc.port.calls;
        FREE_FOR.set(0);
        assert_eq!(lpc.read(counted), Err(ChipError::Busy));
        assert_eq!(lpc.port.calls, after_open);
        assert!(Lpc::open(Fake::default(), counted, &mut Config::default()).is_err());
    }

    #[test]
    fn all_zeros_or_all_ones_is_unreadable_not_a_manual_fan() {
        for byte in [0, 0xFF] {
            let s = decode(1, [byte; 4]);
            assert_eq!((s.rpm, s.duty_pct, s.mode), (None, None, None));
        }
        let manual = decode(1, [42, 6, 128, 0x00]);
        assert_eq!(
            (manual.rpm, manual.duty_pct, manual.mode),
            (Some(1000), Some(50), Some(FanMode::Manual))
        );
    }

    #[test]
    fn a_chip_that_answers_nothing_gives_one_clear_reason() {
        for byte in [0, 0xFF] {
            let mut fake = Fake::default();
            fake.hwm.values_mut().for_each(|v| *v = byte);
            let mut lpc = Lpc::open(fake, free, &mut Config::default()).unwrap();
            match lpc.read(free).and_then(answered) {
                Err(ChipError::Failed(why)) => assert!(why.contains("does not answer")),
                other => panic!("{other:?}"),
            }
        }
        // One header answering is enough to keep the readings.
        assert!(answered(vec![decode(0, [0; 4]), decode(1, [42, 6, 128, 0x40])]).is_ok());
    }

    /// Refuses the second entry byte and records every port write.
    struct Refusing<'a>(&'a mut Vec<u64>);

    impl Port for Refusing<'_> {
        fn call(&mut self, name: &CStr, input: &[u64], _: &mut [u64]) -> Result<(), i32> {
            if name == PIO_OUT {
                self.0.push(input[1]);
                if self.0.len() == 2 {
                    return Err(0x8007_0005_u32 as i32);
                }
            }
            Ok(())
        }
    }

    #[test]
    fn a_failed_entry_still_leaves_configuration_mode_and_names_the_step() {
        let mut writes = Vec::new();
        let opened = Lpc::open(Refusing(&mut writes), free, &mut Config::default());
        match opened {
            Err(ChipError::Failed(why)) => {
                assert_eq!(why, "ioctl_pio_outb: HRESULT 0x80070005")
            }
            _ => panic!("opened"),
        }
        assert_eq!(writes, [0x87, 0x87, 0xAA]);
    }

    #[test]
    fn the_driver_opens_reads_and_locks_again_on_every_visit() {
        let mut fake = Fake::default();
        fake.config.insert(LOCK_REGISTER, 0x13);
        let mut found = false;
        for _ in 0..2 {
            assert_eq!(read_once(&mut fake, free, &mut found).unwrap().len(), 5);
            assert_eq!(fake.config[&LOCK_REGISTER], 0x13);
            assert!(!fake.in_config && found);
        }
        assert_eq!(fake.forbidden, []);
        assert!(fake.config_writes.iter().all(|&(register, value)| matches!(
            (register, value),
            (0x07, HWM_DEVICE) | (LOCK_REGISTER, 0x03 | 0x13)
        )));
    }

    #[test]
    fn a_visit_that_may_not_touch_the_chip_calls_nothing() {
        let mut fake = Fake::default();
        assert_eq!(
            read_once(&mut fake, || false, &mut false),
            Err(ChipError::Busy)
        );
        assert_eq!(fake.calls, 0);
    }

    #[test]
    fn a_lease_that_runs_out_mid_read_stops_it_and_locks_again() {
        for allowed in 0..20 {
            let mut fake = Fake::default();
            fake.config.insert(LOCK_REGISTER, 0x13);
            FREE_FOR.set(allowed);
            assert_eq!(
                read_once(&mut fake, counted, &mut false),
                Err(ChipError::Busy),
                "{allowed}"
            );
            assert_eq!(fake.config[&LOCK_REGISTER], 0x13, "{allowed}");
            assert!(!fake.in_config);
        }
    }

    #[test]
    fn a_lock_that_cannot_be_put_back_is_its_own_error() {
        let mut fake = Fake::default();
        fake.config.insert(LOCK_REGISTER, 0x13);
        fake.refuses = Some(0x13);
        assert_eq!(
            read_once(&mut fake, free, &mut false),
            Err(ChipError::LeftUnlocked)
        );
    }

    #[test]
    fn bad_tachometer_bytes_are_not_a_speed() {
        assert_eq!(rpm(0xFF, 0x1F), Some(0), "stopped");
        assert_eq!(rpm(0xFF, 0xFF), None);
        assert_eq!(rpm(0, 1), None);
    }

    #[test]
    fn only_the_released_module_is_loaded() {
        assert!(verified(MODULE).is_some());
        let mut other = MODULE.to_vec();
        other[100] ^= 1;
        assert!(verified(&other).is_none());
    }
}
