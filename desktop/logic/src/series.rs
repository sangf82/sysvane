//! `lib/series.ts`: one array per plotted series, newest sample last.

use crate::metrics::{cpu_temp, net_totals, percent_of};
use indexmap::{IndexMap, map::Entry};
use std::collections::HashSet;
use sysvane_wire as wire;

pub const HISTORY: usize = 120;
/// How far back the graphs reach, for their time labels.
pub const HISTORY_MINUTES: f64 = (HISTORY as u64 * sysvane_wire::TICK.as_secs()) as f64 / 60.0;

/// Keys of the history map.
pub mod key {
    pub const CPU: &str = "cpu";
    pub const CPU_MHZ: &str = "cpu.mhz";
    pub const CPU_TEMP: &str = "cpu.temp";
    pub const MEM: &str = "mem";
    pub const COMMIT: &str = "commit";
    pub const NET_RX: &str = "net.rx";
    pub const NET_TX: &str = "net.tx";
    pub fn gpu(i: usize) -> String {
        format!("gpu:{i}")
    }
    pub fn gpu_vram(i: usize) -> String {
        format!("gpu:{i}.vram")
    }
    pub fn gpu_temp(i: usize) -> String {
        format!("gpu:{i}.temp")
    }
    pub fn gpu_power(i: usize) -> String {
        format!("gpu:{i}.power")
    }
    pub fn core(i: usize) -> String {
        format!("core:{i}")
    }
    /// `series` is "act", "r" or "w".
    pub fn disk(mount: &str, series: &str) -> String {
        format!("disk:{mount}.{series}")
    }
    /// `dir` is "rx" or "tx".
    pub fn net(name: &str, dir: &str) -> String {
        format!("net:{name}.{dir}")
    }
}

/// Keeps the order the series first appeared in.
pub type History = IndexMap<String, Vec<f64>>;

/// Appends one snapshot's samples to `history` in place, capping each series at [`HISTORY`].
/// If a snapshot repeats a key (for example two disks with one mount point), only the last
/// reading for that tick is kept.
pub fn record_in_place(history: &mut History, s: &wire::Snapshot) {
    let (rx, tx) = net_totals(&s.nets);
    let mut updated = HashSet::with_capacity(
        7 + s.cpu.cores.len() + s.disks.len() * 3 + s.nets.len() * 2 + s.gpus.len() * 4,
    );
    let mut push = |key: String, value: f64| {
        let (idx, entry) = match history.entry(key) {
            Entry::Occupied(e) => (e.index(), e.into_mut()),
            Entry::Vacant(e) => (e.index(), e.insert(Vec::with_capacity(HISTORY))),
        };
        if updated.insert(idx) {
            let drop = entry.len().saturating_sub(HISTORY - 1);
            if drop > 0 {
                entry.drain(..drop);
            }
            entry.push(value);
        } else if let Some(last) = entry.last_mut() {
            *last = value;
        }
    };
    push(key::CPU.into(), f64::from(s.cpu.usage));
    push(
        key::MEM.into(),
        percent_of(s.mem.used as f64, s.mem.total as f64),
    );
    push(
        key::COMMIT.into(),
        percent_of(s.mem.commit_used as f64, s.mem.commit_limit as f64),
    );
    push(key::NET_RX.into(), rx as f64);
    push(key::NET_TX.into(), tx as f64);
    if let Some(mhz) = s.cpu.mhz {
        push(key::CPU_MHZ.into(), mhz as f64);
    }
    if let Some(t) = cpu_temp(&s.temps) {
        push(key::CPU_TEMP.into(), f64::from(t.celsius));
    }
    for (i, v) in s.cpu.cores.iter().enumerate() {
        push(key::core(i), f64::from(*v));
    }
    for d in &s.disks {
        if let Some(act) = d.active_pct {
            push(key::disk(&d.mount, "act"), f64::from(act));
        }
        push(key::disk(&d.mount, "r"), d.read_bps as f64);
        push(key::disk(&d.mount, "w"), d.write_bps as f64);
    }
    for n in &s.nets {
        push(key::net(&n.name, "rx"), n.rx_bps as f64);
        push(key::net(&n.name, "tx"), n.tx_bps as f64);
    }
    for (i, g) in s.gpus.iter().enumerate() {
        push(key::gpu(i), f64::from(g.util));
        push(
            key::gpu_vram(i),
            percent_of(g.mem_used as f64, g.mem_total as f64),
        );
        if let Some(t) = g.temp_c {
            push(key::gpu_temp(i), f64::from(t));
        }
        if let Some(w) = g.power_w {
            push(key::gpu_power(i), f64::from(w));
        }
    }
}

/// Drops the series of disks and adapters that are no longer there, so unplugged ones do not pile
/// up in a window that stays open for days.
pub fn prune(history: &mut History, s: &wire::Snapshot) {
    let disks: HashSet<String> = s
        .disks
        .iter()
        .flat_map(|d| ["act", "r", "w"].map(|x| key::disk(&d.mount, x)))
        .collect();
    let nets: HashSet<String> = s
        .nets
        .iter()
        .flat_map(|n| ["rx", "tx"].map(|x| key::net(&n.name, x)))
        .collect();
    history.retain(|k, _| {
        (!k.starts_with("disk:") || disks.contains(k))
            && (!k.starts_with("net:") || nets.contains(k))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gone_disks_and_adapters_are_pruned() {
        let mut s = wire::sample();
        s.disks[0].active_pct = Some(10.0);
        let mut h = History::new();
        record_in_place(&mut h, &s);
        let all = h.len();
        prune(&mut h, &s);
        assert_eq!(h.len(), all);
        s.disks.clear();
        s.nets.clear();
        prune(&mut h, &s);
        assert_eq!(h.len(), all - 5);
        assert!(h.contains_key(key::NET_RX) && h.contains_key(key::CPU));
    }

    #[test]
    fn a_series_is_capped() {
        let s = wire::sample();
        let mut h = History::new();
        for _ in 0..HISTORY + 5 {
            record_in_place(&mut h, &s);
        }
        assert_eq!(h[key::CPU].len(), HISTORY);
        assert_eq!(HISTORY_MINUTES, 2.0);
    }

    #[test]
    fn duplicate_disk_mount_keeps_last_sample_per_tick() {
        let mut s = wire::sample();
        let mut d2 = s.disks[0].clone();
        d2.read_bps = 42_000;
        s.disks[0].read_bps = 1_000;
        s.disks.push(d2);
        let k = key::disk(&s.disks[0].mount, "r");

        let mut h = History::new();
        record_in_place(&mut h, &s);
        record_in_place(&mut h, &s);
        assert_eq!(h[&k], [42_000.0, 42_000.0]);
    }

    #[test]
    fn records_optional_and_core_series_and_keeps_gone_devices() {
        let mut s = wire::sample();
        s.cpu.usage = 25.0;
        s.cpu.cores = vec![10.0, 40.0];
        s.cpu.mhz = Some(4200);
        s.mem.used = 16;
        s.mem.total = 64;
        s.mem.commit_used = 24;
        s.mem.commit_limit = 48;
        s.temps = vec![wire::Temp {
            label: "Tctl".into(),
            celsius: 65.0,
            kind: wire::TempKind::Cpu,
        }];
        s.disks[0].active_pct = None;
        s.disks[0].read_bps = 100;
        s.disks[0].write_bps = 200;
        s.nets[0].rx_bps = 300;
        s.nets[0].tx_bps = 400;
        s.gpus[0].util = 55;
        s.gpus[0].mem_used = 4;
        s.gpus[0].mem_total = 16;
        s.gpus[0].temp_c = Some(70);
        s.gpus[0].power_w = Some(150.0);

        let disk_act = key::disk(&s.disks[0].mount, "act");
        let disk_r = key::disk(&s.disks[0].mount, "r");
        let net_rx = key::net(&s.nets[0].name, "rx");
        let mut h = History::new();
        record_in_place(&mut h, &s);
        for (k, want) in [
            (key::CPU, 25.0),
            (key::MEM, 25.0),
            (key::COMMIT, 50.0),
            (key::NET_RX, 300.0),
            (key::NET_TX, 400.0),
            (key::CPU_MHZ, 4200.0),
            (key::CPU_TEMP, 65.0),
        ] {
            assert_eq!(h[k], [want], "key={k}");
        }
        assert_eq!(h[&key::core(0)], [10.0]);
        assert_eq!(h[&key::core(1)], [40.0]);
        assert!(!h.contains_key(&disk_act));
        assert_eq!(h[&disk_r], [100.0]);
        assert_eq!(h[&net_rx], [300.0]);
        assert_eq!(h[&key::gpu(0)], [55.0]);
        assert_eq!(h[&key::gpu_vram(0)], [25.0]);
        assert_eq!(h[&key::gpu_temp(0)], [70.0]);
        assert_eq!(h[&key::gpu_power(0)], [150.0]);

        // Next tick without optional sensors and without disks/gpus: existing series stay intact.
        s.cpu.mhz = None;
        s.temps.clear();
        s.disks.clear();
        s.gpus.clear();
        record_in_place(&mut h, &s);
        assert_eq!(h[key::CPU].len(), 2);
        assert_eq!(h[key::CPU_MHZ], [4200.0]);
        assert_eq!(h[key::CPU_TEMP], [65.0]);
        assert!(!h.contains_key(&disk_act));
        assert_eq!(h[&key::gpu_temp(0)], [70.0]);
        assert_eq!(h[&key::gpu_power(0)], [150.0]);
    }
}
