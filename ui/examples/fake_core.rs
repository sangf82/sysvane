//! A stand-in core for UI work: serves made-up snapshots on the data pipe. Reads no hardware.
//! `cargo run -p sysvane-gpui --example fake_core [-- --protocol 999] [--no-admin] [--delay-ms N]`
//! Commands it receives are printed and applied in memory; nothing touches real devices.
//! It refuses to start while a real core owns the pipe.
//! It has no window: redirect its output to read the commands, and stop it by its process.
#![windows_subsystem = "windows"]

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysvane_wire::*;
use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

#[derive(Clone)]
struct FakeState {
    // RGB
    rgb_on: bool,
    rgb_scope: String,
    rgb_all: String,
    rgb_profile: String,
    rgb_busy_until: Option<Instant>,
    rgb_devices: Vec<RgbDevice>,
    // Fans
    fan_mode: FanMode,
    fan_manual_duty: u8,
    // Monitor 0
    mon0_brightness: i64,
    mon0_contrast: i64,
    mon0_preset: i64,
    mon0_r: i64,
    mon0_g: i64,
    mon0_b: i64,
    mon0_gpu_b: i64,
    mon0_gpu_c: i64,
    mon0_gpu_gamma: i64,
    mon0_gpu_r: i64,
    mon0_gpu_g: i64,
    mon0_gpu_bl: i64,
    mon0_mode: String,
    mon0_prev_mode: String,
    mon0_orientation: i64,
    mon0_keep_until: Option<Instant>,
    mon0_volume: i64,
    mon0_sharpness: i64,
    mon0_pic_mode: i64,
    mon0_profile: String,
    mon0_profiles: Vec<String>,
    // LCD
    lcd_on: bool,
    lcd_theme: String,
    lcd_themes: Vec<String>,
    lcd_brightness: i64,
    lcd_carousel: i64,
    lcd_carousel_themes: String,
    lcd_cards: Vec<LcdCard>,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            rgb_on: true,
            rgb_scope: "all".into(),
            rgb_all: "static,3ECF8E,80".into(),
            rgb_profile: "Emerald.orp".into(),
            rgb_busy_until: None,
            rgb_devices: vec![
                RgbDevice {
                    index: 0,
                    name: "ASUS ROG B850M (fake)".into(),
                    modes: vec![
                        "Static".into(),
                        "Off".into(),
                        "Breathing".into(),
                        "Rainbow".into(),
                        "Spectrum Cycle".into(),
                    ],
                    mode: "Static".into(),
                    color: "3ECF8E".into(),
                    brightness: 80,
                    speed: None,
                    direction: None,
                    mode_caps: vec![],
                    zones: vec![],
                },
                RgbDevice {
                    index: 1,
                    name: "DDR5 Memory (fake)".into(),
                    modes: vec!["Static".into(), "Off".into(), "Rainbow".into()],
                    mode: "Rainbow".into(),
                    color: "38BDF8".into(),
                    brightness: 65,
                    speed: None,
                    direction: None,
                    mode_caps: vec![],
                    zones: vec![],
                },
            ],
            fan_mode: FanMode::Bios,
            fan_manual_duty: 55,
            mon0_brightness: 72,
            mon0_contrast: 50,
            mon0_preset: 1,
            mon0_r: 95,
            mon0_g: 98,
            mon0_b: 100,
            mon0_gpu_b: 50,
            mon0_gpu_c: 50,
            mon0_gpu_gamma: 50,
            mon0_gpu_r: 100,
            mon0_gpu_g: 100,
            mon0_gpu_bl: 100,
            mon0_mode: "2560x1440@165".into(),
            mon0_prev_mode: "2560x1440@165".into(),
            mon0_orientation: 0,
            mon0_keep_until: None,
            mon0_volume: 35,
            mon0_sharpness: 60,
            mon0_pic_mode: 0,
            mon0_profile: "Day".into(),
            mon0_profiles: vec!["Day".into(), "Night".into(), "Gaming".into()],
            lcd_on: true,
            lcd_theme: "Emerald".into(),
            lcd_themes: vec!["Emerald".into(), "Minimal".into(), "Telemetry".into()],
            lcd_brightness: 70,
            lcd_carousel: 0,
            lcd_carousel_themes: "Emerald,Telemetry".into(),
            lcd_cards: vec![
                LcdCard {
                    kind: "value".into(),
                    x: 120,
                    y: 160,
                    size: 96,
                    w: 240,
                    h: 110,
                    label: "cpu_temp".into(),
                },
                LcdCard {
                    kind: "clock".into(),
                    x: 980,
                    y: 180,
                    size: 84,
                    w: 320,
                    h: 96,
                    label: "clock".into(),
                },
            ],
        }
    }
}

fn apply_command(state: &Arc<Mutex<FakeState>>, cmd: Command) {
    let mut s = state.lock().unwrap();
    match (cmd.device, cmd.control, cmd.value) {
        (DeviceId::Rgb, ControlId::Enable, ControlValue::Bool(v)) => s.rgb_on = v,
        (DeviceId::Rgb, ControlId::RgbScope, ControlValue::Text(v)) => s.rgb_scope = v,
        (DeviceId::Rgb, ControlId::RgbAll, ControlValue::Text(v)) => {
            s.rgb_all = v;
            s.rgb_scope = "all".into();
            s.rgb_busy_until = Some(Instant::now() + Duration::from_millis(600));
        }
        (DeviceId::Rgb, ControlId::RgbDevice, ControlValue::Text(v)) => {
            let parts: Vec<&str> = v.split(',').collect();
            if parts.len() >= 4
                && let Ok(idx) = parts[0].parse::<u8>()
                && let Ok(br) = parts[3].parse::<u8>()
                && let Some(rd) = s.rgb_devices.iter_mut().find(|d| d.index == idx)
            {
                rd.mode = parts[1].to_string();
                rd.color = parts[2].to_ascii_uppercase();
                rd.brightness = br.min(100);
            }
            s.rgb_busy_until = Some(Instant::now() + Duration::from_millis(600));
        }
        (DeviceId::Rgb, ControlId::Profile, ControlValue::Text(v)) => s.rgb_profile = v,
        (DeviceId::Rgb, ControlId::Scan, ControlValue::Bool(true)) => {
            s.rgb_busy_until = Some(Instant::now() + Duration::from_millis(600));
        }
        (DeviceId::Fan(0), ControlId::FanMode, ControlValue::Text(v)) => {
            s.fan_mode = if v == "manual" {
                FanMode::Manual
            } else {
                FanMode::Bios
            };
        }
        (DeviceId::Fan(0), ControlId::FanSpeed(3), ControlValue::Int(v)) => {
            s.fan_manual_duty = v.clamp(25, 100) as u8;
        }
        (DeviceId::Monitor(0), ControlId::Brightness, ControlValue::Int(v)) => {
            s.mon0_brightness = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::Contrast, ControlValue::Int(v)) => {
            s.mon0_contrast = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::ColorPreset, ControlValue::Int(v)) => {
            s.mon0_preset = v;
        }
        (DeviceId::Monitor(0), ControlId::RedGain, ControlValue::Int(v)) => {
            s.mon0_r = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::GreenGain, ControlValue::Int(v)) => {
            s.mon0_g = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::BlueGain, ControlValue::Int(v)) => {
            s.mon0_b = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::GpuBrightness, ControlValue::Int(v)) => {
            s.mon0_gpu_b = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::GpuContrast, ControlValue::Int(v)) => {
            s.mon0_gpu_c = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::GpuGamma, ControlValue::Int(v)) => {
            s.mon0_gpu_gamma = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::GpuRed, ControlValue::Int(v)) => {
            s.mon0_gpu_r = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::GpuGreen, ControlValue::Int(v)) => {
            s.mon0_gpu_g = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::GpuBlue, ControlValue::Int(v)) => {
            s.mon0_gpu_bl = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::GpuReset, ControlValue::Bool(true)) => {
            s.mon0_gpu_b = 50;
            s.mon0_gpu_c = 50;
            s.mon0_gpu_gamma = 50;
            s.mon0_gpu_r = 100;
            s.mon0_gpu_g = 100;
            s.mon0_gpu_bl = 100;
        }
        (DeviceId::Monitor(0), ControlId::DisplayMode, ControlValue::Text(v)) => {
            s.mon0_prev_mode = s.mon0_mode.clone();
            s.mon0_mode = v;
            s.mon0_keep_until = Some(Instant::now() + Duration::from_secs(15));
        }
        (DeviceId::Monitor(0), ControlId::KeepDisplayMode, ControlValue::Bool(keep)) => {
            if !keep {
                s.mon0_mode = s.mon0_prev_mode.clone();
            }
            s.mon0_keep_until = None;
        }
        (DeviceId::Monitor(0), ControlId::Orientation, ControlValue::Int(v)) => {
            s.mon0_orientation = v.clamp(0, 3);
        }
        (DeviceId::Monitor(0), ControlId::Vcp(0x62), ControlValue::Int(v)) => {
            s.mon0_volume = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::Vcp(0x10), ControlValue::Int(v)) => {
            s.mon0_sharpness = v.clamp(0, 100);
        }
        (DeviceId::Monitor(0), ControlId::Vcp(0xdc), ControlValue::Int(v)) => {
            s.mon0_pic_mode = v;
        }
        (DeviceId::Monitor(0), ControlId::Profile, ControlValue::Text(v)) => {
            s.mon0_profile = v;
        }
        (DeviceId::Monitor(0), ControlId::SaveProfile, ControlValue::Text(v)) => {
            if !s.mon0_profiles.contains(&v) {
                s.mon0_profiles.push(v.clone());
            }
            s.mon0_profile = v;
        }
        (DeviceId::Lcd, ControlId::Enable, ControlValue::Bool(v)) => s.lcd_on = v,
        (DeviceId::Lcd, ControlId::Profile, ControlValue::Text(v)) => s.lcd_theme = v,
        (DeviceId::Lcd, ControlId::Brightness, ControlValue::Int(v)) => {
            s.lcd_brightness = v.clamp(0, 100);
        }
        (DeviceId::Lcd, ControlId::Carousel, ControlValue::Int(v)) => {
            s.lcd_carousel = if v <= 0 { 0 } else { v.clamp(5, 3600) };
        }
        (DeviceId::Lcd, ControlId::CarouselThemes, ControlValue::Text(v)) => {
            s.lcd_carousel_themes = v;
        }
        (DeviceId::Lcd, ControlId::SaveProfile, ControlValue::Text(v)) => {
            if !s.lcd_themes.contains(&v) {
                s.lcd_themes.push(v.clone());
            }
            s.lcd_theme = v;
        }
        (DeviceId::Lcd, ControlId::MoveCard, ControlValue::Text(v)) => {
            let parts: Vec<&str> = v.split(',').collect();
            if parts.len() >= 3
                && let Ok(i) = parts[0].parse::<usize>()
                && let Ok(x) = parts[1].parse::<i32>()
                && let Ok(y) = parts[2].parse::<i32>()
                && let Some(c) = s.lcd_cards.get_mut(i)
            {
                c.x = x;
                c.y = y;
                if let Some(sz) = parts.get(3).and_then(|t| t.parse::<u32>().ok()) {
                    c.size = sz.clamp(8, 400);
                }
            }
        }
        _ => {}
    }
}

fn empty_device(id: DeviceId, name: &str) -> Device {
    Device {
        id,
        name: name.into(),
        model: None,
        status: DeviceStatus::Ok,
        error: None,
        controls: vec![],
        profiles: vec![],
        modes: vec![],
        presets: vec![],
        extras: vec![],
        cards: vec![],
        busy: false,
        rgb_devices: vec![],
        fans: vec![],
        capabilities: vec![],
        connection: ConnectionState::Online,
        stable: true,
        parent: None,
    }
}

fn snapshot(t: u64, st: &mut FakeState) -> Snapshot {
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

    // Auto-revert expired display-mode trial.
    let mut mon0_controls = vec![
        Control {
            id: ControlId::Brightness,
            value: ControlValue::Int(st.mon0_brightness),
        },
        Control {
            id: ControlId::Contrast,
            value: ControlValue::Int(st.mon0_contrast),
        },
        Control {
            id: ControlId::ColorPreset,
            value: ControlValue::Int(st.mon0_preset),
        },
        Control {
            id: ControlId::RedGain,
            value: ControlValue::Int(st.mon0_r),
        },
        Control {
            id: ControlId::GreenGain,
            value: ControlValue::Int(st.mon0_g),
        },
        Control {
            id: ControlId::BlueGain,
            value: ControlValue::Int(st.mon0_b),
        },
        Control {
            id: ControlId::GpuBrightness,
            value: ControlValue::Int(st.mon0_gpu_b),
        },
        Control {
            id: ControlId::GpuContrast,
            value: ControlValue::Int(st.mon0_gpu_c),
        },
        Control {
            id: ControlId::GpuGamma,
            value: ControlValue::Int(st.mon0_gpu_gamma),
        },
        Control {
            id: ControlId::GpuRed,
            value: ControlValue::Int(st.mon0_gpu_r),
        },
        Control {
            id: ControlId::GpuGreen,
            value: ControlValue::Int(st.mon0_gpu_g),
        },
        Control {
            id: ControlId::GpuBlue,
            value: ControlValue::Int(st.mon0_gpu_bl),
        },
        Control {
            id: ControlId::DisplayMode,
            value: ControlValue::Text(st.mon0_mode.clone()),
        },
        Control {
            id: ControlId::Orientation,
            value: ControlValue::Int(st.mon0_orientation),
        },
        Control {
            id: ControlId::Vcp(0x62),
            value: ControlValue::Int(st.mon0_volume),
        },
        Control {
            id: ControlId::Vcp(0x10),
            value: ControlValue::Int(st.mon0_sharpness),
        },
        Control {
            id: ControlId::Vcp(0xdc),
            value: ControlValue::Int(st.mon0_pic_mode),
        },
    ];
    if let Some(until) = st.mon0_keep_until {
        let now = Instant::now();
        if now >= until {
            st.mon0_mode = st.mon0_prev_mode.clone();
            st.mon0_keep_until = None;
        } else {
            let secs = (until - now).as_secs() as i64 + 1;
            mon0_controls.push(Control {
                id: ControlId::KeepDisplayMode,
                value: ControlValue::Int(secs),
            });
        }
    }

    let rgb_busy = st.rgb_busy_until.is_some_and(|u| Instant::now() < u);
    if !rgb_busy {
        st.rgb_busy_until = None;
    }

    let mut rgb = empty_device(DeviceId::Rgb, "OpenRGB");
    rgb.busy = rgb_busy;
    rgb.modes = vec!["Dynamic Lighting".into()];
    rgb.profiles = vec!["Emerald.orp".into(), "Stealth.orp".into()];
    rgb.rgb_devices = st.rgb_devices.clone();
    rgb.capabilities = vec![DeviceCapability::Lighting];
    rgb.controls = vec![
        Control {
            id: ControlId::Enable,
            value: ControlValue::Bool(st.rgb_on),
        },
        Control {
            id: ControlId::RgbScope,
            value: ControlValue::Text(st.rgb_scope.clone()),
        },
        Control {
            id: ControlId::RgbAll,
            value: ControlValue::Text(st.rgb_all.clone()),
        },
        Control {
            id: ControlId::Profile,
            value: ControlValue::Text(st.rgb_profile.clone()),
        },
        Control {
            id: ControlId::TakeControl,
            value: ControlValue::Text("".into()),
        },
    ];

    let mut fan = empty_device(DeviceId::Fan(0), "Nuvoton NCT6799D (fake)");
    fan.model = Some("ASUS B850M".into());
    fan.capabilities = vec![DeviceCapability::Fan];
    fan.fans = vec![
        FanHeader {
            id: 0,
            name: "CPU_FAN".into(),
            kind: FanKind::CpuFan,
            rpm: Some(1180 + (t % 5) as u32 * 25),
            duty_pct: Some(52),
            mode: Some(FanMode::Bios),
            temp_source: FanTempSource::Cpu,
            min_duty_pct: 20,
            profile: Some(FanProfile::Standard),
            curve: vec![
                FanCurvePoint {
                    temp_c: 30.0,
                    duty_pct: 30,
                },
                FanCurvePoint {
                    temp_c: 55.0,
                    duty_pct: 55,
                },
                FanCurvePoint {
                    temp_c: 75.0,
                    duty_pct: 85,
                },
                FanCurvePoint {
                    temp_c: 85.0,
                    duty_pct: 100,
                },
            ],
            write_denied_reason: Some("Motherboard header is read-only in this protocol.".into()),
        },
        FanHeader {
            id: 1,
            name: "AIO_PUMP".into(),
            kind: FanKind::Pump,
            rpm: Some(2650),
            duty_pct: Some(80),
            mode: Some(FanMode::Bios),
            temp_source: FanTempSource::Coolant,
            min_duty_pct: 60,
            profile: Some(FanProfile::Turbo),
            curve: vec![],
            write_denied_reason: Some("Pump header is read-only (firmware controlled).".into()),
        },
        FanHeader {
            id: 3,
            name: "CHA_FAN_1".into(),
            kind: FanKind::ChassisFan,
            rpm: Some(900 + u32::from(st.fan_manual_duty) * 8),
            duty_pct: Some(if st.fan_mode == FanMode::Manual {
                st.fan_manual_duty
            } else {
                44
            }),
            mode: Some(st.fan_mode),
            temp_source: FanTempSource::Motherboard,
            min_duty_pct: 25,
            profile: Some(FanProfile::Silent),
            curve: vec![
                FanCurvePoint {
                    temp_c: 25.0,
                    duty_pct: 25,
                },
                FanCurvePoint {
                    temp_c: 65.0,
                    duty_pct: 60,
                },
                FanCurvePoint {
                    temp_c: 85.0,
                    duty_pct: 100,
                },
            ],
            write_denied_reason: None,
        },
    ];

    let mut mon0 = empty_device(DeviceId::Monitor(0), "XG27AQDMG · Display 1");
    mon0.capabilities = vec![DeviceCapability::Display];
    mon0.controls = mon0_controls;
    mon0.profiles = st.mon0_profiles.clone();
    mon0.modes = vec![
        "2560x1440@240".into(),
        "2560x1440@165".into(),
        "2560x1440@120".into(),
        "1920x1080@240".into(),
        "1920x1080@120".into(),
    ];
    mon0.presets = vec![1, 2, 5, 6, 8, 11];
    mon0.extras = vec![
        Extra::vcp(0x10, "sharpness", ExtraKind::Range, vec![]),
        Extra::vcp(0xdc, "display_mode", ExtraKind::List, vec![0, 1, 3, 5]),
    ];

    let mut mon1 = empty_device(DeviceId::Monitor(1), "AL258Q · Display 2");
    mon1.capabilities = vec![DeviceCapability::Display];
    mon1.controls = vec![
        Control {
            id: ControlId::Brightness,
            value: ControlValue::Int(60),
        },
        Control {
            id: ControlId::DisplayMode,
            value: ControlValue::Text("1920x1080@144".into()),
        },
    ];
    mon1.modes = vec!["1920x1080@144".into(), "1920x1080@60".into()];

    let mut lcd = empty_device(DeviceId::Lcd, "PM 0x10 / SUB 0x02");
    lcd.model = Some("Levita Vision".into());
    lcd.capabilities = vec![DeviceCapability::Lcd];
    lcd.profiles = st.lcd_themes.clone();
    lcd.cards = st.lcd_cards.clone();
    lcd.controls = vec![
        Control {
            id: ControlId::Enable,
            value: ControlValue::Bool(st.lcd_on),
        },
        Control {
            id: ControlId::Profile,
            value: ControlValue::Text(st.lcd_theme.clone()),
        },
        Control {
            id: ControlId::Brightness,
            value: ControlValue::Int(st.lcd_brightness),
        },
        Control {
            id: ControlId::Carousel,
            value: ControlValue::Int(st.lcd_carousel),
        },
        Control {
            id: ControlId::CarouselThemes,
            value: ControlValue::Text(st.lcd_carousel_themes.clone()),
        },
    ];

    s.devices = vec![rgb, fan, mon0, mon1, lcd];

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
    let delay_ms: u64 = args
        .iter()
        .position(|a| a == "--delay-ms")
        .and_then(|i| args.get(i + 1)?.parse().ok())
        .unwrap_or(0);
    let state = Arc::new(Mutex::new(FakeState::default()));
    let cmd_state = Arc::clone(&state);
    let started = Instant::now();
    std::thread::spawn(move || {
        let mut first = FILE_FLAG_FIRST_PIPE_INSTANCE;
        loop {
            if let Some(pipe) = accept(COMMAND_PIPE_NAME, PIPE_ACCESS_INBOUND | first) {
                let st = Arc::clone(&cmd_state);
                // One thread for each client, as the core does.
                std::thread::spawn(move || {
                    for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                        println!("command: {line}");
                        if let Ok(cmd) = serde_json::from_str::<Command>(&line) {
                            if delay_ms > 0 {
                                let st2 = Arc::clone(&st);
                                std::thread::spawn(move || {
                                    std::thread::sleep(Duration::from_millis(delay_ms));
                                    apply_command(&st2, cmd);
                                });
                            } else {
                                apply_command(&st, cmd);
                            }
                        }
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
            let st = Arc::clone(&state);
            std::thread::spawn(move || {
                loop {
                    let mut s = {
                        let mut guard = st.lock().unwrap();
                        snapshot(started.elapsed().as_secs(), &mut guard)
                    };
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
