//! A snapshot as plain text. A reading the core could not take shows as `n/a`, never as 0.

use serde_json::Value;
use std::fmt::{Display, Write};
use sysvane_wire::{Device, DeviceId, DeviceStatus, Snapshot};

const TOP_PROCESSES: usize = 5;
const TOP_MODES: usize = 6;

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / f64::from(1 << 30))
}

fn rate(bytes: u64) -> String {
    format!("{:.2} MiB/s", bytes as f64 / f64::from(1 << 20))
}

fn or_na<T: Display>(value: Option<T>, unit: &str) -> String {
    value.map_or_else(|| "n/a".into(), |v| format!("{v:.0}{unit}"))
}

/// The wire name of an id, enum or value: `lcd`, `monitor:0`, `vcp:98`, `60`, `true`.
pub fn wire(value: impl serde::Serialize) -> String {
    fn plain(value: &Value) -> String {
        match value {
            Value::String(s) => s.clone(),
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| format!("{k}:{}", plain(v)))
                .collect::<Vec<_>>()
                .join(","),
            other => other.to_string(),
        }
    }
    serde_json::to_value(value).map_or_else(|e| e.to_string(), |v| plain(&v))
}

pub fn text(s: &Snapshot) -> String {
    let mut out = String::new();
    // Writing to a `String` cannot fail.
    let _ = write(&mut out, s);
    out
}

fn write(o: &mut String, s: &Snapshot) -> std::fmt::Result {
    let h = &s.host;
    writeln!(
        o,
        "CORE       {} (protocol {}), {}, PawnIO {}",
        h.core_version,
        s.protocol,
        if h.admin {
            "administrator"
        } else {
            "not administrator"
        },
        if h.pawnio { "ok" } else { "missing" },
    )?;
    if let Some(why) = &h.data_dir_error {
        writeln!(o, "  ! data folder: {why}")?;
    }
    if let Some(dir) = &h.quarantined_data_dir {
        writeln!(o, "  ! old data folder moved to {dir}")?;
    }
    writeln!(
        o,
        "CPU        {}  {:.0}%  {}",
        s.cpu.name,
        s.cpu.usage,
        or_na(s.cpu.mhz, " MHz")
    )?;
    writeln!(o, "MEMORY     {} of {}", gib(s.mem.used), gib(s.mem.total))?;
    if s.temps.is_empty() {
        writeln!(o, "TEMP       n/a")?;
    }
    for t in &s.temps {
        writeln!(o, "TEMP       {}  {:.1} °C", t.label, t.celsius)?;
    }
    if s.gpus.is_empty() {
        writeln!(o, "GPU        n/a")?;
    }
    for g in &s.gpus {
        writeln!(
            o,
            "GPU        {}  {}%  {}  {}  {} of {}",
            g.name,
            g.util,
            or_na(g.temp_c, " °C"),
            or_na(g.power_w, " W"),
            gib(g.mem_used),
            gib(g.mem_total),
        )?;
    }
    for d in &s.disks {
        writeln!(
            o,
            "DISK       {}  {} of {}  read {}  write {}  active {}",
            d.mount,
            gib(d.used),
            gib(d.total),
            rate(d.read_bps),
            rate(d.write_bps),
            or_na(d.active_pct, "%"),
        )?;
    }
    for n in &s.nets {
        writeln!(
            o,
            "NET        {}  receive {}  send {}",
            n.name,
            rate(n.rx_bps),
            rate(n.tx_bps)
        )?;
    }
    for p in s.processes.iter().take(TOP_PROCESSES) {
        writeln!(
            o,
            "PROCESS    {:>6}  {:>5.1}%  {}  {}",
            p.pid,
            p.cpu,
            gib(p.mem),
            p.name
        )?;
    }
    for b in &s.batteries {
        let charging = match b.charging {
            Some(true) => "charging",
            Some(false) => "not charging",
            None => "charging n/a",
        };
        writeln!(
            o,
            "BATTERY    {}  {}  {}  {charging}",
            b.name,
            or_na(b.percent, "%"),
            wire(b.status),
        )?;
    }
    for d in &s.devices {
        device(o, d)?;
    }
    Ok(())
}

fn device(o: &mut String, d: &Device) -> std::fmt::Result {
    writeln!(
        o,
        "\nDEVICE     {}  {}  {}, {}{}",
        wire(&d.id),
        d.name,
        wire(d.status),
        wire(d.connection),
        if d.busy { ", busy" } else { "" },
    )?;
    if let Some(why) = &d.error {
        writeln!(o, "  ! {why}")?;
    } else if d.status == DeviceStatus::Failed {
        writeln!(o, "  ! failed without a reason")?;
    }
    for c in &d.controls {
        writeln!(o, "  {} = {}", wire(&c.id), wire(&c.value))?;
    }
    for x in &d.extras {
        let id = x.key.as_ref().map_or_else(
            || format!("vcp:{}", x.code),
            |k| format!("setting:{}", wire(k)),
        );
        let access = if x.read_only { ", read-only" } else { "" };
        writeln!(o, "  {id} is {} ({}{access})", x.label, wire(x.kind))?;
    }
    if !d.profiles.is_empty() {
        writeln!(o, "  profiles: {}", d.profiles.join(", "))?;
    }
    if d.id == DeviceId::Rgb {
        // The RGB module reports the software holding the lights in `modes`.
        if !d.modes.is_empty() {
            writeln!(o, "  held by: {}", d.modes.join(", "))?;
        }
    } else if let Some(more) = d.modes.len().checked_sub(TOP_MODES).filter(|n| *n > 0) {
        let top = d.modes[..TOP_MODES].join(", ");
        writeln!(o, "  modes: {top} and {more} more (--json lists all)")?;
    } else if !d.modes.is_empty() {
        writeln!(o, "  modes: {}", d.modes.join(", "))?;
    }
    for r in &d.rgb_devices {
        writeln!(
            o,
            "  light {}: {}  {} {} {}%  (modes: {})",
            r.index,
            r.name,
            r.mode,
            r.color,
            r.brightness,
            r.modes.join(", ")
        )?;
    }
    for f in &d.fans {
        writeln!(
            o,
            "  fan {}: {}  {}  {}",
            f.id,
            f.name,
            or_na(f.rpm, " RPM"),
            or_na(f.duty_pct, "%")
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysvane_wire::{ControlId, StableId};

    #[test]
    fn ids_read_as_name_and_number() {
        assert_eq!(wire(DeviceId::Lcd), "lcd");
        assert_eq!(wire(DeviceId::Monitor(0)), "monitor:0");
        assert_eq!(
            wire(DeviceId::Id(StableId::new("hid:0b05:1ace"))),
            "id:hid:0b05:1ace"
        );
        assert_eq!(wire(ControlId::Vcp(98)), "vcp:98");
    }

    #[test]
    fn every_device_shows_and_a_missing_reading_is_not_zero() {
        let mut s = sysvane_wire::sample();
        s.temps.clear();
        s.gpus.truncate(1);
        s.gpus[0].temp_c = None;
        s.devices[0].error = Some("it broke".into());
        let text = text(&s);
        for d in &s.devices {
            assert!(text.contains(&wire(&d.id)), "{:?}", d.id);
        }
        assert!(text.contains("TEMP       n/a"));
        assert!(text.contains("%  n/a"), "{text}");
        assert!(text.contains("! it broke"));
    }
}
