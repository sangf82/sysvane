//! A stand-in core for UI work: serves made-up snapshots on the data pipe. Reads no hardware.
//! `cargo run -p sysvane-gpui --example fake_core [-- --protocol 999] [--no-admin]`
//! Commands it receives are printed; nothing acts on them.
//! It refuses to start while a real core owns the pipe.
//! It has no window: redirect its output to read the commands, and stop it by its process.
#![windows_subsystem = "windows"]

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::FromRawHandle;
use sysvane_wire::*;
use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

fn snapshot(t: u64) -> Snapshot {
    let wave = |phase: f64, base: f64, amp: f64| {
        (base + amp * ((t as f64 / 9. + phase).sin() + 0.4 * (t as f64 / 2.3 + phase).sin()))
            .max(0.)
    };
    const G: u64 = 1 << 30;
    let mut s = sample();
    s.host.name = "DEMO-PC (fake data)".into();
    s.host.admin = true;
    s.host.os_version = "Windows 11 Pro".into();
    s.host.kernel = "26300".into();
    s.host.uptime_s = 93_784 + t;
    s.cpu.name = "AMD Ryzen 9 9950X (fake)".into();
    s.cpu.usage = wave(0., 34., 20.) as f32;
    s.cpu.mhz = Some(wave(1., 4600., 300.) as u64);
    s.cpu.cores = (0..32)
        .map(|i| wave(i as f64, 40., 35.).min(100.) as f32)
        .collect();
    s.mem.total = 64 * G;
    s.mem.used = (wave(2., 27., 3.) * G as f64) as u64;
    s.mem.cached = 14 * G;
    s.mem.commit_used = 36 * G;
    s.mem.commit_limit = 72 * G;
    s.mem.swap_total = 8 * G;
    s.mem.swap_used = G / 2;
    s.disks[0].mount = "C:\\".into();
    s.disks[0].used = 1200 * G;
    s.disks[0].total = 1863 * G;
    s.disks[0].read_bps = (wave(3., 8., 6.) * 1048576.) as u64;
    s.disks[0].write_bps = (wave(4., 3., 2.5) * 1048576.) as u64;
    s.disks[0].active_pct = Some(wave(3., 12., 8.) as f32);
    s.nets[0].name = "Ethernet".into();
    s.nets[0].rx_bps = (wave(5., 2., 1.5) * 1048576.) as u64;
    s.nets[0].tx_bps = (wave(6., 0.5, 0.3) * 1048576.) as u64;
    s.nets[0].rx_total = G;
    let g = &mut s.gpus[0];
    g.name = "NVIDIA GeForce RTX 5080 (fake)".into();
    g.util = wave(7., 45., 30.).min(100.) as u32;
    g.mem_total = 16 * G;
    g.mem_used = 5 * G;
    g.temp_c = Some(wave(8., 58., 4.) as u32);
    g.power_w = Some(wave(7., 190., 60.) as f32);
    g.power_limit_w = Some(360.);
    g.clock_gr_mhz = Some(2610);
    g.fan_pct = Some(38);
    let temps = [
        ("CPU", 62., TempKind::Cpu),
        ("CCD1", 58., TempKind::Ccd),
        ("CCD2", 55., TempKind::Ccd),
        ("NVMe", 44., TempKind::Sensor),
    ];
    s.temps = temps
        .iter()
        .map(|&(label, base, kind)| Temp {
            label: label.into(),
            celsius: wave(base, base, 3.) as f32,
            kind,
        })
        .collect();
    let names = [
        "chrome.exe",
        "Code.exe",
        "rustc.exe",
        "explorer.exe",
        "dwm.exe",
        "discord.exe",
        "steam.exe",
        "obs64.exe",
        "node.exe",
        "svchost.exe",
    ];
    let base = s.processes[0].clone();
    s.processes = (0..220)
        .map(|i| Proc {
            pid: 100 + i,
            name: names[i as usize % names.len()].into(),
            cpu: (wave(i as f64, 3., 3.) / (1. + i as f64 / 8.)) as f32,
            mem: (900 << 20) / (1 + i as u64 / 3),
            cmd: "C:\\fake\\path\\program.exe --flag".into(),
            ..base.clone()
        })
        .collect();
    s.devices.clear();
    // Charging, disconnected, and one the driver cannot read.
    let battery = |id: &str, name: &str, kind, status, percent, charging| BatteryDevice {
        id: id.into(),
        name: name.into(),
        kind,
        connection: ConnectionKind::Wireless24,
        status,
        percent,
        charging,
        read_at_s: percent.map(|_| 1_790_000_000 + t),
        low_threshold_pct: 20,
    };
    s.batteries = vec![
        battery(
            "fake:keyboard",
            "Fake keyboard",
            BatteryKind::Keyboard,
            BatteryStatus::Ok,
            Some(64),
            Some(true),
        ),
        battery(
            "fake:mouse",
            "Fake mouse",
            BatteryKind::Mouse,
            BatteryStatus::Disconnected,
            None,
            None,
        ),
        battery(
            "fake:headset",
            "Fake headset",
            BatteryKind::Headset,
            BatteryStatus::Unreadable,
            None,
            None,
        ),
    ];
    s
}

/// Waits for one client on a new instance of `name`.
fn accept(name: &str, access: u32) -> Option<File> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `name` is NUL-terminated; default security (this user) is enough for a test server.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            access,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            1 << 16,
            4096,
            0,
            std::ptr::null(),
        )
    };
    assert!(
        handle != INVALID_HANDLE_VALUE,
        "cannot create the pipe; is a core running?"
    );
    // SAFETY: `handle` is a fresh pipe instance.
    let ok = unsafe {
        ConnectNamedPipe(handle, std::ptr::null_mut()) != 0
            || GetLastError() == ERROR_PIPE_CONNECTED
    };
    // SAFETY: the File takes ownership of the handle.
    let pipe = unsafe { File::from_raw_handle(handle) };
    ok.then_some(pipe)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let protocol = args
        .iter()
        .position(|a| a == "--protocol")
        .and_then(|i| args.get(i + 1)?.parse().ok())
        .unwrap_or(PROTOCOL);
    let admin = !args.iter().any(|a| a == "--no-admin");
    let started = std::time::Instant::now();
    std::thread::spawn(|| {
        let mut first = FILE_FLAG_FIRST_PIPE_INSTANCE;
        loop {
            if let Some(pipe) = accept(COMMAND_PIPE_NAME, PIPE_ACCESS_INBOUND | first) {
                // One thread for each client, as the core does.
                std::thread::spawn(move || {
                    for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                        println!("command: {line}");
                    }
                });
            }
            first = 0;
        }
    });
    let mut first = FILE_FLAG_FIRST_PIPE_INSTANCE;
    loop {
        let client = accept(PIPE_NAME, PIPE_ACCESS_OUTBOUND | first);
        first = 0;
        if let Some(mut pipe) = client {
            std::thread::spawn(move || {
                loop {
                    let mut s = snapshot(started.elapsed().as_secs());
                    s.protocol = protocol;
                    s.host.admin = admin;
                    if !admin {
                        // The CPU sensors need administrator rights.
                        s.temps.retain(|t| t.kind == TempKind::Sensor);
                    }
                    let line = serde_json::to_string(&s).expect("a snapshot serialises") + "\n";
                    if pipe.write_all(line.as_bytes()).is_err() {
                        break;
                    }
                    std::thread::sleep(TICK);
                }
            });
        }
    }
}
