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
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Threading::CreateMutexW;

fn mutex_means_running(handle_is_null: bool, err: u32) -> bool {
    err == ERROR_ALREADY_EXISTS || (handle_is_null && err == ERROR_ACCESS_DENIED)
}

/// A second core would share the pipe and double the sampling, so it exits at once.
fn already_running() -> bool {
    let name = win::wide("Local\\SysVane-core");
    // SAFETY: `name` is NUL-terminated. The handle is kept for the whole process life on purpose.
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        mutex_means_running(handle.is_null(), GetLastError())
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
        Some(Mode::FanWorker) => return modules::fan::asus::worker_main(),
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
    let registry = Arc::new(builtin_registry());
    let devices = devices::Devices::start(
        install::autostart_enabled(),
        modules(hub.clone()),
        monitors,
        registry.clone(),
    );
    system::hotplug::watch(devices.clone(), registry);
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

/// Compiled-in registry of **dynamic HID** device drivers (ROG Omni, SteelSeries, future Aura HID).
/// Fixed backends (monitors, WinUSB LCD, OpenRGB CLI) are spawned directly in `main`/`modules` so
/// they never shadow dynamic HID matching (Neon B-1).
fn builtin_registry() -> modules::registry::Registry {
    let mut reg = modules::registry::Registry::new();
    #[cfg(windows)]
    reg.register(modules::rog_omni::driver_entry(modules::hid::WinHid));
    reg.register(modules::steelseries::driver_entry(modules::hid::WinHid));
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
    all.extend(modules::fan::asus::detect().map(modules::Host::spawn));
    #[cfg(debug_assertions)]
    all.push(modules::Host::spawn(modules::fake::Fake::new(
        modules::config::dir().join("fake.toml"),
    )));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutex_detects_already_exists_and_admin_owned_access_denied() {
        assert!(mutex_means_running(false, ERROR_ALREADY_EXISTS));
        assert!(mutex_means_running(true, ERROR_ALREADY_EXISTS));
        assert!(mutex_means_running(true, ERROR_ACCESS_DENIED));
        assert!(!mutex_means_running(false, ERROR_ACCESS_DENIED));
        assert!(!mutex_means_running(false, 0));
    }
}
