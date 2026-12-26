//! One read of the real chip for `tools/fan-probe.ps1`, which pauses ASUS's service around it.
//! It runs only in a test build, and only when that script names an output file.
//!
//! The script sets `SYSVANE_PROBE_OUT` (the JSON file), `_STOP` (a file that means stop), `_PARENT`
//! (its process id) and `_SECONDS`. `SYSVANE_PROBE_FAKE` swaps in a fake chip and a service kept in a
//! file, for the script's self-test.
//!
//! With `SYSVANE_PROBE_UNLOCK` (the script's `-Unlock`) a locked monitor is unlocked for the read, as
//! Linux `nct6791_enable_io_mapping` and LibreHardwareMonitor `NuvotonDisableIOSpaceLock` do, and
//! CR 0x28 is put back on every way out. Those two leave it open; this board's ACPI `RHWM` restores it.

use super::tests::Fake;
use super::*;
use crate::modules::fan::asus::chip_is_free;
use serde_json::{Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};

const PASSES: usize = 3;
/// The driver's headers, then channels 4 and 5, which are recorded only.
const EXTRA: [(u8, u16, u16, u16); 2] = [(4, 0x4B8, 0x015, 0x902), (5, 0x4BA, 0x017, 0xA02)];

fn env(name: &str) -> Option<String> {
    std::env::var(format!("SYSVANE_PROBE_{name}")).ok()
}

fn beside_output(file: &str) -> PathBuf {
    PathBuf::from(env("OUT").unwrap_or_default()).with_file_name(file)
}

fn parent_alive() -> bool {
    static PARENT: OnceLock<usize> = OnceLock::new();
    let Some(id) = env("PARENT").and_then(|v| v.parse().ok()) else {
        return true;
    };
    // SAFETY: a process handle held until exit; a null one (parent gone) counts as not alive.
    let handle =
        *PARENT.get_or_init(|| unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, id) as usize });
    // SAFETY: waiting with no timeout on a handle this process owns.
    handle != 0 && unsafe { WaitForSingleObject(handle as HANDLE, 0) } != WAIT_OBJECT_0
}

/// Asked before the chip is opened and before every register.
fn quiet() -> bool {
    static END: OnceLock<Instant> = OnceLock::new();
    let seconds = env("SECONDS").and_then(|v| v.parse().ok()).unwrap_or(20);
    let end = *END.get_or_init(|| Instant::now() + Duration::from_secs(seconds));
    let free = if env("FAKE").is_some() {
        std::fs::read_to_string(beside_output("service.txt")).is_ok_and(|s| s.trim() == "Stopped")
    } else {
        chip_is_free()
    };
    free && Instant::now() < end
        && env("STOP").is_none_or(|f| !std::path::Path::new(&f).exists())
        && parent_alive()
}

/// The fake chip, logging each port read around a delay so the script can check the order.
struct Slow(Fake, String);

impl Port for Slow {
    fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
        // The script writes and reads the same file: a line lost to that would be a false FAIL.
        let log = |line: &str| {
            use std::io::Write as _;
            for _ in 0..200 {
                let written = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(beside_output("calls.log"))
                    .and_then(|mut file| file.write_all(format!("{line}\n").as_bytes()));
                if written.is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        if name != PIO_IN {
            if name == CONFIG_OUT
                && input[0] == LOCK_REGISTER
                && Locked::new(input[1] as u8).is_some()
            {
                log("relock");
            }
            return self.0.call(name, input, out);
        }
        log("begin");
        std::thread::sleep(match self.1.as_str() {
            "hang" | "hang-locked" => Duration::from_secs(60),
            "slow" | "slow-locked" => Duration::from_millis(100),
            _ => Duration::ZERO,
        });
        log("end");
        self.0.call(name, input, out)
    }
}

/// The real module, or a fake chip for the self-test. `attempt` is 1, or 2 for the retry.
fn port(attempt: u32) -> Result<Box<dyn Port>, String> {
    match env("FAKE") {
        None => load().map(|p| Box::new(p) as Box<dyn Port>),
        Some(kind) => {
            let mut fake = Fake::default();
            for (_, tach, duty, mode) in EXTRA {
                fake.hwm
                    .extend([(tach, 0), (tach + 1, 0), (duty, 0), (mode, 0)]);
            }
            if [
                "locked",
                "slow-locked",
                "hang-locked",
                "stuck-lock",
                "relock-fails",
            ]
            .contains(&kind.as_str())
            {
                // Bits besides the lock, which must come through unchanged.
                fake.config.insert(LOCK_REGISTER, 0x13);
            }
            fake.refuses = match kind.as_str() {
                "stuck-lock" => Some(0x03),
                "relock-fails" => Some(0x13),
                _ => None,
            };
            if kind == "zero" {
                fake.hwm.values_mut().for_each(|v| *v = 0);
            }
            if kind == "closed" || (kind == "closed-once" && attempt == 1) {
                fake.config.insert(0x20, 0xFFFF);
            }
            Ok(Box::new(Slow(fake, kind)))
        }
    }
}

impl Port for Box<dyn Port> {
    fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
        (**self).call(name, input, out)
    }
}

fn hex(v: Option<u16>) -> Value {
    v.map_or(Value::Null, |v| json!(format!("{v:#06x}")))
}

fn sample(s: &Sample) -> Value {
    json!({
        "channel": s.channel,
        "raw": { "tachHigh": s.raw[0], "tachLow": s.raw[1], "duty": s.raw[2], "mode": s.raw[3] },
        "rpm": s.rpm,
        "dutyPercent": s.duty_pct,
        "mode": s.mode.map(|m| format!("{m:?}")),
    })
}

fn position(p: (u8, u8)) -> Value {
    json!({ "index": p.0, "bank": p.1 })
}

/// The driver waits 200 ms; one read here is worth waiting longer for. The self-test's fake chip
/// takes a lock of its own, so that two self-tests do not fail each other.
fn lock() -> Result<IsaLock, ChipError> {
    let fake = env("FAKE").map(|_| {
        format!(
            "Local\\SysVane-probe-selftest-{}",
            env("PARENT").unwrap_or_default()
        )
    });
    IsaLock::take(fake.as_deref().unwrap_or(ISA_LOCK), 2000)
        .ok_or_else(|| ChipError::Failed("another program holds the ISA bus lock".to_owned()))
}

fn config(seen: &Config) -> Value {
    json!({
        "chipId": hex(seen.id),
        "monitorEnable": hex(seen.enable),
        "lockRegister": hex(seen.lock),
        "base": hex(seen.base),
        "baseAgain": hex(seen.base_again),
        "base0x64": hex(seen.base_alt),
        "base0x64Again": hex(seen.base_alt_again),
    })
}

impl<P: Port + ?Sized> Port for &mut P {
    fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
        (**self).call(name, input, out)
    }
}

type Save<'a> = &'a dyn Fn(&Value);

/// One look at the chip. Whatever way the read ends, a monitor that was unlocked here is locked
/// again before this returns. Only a killed process or a driver call that never returns skips that.
fn session(
    port: &mut dyn Port,
    quiet: fn() -> bool,
    unlock: bool,
    seen: &mut Config,
    report: &mut Value,
    save: Save,
) -> Result<(), ChipError> {
    let mut opened_by_us = None;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        passes(
            &mut *port,
            quiet,
            unlock,
            &mut opened_by_us,
            seen,
            report,
            save,
        )
    }));
    let mut left_open = false;
    if let Some(was) = opened_by_us {
        let back = relock(port, was);
        left_open = back != Some(was.0.into());
        report["unlock"]["afterRelock"] = hex(back);
        report["unlock"]["relocked"] = json!(!left_open);
        save(report);
    }
    let outcome = outcome.unwrap_or_else(|panic| resume_unwind(panic));
    if left_open {
        return Err(ChipError::Failed(
            "CR 0x28 was NOT locked again. Shut the PC down, then start it.".to_owned(),
        ));
    }
    outcome
}

/// Puts CR 0x28 back and reads it, up to three times. It does not ask `quiet`: leaving the chip as
/// found comes first. Returns the last value read.
fn relock(mut port: &mut dyn Port, was: Locked) -> Option<u16> {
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

fn passes(
    port: &mut dyn Port,
    quiet: fn() -> bool,
    unlock: bool,
    opened_by_us: &mut Option<Locked>,
    seen: &mut Config,
    report: &mut Value,
    save: Save,
) -> Result<(), ChipError> {
    let opened = Lpc::open_with(port, quiet, seen, |port, value| {
        let refused = |why: &str| Err(ChipError::Failed(why.to_owned()));
        let Some(was) = Locked::new(value).filter(|_| unlock) else {
            return refused("The fan chip's monitor is locked");
        };
        // This value is what gets written back, so one bad read of it must not be believed.
        let again = read(port, CONFIG_IN, LOCK_REGISTER)?;
        if value == 0xFF || again != u16::from(value) {
            return refused(&format!(
                "CR 0x28 read {value:#04x} then {again:#04x}: not written"
            ));
        }
        if !quiet() {
            return Err(ChipError::Busy);
        }
        // Noted, and saved, before the write: from here on the register must be put back.
        *opened_by_us = Some(was);
        report["unlock"] = json!({
            "before": hex(Some(value.into())),
            "afterUnlock": null,
            "afterRelock": null,
            "relocked": false,
        });
        save(report);
        write(port, Write::Unlock(was))?;
        let now = read(port, CONFIG_IN, LOCK_REGISTER)?;
        report["unlock"]["afterUnlock"] = hex(Some(now));
        if now != u16::from(value & !IO_LOCK) {
            return refused("The fan chip's monitor did not unlock");
        }
        Ok(())
    });
    report["config"] = config(seen);
    save(report);
    let mut lpc = opened?;
    let table: Vec<_> = FANS.into_iter().chain(EXTRA).collect();
    for pass in 1..=PASSES {
        if !quiet() {
            return Err(ChipError::Busy);
        }
        let before = lpc.position()?;
        let samples = lpc.read_table(quiet, &table)?;
        if !quiet() {
            return Err(ChipError::Busy);
        }
        let after = lpc.position()?;
        let entry = json!({
            "pass": pass,
            "before": position(before),
            "after": position(after),
            "headers": samples.iter().map(sample).collect::<Vec<_>>(),
        });
        if let Some(passes) = report["passes"].as_array_mut() {
            passes.push(entry);
        }
        save(report);
    }
    Ok(())
}

fn run(report: &mut Value, save: Save) -> Result<(), ChipError> {
    let unlock = env("UNLOCK").is_some();
    report["unlockRequested"] = json!(unlock);
    let mut attempt = 1;
    loop {
        let mut port = port(attempt).map_err(ChipError::Failed)?;
        let mut seen = Config::default();
        // Held from before the unlock until after the relock: three passes take well under a second.
        let held = lock()?;
        let outcome = session(&mut *port, quiet, unlock, &mut seen, report, save);
        drop(held);
        // All ones may be a moment with configuration mode closed under us: ask exactly once more.
        if attempt == 1 && seen.id == Some(0xFFFF) {
            report["firstAttempt"] = config(&seen);
            attempt = 2;
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        return outcome;
    }
}

#[test]
#[ignore = "reads the real fan chip; run it through tools/fan-probe.ps1"]
fn probe_chip() {
    let Some(out) = env("OUT") else {
        return;
    };
    let save = |report: &Value| {
        std::fs::write(&out, serde_json::to_vec_pretty(report).expect("serializes"))
            .expect("the output file is writable");
    };
    let mut report = json!({ "status": "started", "config": null, "passes": [] });
    save(&report);
    report["status"] = match run(&mut report, &save) {
        Ok(()) => json!("complete"),
        Err(ChipError::Busy) => json!("stopped: not allowed to go on (service, parent or time)"),
        Err(ChipError::Failed(why)) => json!(format!("failed: {why}")),
    };
    save(&report);
}

#[cfg(test)]
mod tests {
    use super::super::tests::{FREE_FOR, counted, free};
    use super::*;

    fn locked() -> Fake {
        let mut fake = Fake::default();
        fake.config.insert(LOCK_REGISTER, 0x13);
        for (_, tach, duty, mode) in EXTRA {
            fake.hwm
                .extend([(tach, 0), (tach + 1, 0), (duty, 0), (mode, 0)]);
        }
        fake
    }

    fn look(
        fake: &mut dyn Port,
        quiet: fn() -> bool,
        unlock: bool,
    ) -> (Result<(), ChipError>, Value) {
        let mut report = json!({ "passes": [] });
        let outcome = session(
            fake,
            quiet,
            unlock,
            &mut Config::default(),
            &mut report,
            &|_| {},
        );
        (outcome, report)
    }

    fn lock_writes(fake: &Fake) -> Vec<u64> {
        fake.config_writes
            .iter()
            .filter(|&&(register, _)| register == LOCK_REGISTER)
            .map(|&(_, value)| value)
            .collect()
    }

    #[test]
    fn a_locked_chip_is_unlocked_read_and_locked_again_keeping_the_other_bits() {
        let mut fake = locked();
        let (outcome, report) = look(&mut fake, free, true);
        assert_eq!(outcome, Ok(()));
        assert_eq!(lock_writes(&fake), [0x03, 0x13]);
        assert_eq!(fake.config[&LOCK_REGISTER], 0x13);
        assert_eq!(fake.forbidden, []);
        assert!(!fake.in_config);
        assert_eq!(report["passes"][0]["headers"][1]["rpm"], 1000);
        assert_eq!(
            report["unlock"],
            json!({
                "before": "0x0013",
                "afterUnlock": "0x0003",
                "afterRelock": "0x0013",
                "relocked": true,
            })
        );
    }

    #[test]
    fn without_the_flag_or_without_a_lock_the_register_is_not_written() {
        let mut fake = locked();
        let (outcome, report) = look(&mut fake, free, false);
        assert!(matches!(outcome, Err(ChipError::Failed(why)) if why.ends_with("is locked")));
        assert!(lock_writes(&fake).is_empty() && report["unlock"].is_null());
        assert!(!fake.in_config);

        let mut fake = locked();
        fake.config.insert(LOCK_REGISTER, 0x03);
        let (outcome, report) = look(&mut fake, free, true);
        assert_eq!(outcome, Ok(()));
        assert!(lock_writes(&fake).is_empty() && report["unlock"].is_null());
        assert!(!fake.in_config);
    }

    /// Fails every read of the monitor's data port after the first few.
    struct Breaks(Fake, u32);

    impl Port for Breaks {
        fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
            if name == PIO_IN {
                match self.1.checked_sub(1) {
                    Some(left) => self.1 = left,
                    None => return Err(-1),
                }
            }
            self.0.call(name, input, out)
        }
    }

    #[test]
    fn a_read_that_fails_or_is_stopped_midway_still_locks_again() {
        let mut broken = Breaks(locked(), 5);
        let (outcome, report) = look(&mut broken, free, true);
        assert!(matches!(outcome, Err(ChipError::Failed(_))));
        assert_eq!(report["unlock"]["relocked"], true);
        assert_eq!(broken.0.config[&LOCK_REGISTER], 0x13);
        assert!(!broken.0.in_config);

        // Stopped at each point in turn, from before the unlock to the last register.
        FREE_FOR.set(u32::MAX);
        look(&mut locked(), counted, true).0.unwrap();
        let asked = u32::MAX - FREE_FOR.get();
        for allowed in 0..=asked {
            let mut fake = locked();
            FREE_FOR.set(allowed);
            let (_, report) = look(&mut fake, counted, true);
            assert_eq!(fake.config[&LOCK_REGISTER], 0x13, "stopped after {allowed}");
            assert_ne!(report["unlock"]["relocked"], false);
            assert!(!fake.in_config, "stopped after {allowed}");
        }
    }

    /// Panics on one read of the monitor's data port, after the first few.
    struct Panics(Fake, u32);

    impl Port for Panics {
        fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
            if name == PIO_IN {
                self.1 = self.1.wrapping_sub(1);
                assert!(self.1 != 0, "the chip fake panics here");
            }
            self.0.call(name, input, out)
        }
    }

    #[test]
    fn a_panic_midway_still_locks_again() {
        let mut fake = Panics(locked(), 6);
        let caught = catch_unwind(AssertUnwindSafe(|| look(&mut fake, free, true).0));
        assert!(caught.is_err());
        assert_eq!(fake.0.config[&LOCK_REGISTER], 0x13);
        assert!(!fake.0.in_config);
    }

    /// Answers the first read of CR 0x28 wrongly.
    struct Misreads(Fake, Option<u16>);

    impl Port for Misreads {
        fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> Result<(), i32> {
            self.0.call(name, input, out)?;
            if name == CONFIG_IN
                && input[0] == LOCK_REGISTER
                && let Some(wrong) = self.1.take()
            {
                out[0] = wrong.into();
            }
            Ok(())
        }
    }

    #[test]
    fn one_bad_read_of_the_lock_register_is_never_written_back() {
        for wrong in [0xFF, 0x52] {
            let mut fake = Misreads(locked(), Some(wrong));
            let (outcome, report) = look(&mut fake, free, true);
            assert!(matches!(outcome, Err(ChipError::Failed(why)) if why.ends_with("not written")));
            assert!(lock_writes(&fake.0).is_empty() && report["unlock"].is_null());
            assert!(!fake.0.in_config);
        }
    }

    #[test]
    fn a_lock_that_does_not_open_stops_the_read() {
        let mut fake = locked();
        fake.refuses = Some(0x03);
        let (outcome, report) = look(&mut fake, free, true);
        assert!(matches!(outcome, Err(ChipError::Failed(why)) if why.ends_with("did not unlock")));
        assert_eq!(report["passes"], json!([]));
        assert_eq!(report["unlock"]["relocked"], true);
        assert!(!fake.in_config);
    }

    #[test]
    fn a_lock_that_cannot_be_put_back_is_an_error() {
        let mut fake = locked();
        fake.refuses = Some(0x13);
        let (outcome, report) = look(&mut fake, free, true);
        assert!(matches!(outcome, Err(ChipError::Failed(why)) if why.contains("NOT locked again")));
        assert_eq!(report["unlock"]["relocked"], false);
        assert_eq!(lock_writes(&fake), [0x03, 0x13, 0x13, 0x13]);
        assert!(!fake.in_config);
    }
}
