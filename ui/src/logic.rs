//! The least of `desktop/src/lib/{format,metrics,series}.ts` that Overview needs.
//! The `port/ui-logic` branch ports those files fully: replace this module with that crate.

use std::collections::{HashMap, VecDeque};
use sysvane_wire::{Snapshot, Temp, TempKind};

const KIB: f64 = 1024.;
const MIB: f64 = KIB * 1024.;
const GIB: f64 = MIB * 1024.;
const TIB: f64 = GIB * 1024.;

pub fn bytes(b: u64) -> String {
    let b = b as f64;
    if b >= TIB {
        format!("{:.2} TiB", b / TIB)
    } else if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else {
        format!("{:.0} KiB", b / KIB)
    }
}

pub fn rate(b: u64) -> String {
    let f = b as f64;
    if f >= GIB {
        format!("{:.2} GiB/s", f / GIB)
    } else if f >= MIB {
        format!("{:.1} MiB/s", f / MIB)
    } else {
        format!("{:.0} KiB/s", f / KIB)
    }
}

pub fn pct(v: f32) -> String {
    format!("{v:.0}%")
}

pub fn temp(c: f32) -> String {
    format!("{c:.0} °C")
}

pub fn ghz(mhz: u64) -> String {
    format!("{:.2} GHz", mhz as f64 / 1000.)
}

pub fn duration(s: u64) -> String {
    let hms = format!("{:02}:{:02}:{:02}", s % 86400 / 3600, s % 3600 / 60, s % 60);
    match s / 86400 {
        0 => hms,
        d => format!("{d}d {hms}"),
    }
}

pub fn percent_of(used: f64, total: f64) -> f32 {
    if total > 0. {
        (used / total * 100.) as f32
    } else {
        0.
    }
}

pub fn cpu_temp(s: &Snapshot) -> Option<&Temp> {
    s.temps.iter().find(|t| t.kind == TempKind::Cpu)
}

pub const HISTORY: usize = 120;

/// One ring per plotted series, newest sample last.
#[derive(Default)]
pub struct History(HashMap<String, VecDeque<f32>>);

impl History {
    fn push(&mut self, key: String, v: f32) {
        let ring = self.0.entry(key).or_default();
        if ring.len() == HISTORY {
            ring.pop_front();
        }
        ring.push_back(v);
    }

    pub fn get(&self, key: &str) -> Vec<f32> {
        self.0
            .get(key)
            .map_or_else(Vec::new, |r| r.iter().copied().collect())
    }

    pub fn record(&mut self, s: &Snapshot) {
        self.push("cpu".into(), s.cpu.usage);
        self.push(
            "mem".into(),
            percent_of(s.mem.used as f64, s.mem.total as f64),
        );
        self.push(
            "net.rx".into(),
            s.nets.iter().map(|n| n.rx_bps as f32).sum(),
        );
        self.push(
            "net.tx".into(),
            s.nets.iter().map(|n| n.tx_bps as f32).sum(),
        );
        for (i, g) in s.gpus.iter().enumerate() {
            self.push(format!("gpu:{i}"), g.util as f32);
        }
        for d in &s.disks {
            self.push(format!("disk:{}.r", d.mount), d.read_bps as f32);
            self.push(format!("disk:{}.w", d.mount), d.write_bps as f32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_match_the_typescript() {
        assert_eq!(bytes(512), "0 KiB");
        assert_eq!(bytes(3 << 30), "3.0 GiB");
        assert_eq!(rate(1536 * 1024), "1.5 MiB/s");
        assert_eq!(duration(90_061), "1d 01:01:01");
        assert_eq!(percent_of(1., 0.), 0.);
    }

    #[test]
    fn history_is_bounded() {
        let mut h = History::default();
        for i in 0..HISTORY + 5 {
            h.push("x".into(), i as f32);
        }
        assert_eq!(h.get("x").len(), HISTORY);
        assert_eq!(h.get("x")[0], 5.);
    }
}
