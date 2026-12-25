//! `lib/metrics.ts`: derived readings and display names over `sysvane_wire` types.

use sysvane_wire as wire;
pub use sysvane_wire::TempKind;

pub fn percent_of(used: f64, total: f64) -> f64 {
    if total != 0.0 && !total.is_nan() {
        used / total * 100.0
    } else {
        0.0
    }
}

pub fn mem_percent(s: &wire::Snapshot) -> f64 {
    percent_of(s.mem.used as f64, s.mem.total as f64)
}

/// The CPU package temperature, when the sensor helper is running.
pub fn cpu_temp(temps: &[wire::Temp]) -> Option<&wire::Temp> {
    temps.iter().find(|t| t.kind == TempKind::Cpu)
}

/// The package and every die.
pub fn cpu_temps(temps: &[wire::Temp]) -> Vec<&wire::Temp> {
    temps
        .iter()
        .filter(|t| t.kind != TempKind::Sensor)
        .collect()
}

/// (received, sent) bytes per second over all adapters.
pub fn net_totals(nets: &[wire::Net]) -> (u64, u64) {
    nets.iter().fold((0u64, 0u64), |(rx, tx), n| {
        (rx.saturating_add(n.rx_bps), tx.saturating_add(n.tx_bps))
    })
}

/// Adapters, the one that moved the most data first.
pub fn nets_by_traffic(nets: &[wire::Net]) -> Vec<&wire::Net> {
    let total = |n: &wire::Net| u128::from(n.rx_total) + u128::from(n.tx_total);
    let mut sorted: Vec<&wire::Net> = nets.iter().collect();
    sorted.sort_by_key(|a| std::cmp::Reverse(total(a)));
    sorted
}

/// "C:" from the mount point "C:\".
pub fn disk_name(mount: &str) -> String {
    mount.replacen('\\', "", 1)
}

/// Short model name for list rows across NVIDIA and AMD GPUs.
pub fn short_gpu_name(name: &str) -> &str {
    // The original's `/i` without `u` folds ASCII letters only.
    ["NVIDIA GeForce ", "AMD Radeon(TM) ", "AMD Radeon "]
        .iter()
        .find_map(|p| {
            name.get(..p.len())
                .filter(|head| head.eq_ignore_ascii_case(p))
                .map(|_| &name[p.len()..])
        })
        .unwrap_or(name)
}

/// Fan reading in percent (NVML) or RPM (ADLX).
pub fn gpu_fan(g: &wire::Gpu) -> Option<String> {
    match (g.fan_pct, g.fan_rpm) {
        (Some(pct), _) => Some(format!("{pct}%")),
        (None, Some(rpm)) => Some(format!("{rpm} RPM")),
        (None, None) => None,
    }
}

/// Ids of the things the Performance page can show.
pub mod res {
    pub const CPU: &str = "cpu";
    pub const MEM: &str = "mem";
    pub fn gpu(i: usize) -> String {
        format!("gpu:{i}")
    }
    pub fn disk(mount: &str) -> String {
        format!("disk:{mount}")
    }
    pub fn net(name: &str) -> String {
        format!("net:{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names() {
        for (input, want) in [
            ("nvidia geforce RTX 4070", "RTX 4070"),
            ("AMD Radeon(TM) Graphics", "Graphics"),
            ("AMD Radeon RX 7800 XT", "RX 7800 XT"),
            ("Intel Arc", "Intel Arc"),
        ] {
            assert_eq!(short_gpu_name(input), want, "gpu={input}");
        }
        for (mount, want) in [("C:\\", "C:"), ("E:\\mnt\\", "E:mnt\\"), ("/", "/")] {
            assert_eq!(disk_name(mount), want, "mount={mount}");
        }
        assert_eq!(res::gpu(0), "gpu:0");
        assert_eq!(res::disk("C:\\"), "disk:C:\\");
        assert_eq!(res::net("Ethernet"), "net:Ethernet");
    }

    #[test]
    fn percent_mem_and_gpu_fan() {
        for (used, total, want) in [
            (50.0, 200.0, 25.0),
            (0.0, 100.0, 0.0),
            (10.0, 0.0, 0.0),
            (10.0, -0.0, 0.0),
            (10.0, f64::NAN, 0.0),
        ] {
            assert_eq!(percent_of(used, total), want, "{used}/{total}");
        }
        let mut s = wire::sample();
        s.mem.used = 8;
        s.mem.total = 32;
        assert_eq!(mem_percent(&s), 25.0);

        for (fan_pct, fan_rpm, want) in [
            (Some(45), Some(1800), Some("45%")),
            (Some(0), Some(1800), Some("0%")),
            (None, Some(1200), Some("1200 RPM")),
            (None, Some(0), Some("0 RPM")),
            (None, None, None),
        ] {
            let mut g = s.gpus[0].clone();
            g.fan_pct = fan_pct;
            g.fan_rpm = fan_rpm;
            assert_eq!(gpu_fan(&g).as_deref(), want);
        }
    }

    #[test]
    fn nets_by_traffic_preserves_order_on_ties() {
        let base = wire::sample().nets[0].clone();
        let nets: Vec<wire::Net> = (0..10)
            .map(|i| {
                let mut n = base.clone();
                n.name = format!("net-{i}");
                let hi = matches!(i, 1 | 2 | 4 | 5 | 7 | 8);
                n.rx_total = if hi { 600 } else { 0 };
                n.tx_total = if hi { 400 } else { 0 };
                n
            })
            .collect();
        let names: Vec<&str> = nets_by_traffic(&nets)
            .iter()
            .map(|n| n.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "net-1", "net-2", "net-4", "net-5", "net-7", "net-8", "net-0", "net-3", "net-6",
                "net-9"
            ]
        );
    }

    #[test]
    fn preserves_temp_labels_and_net_metadata() {
        let temps = [
            wire::Temp {
                label: "Tctl".into(),
                celsius: 62.5,
                kind: TempKind::Cpu,
            },
            wire::Temp {
                label: "CCD1".into(),
                celsius: 59.0,
                kind: TempKind::Ccd,
            },
            wire::Temp {
                label: "NVMe".into(),
                celsius: 41.0,
                kind: TempKind::Sensor,
            },
        ];
        assert_eq!(cpu_temp(&temps).unwrap().label, "Tctl");
        let cpus: Vec<&str> = cpu_temps(&temps).iter().map(|t| t.label.as_str()).collect();
        assert_eq!(cpus, ["Tctl", "CCD1"]);

        let tib = 1u64 << 40;
        let nets = [
            wire::Net {
                name: "Wi-Fi".into(),
                mac: "AA:BB:CC:DD:EE:01".into(),
                ips: vec!["10.0.0.2".into()],
                mtu: 1500,
                rx_bps: u64::MAX - 10,
                tx_bps: 100,
                rx_total: 2 * tib,
                tx_total: tib,
            },
            wire::Net {
                name: "Ethernet".into(),
                mac: "AA:BB:CC:DD:EE:02".into(),
                ips: vec!["192.168.1.5".into()],
                mtu: 9000,
                rx_bps: 50,
                tx_bps: 200,
                rx_total: u64::MAX,
                tx_total: u64::MAX,
            },
        ];
        let ordered = nets_by_traffic(&nets);
        assert_eq!(ordered[0].name, "Ethernet");
        assert_eq!(ordered[0].mac, "AA:BB:CC:DD:EE:02");
        assert_eq!(ordered[0].ips, ["192.168.1.5"]);
        assert_eq!(ordered[0].mtu, 9000);
        assert_eq!(ordered[1].name, "Wi-Fi");
        assert_eq!(net_totals(&nets), (u64::MAX, 300));
    }
}
