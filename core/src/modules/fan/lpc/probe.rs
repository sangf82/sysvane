//! One read of the real chip for `tools/fan-probe.ps1`, which pauses ASUS's service around it.
//! It runs only in a test build, and only when that script names an output file.
//!
//! The script sets `SYSVANE_PROBE_OUT` (the JSON file), `_STOP` (a file that means stop), `_PARENT`
//! (its process id) and `_SECONDS`. `SYSVANE_PROBE_FAKE` swaps in a fake chip and a service kept in a
//! file, for the script's self-test.

use super::tests::Fake;
use super::*;
use crate::modules::fan::asus::chip_is_free;
use serde_json::{Value, json};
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
    fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> bool {
        if name != PIO_IN {
            return self.0.call(name, input, out);
        }
        let log = |line: &str| {
            use std::io::Write as _;
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(beside_output("calls.log"));
            if let Ok(mut file) = file {
                let _ = file.write_all(format!("{line}\n").as_bytes());
            }
        };
        log("begin");
        std::thread::sleep(match self.1.as_str() {
            "hang" => Duration::from_secs(60),
            "slow" => Duration::from_millis(100),
            _ => Duration::ZERO,
        });
        log("end");
        self.0.call(name, input, out)
    }
}

fn port() -> Option<Box<dyn Port>> {
    match env("FAKE") {
        None => verified(MODULE)
            .and_then(PawnIo::open)
            .map(|p| Box::new(p) as Box<dyn Port>),
        Some(kind) => {
            let mut fake = Fake::default();
            for (_, tach, duty, mode) in EXTRA {
                fake.hwm
                    .extend([(tach, 0), (tach + 1, 0), (duty, 0), (mode, 0)]);
            }
            if kind == "locked" {
                fake.config.insert(0x28, IO_LOCK.into());
            }
            if kind == "zero" {
                fake.hwm.values_mut().for_each(|v| *v = 0);
            }
            Some(Box::new(Slow(fake, kind)))
        }
    }
}

impl Port for Box<dyn Port> {
    fn call(&mut self, name: &CStr, input: &[u64], out: &mut [u64]) -> bool {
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

fn run(report: &mut Value, save: &dyn Fn(&Value)) -> Result<(), ChipError> {
    let failed = |why: &str| ChipError::Failed(why.to_owned());
    let busy_lock = || failed("another program holds the ISA bus lock");
    let table: Vec<_> = FANS.into_iter().chain(EXTRA).collect();
    let mut seen = Config::default();
    let opened = {
        let _lock = IsaLock::take().ok_or_else(busy_lock)?;
        let port = port().ok_or_else(|| failed("PawnIO or LpcIO.bin did not load"))?;
        Lpc::open(port, quiet, &mut seen)
    };
    report["config"] = json!({
        "chipId": hex(seen.id),
        "monitorEnable": hex(seen.enable),
        "lockRegister": hex(seen.lock),
        "base": hex(seen.base),
        "baseAgain": hex(seen.base_again),
    });
    save(report);
    let mut lpc = opened?;
    for pass in 1..=PASSES {
        let _lock = IsaLock::take().ok_or_else(busy_lock)?;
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
