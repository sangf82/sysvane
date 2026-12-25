// GUI subsystem always: no console window when started from the tray, the Run key or the UI.
#![windows_subsystem = "windows"]

mod ipc;
mod modules;
mod sensors;
mod system;

use ipc::{commands, hub, pipe};
use modules::devices;
use sensors::{collector, cputemp, gpu};
use std::sync::Arc;
use system::{install, power, tray};
use system::{log, mode::Mode, win};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Threading::CreateMutexW;

/// A second core would share the pipe and double the sampling, so it exits at once.
fn already_running() -> bool {
    let name = win::wide("Local\\SysVane-core");
    // SAFETY: `name` is NUL-terminated. The handle is kept for the whole process life on purpose.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        GetLastError() == ERROR_ALREADY_EXISTS
    }
}

fn main() {
    // `cargo run` still prints to the terminal that launched it.
    #[cfg(debug_assertions)]
    // SAFETY: plain Win32 call; failing (no parent console) is fine.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(u32::MAX);
    }
    match std::env::args().nth(1).as_deref().and_then(Mode::parse) {
        Some(Mode::GpuWorker) => return gpu::worker_main(),
        Some(Mode::TempWorker) => return cputemp::worker_main(),
        Some(Mode::RegisterTask) => return install::run_register(),
        Some(Mode::UnregisterTask) => return install::run_unregister(),
        Some(Mode::ProbeScaling) => return probe_scaling(),
        None => {}
    }
    if already_running() {
        return;
    }
    log::init();
    log::info(concat!("core ", env!("CARGO_PKG_VERSION"), " started"));
    let hub = Arc::new(hub::Hub::default());
    let devices =
        devices::Devices::start(install::autostart_enabled(), modules(hub.clone()), monitors);
    devices.set_registry(builtin_registry());
    power::watch(devices.clone());
    let d = devices.clone();
    std::thread::spawn(move || commands::serve(d, sysvane_wire::COMMAND_PIPE_NAME));
    let h = hub.clone();
    std::thread::spawn(move || pipe::serve(h, sysvane_wire::PIPE_NAME));
    let for_tray = devices.clone();
    std::thread::spawn(move || {
        let make = || {
            collector::Collector::new(devices.clone()).expect("sysinfo cannot start on this system")
        };
        hub.run(sysvane_wire::TICK, make, |c, dt| {
            serde_json::to_string(&c.sample(dt)).expect("snapshot serializes")
        })
    });
    tray::run(for_tray);
}

/// `--probe-scaling`: a GUI-subsystem exe has no console, so the report goes to the terminal when there
/// is one and to a file.
fn probe_scaling() {
    let text = modules::monitor::scaling::report();
    // The log folder when this user can write there, else the temp folder.
    let in_log = system::log::dir();
    let _ = std::fs::create_dir_all(&in_log);
    let file = [
        in_log.join("gpu-scaling.txt"),
        std::env::temp_dir().join("sysvane-gpu-scaling.txt"),
    ]
    .into_iter()
    .find(|f| std::fs::write(f, &text).is_ok());
    println!("{text}");
    if let Some(file) = file {
        println!("saved to {}", file.display());
    }
}

/// The monitors connected now, numbered in the order Windows lists them.
fn monitors() -> Vec<modules::Host> {
    use modules::monitor::{Monitor, profile::Store};
    let profiles = || Store::new(modules::config::dir().join("monitor"));
    Monitor::detect(profiles)
        .into_iter()
        .map(modules::Host::spawn)
        .collect()
}

/// Declarative catalog of compiled-in drivers and model specs (D-6).
fn builtin_registry() -> modules::registry::Registry {
    use modules::device::CapabilityKind;
    use modules::registry::{DeviceSpec, DriverEntry, MatchRule, Registry};

    const MONITOR_SPECS: &[DeviceSpec] = &[DeviceSpec {
        id: "ddc-monitor",
        vendor: "VESA",
        model: "DDC/CI Monitor",
        match_rule: MatchRule::Custom("monitor"),
        capabilities: &[CapabilityKind::Display],
    }];
    const LCD_SPECS: &[DeviceSpec] = &[DeviceSpec {
        id: "thermalright-levita-lcd",
        vendor: "Thermalright",
        model: "Levita Vision 360",
        match_rule: MatchRule::UsbVidPid {
            vid: 0x87AD,
            pid: 0x70DB,
        },
        capabilities: &[CapabilityKind::Lcd],
    }];
    const RGB_SPECS: &[DeviceSpec] = &[DeviceSpec {
        id: "openrgb-service",
        vendor: "OpenRGB",
        model: "OpenRGB Lighting",
        match_rule: MatchRule::Always,
        capabilities: &[CapabilityKind::Lighting],
    }];
    #[cfg(debug_assertions)]
    const FAKE_SPECS: &[DeviceSpec] = &[DeviceSpec {
        id: "fake-level",
        vendor: "SysVane",
        model: "Fake Level Device",
        match_rule: MatchRule::Custom("fake"),
        capabilities: &[],
    }];

    let mut reg = Registry::new();
    reg.register(DriverEntry::new("monitor", MONITOR_SPECS, false, |_| {
        Vec::new()
    }));
    reg.register(DriverEntry::new("lcd", LCD_SPECS, false, |_| Vec::new()));
    reg.register(DriverEntry::new("rgb", RGB_SPECS, false, |_| Vec::new()));
    #[cfg(debug_assertions)]
    reg.register(DriverEntry::new("fake", FAKE_SPECS, false, |_| Vec::new()));
    reg
}

/// The other compiled-in modules. The fake device exists in debug builds only. The LCD and RGB are always
/// registered but stay off, and run nothing, until the owner enables them.
fn modules(hub: Arc<hub::Hub>) -> Vec<modules::Host> {
    use modules::lcd::{display::Dirs, display::Display, usb::WinUsb};
    use modules::rgb::{Rgb, backend::OpenRgbCli, conflicts::WinConflicts};
    let feed = Arc::new(move || hub.subscribe());
    let lcd = Display::new(
        sysvane_wire::DeviceId::Lcd,
        WinUsb::default(),
        feed,
        Dirs::system(),
    );
    let rgb = Rgb::new(
        sysvane_wire::DeviceId::Rgb,
        OpenRgbCli,
        WinConflicts,
        modules::config::dir().join("rgb.toml"),
        system::trust::data_dir().join("rgb").join("profiles"),
    );
    #[allow(unused_mut)]
    let mut all = vec![modules::Host::spawn(lcd), modules::Host::spawn(rgb)];
    #[cfg(debug_assertions)]
    all.push(modules::Host::spawn(modules::fake::Fake::new(
        modules::config::dir().join("fake.toml"),
    )));
    all
}
