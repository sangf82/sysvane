//! Runs `openrgb.exe` and reports how it ended. Nothing here kills a child: a child that overruns is left running,
//! because a kill can land in the middle of a device write. A device scan that overruns is kept in `STRAY`, so no
//! second OpenRGB starts beside it.
//!
//! The executable is one of two fixed install folders, never `PATH` or a user folder. When the core is
//! elevated it must also be owned by SYSTEM or Administrators (`trust::trusted_file`).

use super::config::valid_mode;
use crate::ipc::access::is_elevated;
use crate::system::trust;
use std::ffi::OsString;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const NOT_INSTALLED: &str = "OpenRGB 1.0 or later is not installed";
/// Default LED count used when an OpenRGB Addressable ARGB header has never been sized yet (0 LEDs).
/// OpenRGB skips `SetMode` on 0-LED zones; sizing once writes OpenRGB's `sizes.ors` permanently.
const DEFAULT_ARGB_LEDS: u32 = 32;
/// The device list is read up to this many bytes; the rest is drained and dropped so the child never blocks.
const LIST_CAP: u64 = 128 * 1024;
/// Output from an apply run is read up to this many bytes (enough for CLI error messages).
const RUN_CAP: u64 = 16 * 1024;
const SCAN_WAIT: Duration = Duration::from_secs(15);
/// A device scan that outlasts `SCAN_WAIT`. Not killed, but kept here until it ends.
static STRAY: Mutex<Option<Child>> = Mutex::new(None);

/// One controller to set in a chained `--device` command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceApply {
    pub index: u8,
    pub mode: String,
    pub color: String,
    pub brightness: u8,
}

/// What one OpenRGB run does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RgbAction {
    Profile(PathBuf),
    All {
        mode: String,
        color: String,
        brightness: u8,
    },
    PerDevice(Vec<DeviceApply>),
}

/// One controller from `--list-devices`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedDevice {
    pub index: u8,
    pub name: String,
    pub modes: Vec<String>,
}

pub trait Backend: Send + 'static {
    /// Starts OpenRGB for `action`. The returned run is polled by the owner; it is not waited for here.
    fn start(&self, action: &RgbAction) -> Result<Box<dyn Run>, String>;
    /// Lists the controllers OpenRGB finds. Waits up to `SCAN_WAIT` for the child.
    fn list_devices(&self) -> Result<Vec<DetectedDevice>, String>;
}

pub trait Run: Send {
    /// None while the process is still running; the outcome once it has ended.
    fn poll(&mut self) -> Option<Result<(), String>>;
}

/// The real backend: `openrgb.exe` with the arguments `build_args` gives.
pub struct OpenRgbCli;

impl Backend for OpenRgbCli {
    fn start(&self, action: &RgbAction) -> Result<Box<dyn Run>, String> {
        let exe = checked_exe()?;
        if stray_running() {
            return Err("OpenRGB is still running".to_owned());
        }
        let args = build_args(action);
        crate::system::log::info(&format!("rgb: openrgb {args:?}"));
        let mut child = Command::new(&exe)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("cannot start OpenRGB: {e}"))?;
        let output = spawn_reader(child.stdout.take(), RUN_CAP);
        Ok(Box::new(Proc { child, output }))
    }

    fn list_devices(&self) -> Result<Vec<DetectedDevice>, String> {
        let exe = checked_exe()?;
        if stray_running() {
            return Err("OpenRGB is still running".to_owned());
        }
        let mut child = Command::new(&exe)
            .args(["--noautoconnect", "--list-detailed"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("cannot scan OpenRGB devices: {e}"))?;
        let Some(out) = child.stdout.take() else {
            return Err("cannot read OpenRGB's device list".to_owned());
        };
        let rx = spawn_reader(Some(out), LIST_CAP);
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        return Err(format!(
                            "OpenRGB device scan failed (exit code {:?})",
                            status.code()
                        ));
                    }
                    let text = rx
                        .recv_timeout(SCAN_WAIT)
                        .map_err(|_| "OpenRGB device scan timed out".to_owned())?;
                    let body = String::from_utf8_lossy(&text);
                    if let Some(err) = first_cli_error(&body) {
                        return Err(err);
                    }
                    let devices = parse_devices(&body);
                    log_scan_summary(&body, &devices);
                    let empty = parse_empty_addressable_zones(&body);
                    if !empty.is_empty() {
                        init_empty_addressable_zones(&exe, &empty);
                    }
                    return Ok(devices);
                }
                Ok(None) if start.elapsed() < SCAN_WAIT => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) => {
                    *STRAY.lock().unwrap() = Some(child);
                    return Err("OpenRGB device scan timed out".to_owned());
                }
                Err(e) => {
                    *STRAY.lock().unwrap() = Some(child);
                    return Err(format!("cannot check OpenRGB: {e}"));
                }
            }
        }
    }
}

/// Reads at most `cap` bytes from `pipe`, then drains the rest so the child can never block on a full buffer.
fn spawn_reader(
    pipe: Option<std::process::ChildStdout>,
    cap: u64,
) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut out) = pipe {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = (&mut out).take(cap).read_to_end(&mut text);
            let _ = std::io::copy(&mut out, &mut std::io::sink());
            let _ = tx.send(text);
        });
    } else {
        let _ = tx.send(Vec::new());
    }
    rx
}

/// Records detected controllers and whether each has configured LEDs, for troubleshooting in `sysvane.log`.
fn log_scan_summary(raw: &str, devices: &[DetectedDevice]) {
    crate::system::log::info(&format!("rgb: scan found {} controller(s)", devices.len()));
    for d in devices {
        crate::system::log::info(&format!(
            "rgb: device #{} {:?} modes={:?}",
            d.index, d.name, d.modes
        ));
    }
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Zones:") || trimmed.starts_with("LEDs:") {
            let preview: String = trimmed.chars().take(180).collect();
            crate::system::log::info(&format!("rgb: detail {preview}"));
        }
    }
}

/// Finds `(device_index, zone_index)` pairs for Addressable RGB headers that OpenRGB currently has at 0 LEDs
/// (no `sizes.ors` configured yet). Already-sized headers (which appear in `LEDs:`) are left untouched.
pub fn parse_empty_addressable_zones(text: &str) -> Vec<(u8, usize)> {
    let mut result = Vec::new();
    let mut dev_idx: Option<u8> = None;
    let mut zones: Vec<String> = Vec::new();
    let mut leds: Vec<String> = Vec::new();
    let flush = |dev: Option<u8>, zones: &[String], leds: &[String], out: &mut Vec<(u8, usize)>| {
        let Some(d) = dev else { return };
        for (zi, zname) in zones.iter().enumerate() {
            if !zname.to_ascii_lowercase().contains("addressable") {
                continue;
            }
            let prefix = format!("{zname},");
            let has_led = leds.iter().any(|l| {
                l.eq_ignore_ascii_case(zname)
                    || l.get(..prefix.len())
                        .is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
            });
            if !has_led {
                out.push((d, zi));
            }
        }
    };
    for line in text.lines() {
        if line.starts_with(char::is_whitespace) {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Zones:") {
                zones = parse_quoted_list(rest);
            } else if let Some(rest) = trimmed.strip_prefix("LEDs:") {
                leds = parse_quoted_list(rest);
            }
            continue;
        }
        flush(dev_idx, &zones, &leds, &mut result);
        dev_idx = None;
        zones.clear();
        leds.clear();
        if let Some((num, name)) = line.split_once(':')
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && !name.trim().is_empty()
            && let Ok(index) = num.parse::<u8>()
        {
            dev_idx = Some(index);
        }
    }
    flush(dev_idx, &zones, &leds, &mut result);
    result
}

/// Parses OpenRGB's space-separated list where multi-word entries are wrapped in `'...'`.
fn parse_quoted_list(list: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut rest = list.trim_start();
    while !rest.is_empty() {
        let (token, after) = if let Some(quoted) = rest.strip_prefix('\'') {
            quoted.split_once('\'').unwrap_or((quoted, ""))
        } else {
            rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
        };
        if !token.is_empty() {
            items.push(token.to_owned());
        }
        rest = after.trim_start();
    }
    items
}

/// Runs one quick OpenRGB CLI call to resize unconfigured 0-LED Addressable headers to `DEFAULT_ARGB_LEDS`
/// so OpenRGB writes `sizes.ors` and stops skipping those headers on `Apply`.
fn init_empty_addressable_zones(exe: &std::path::Path, zones: &[(u8, usize)]) {
    let mut args = vec![OsString::from("--noautoconnect")];
    for &(dev, zone) in zones {
        args.push(OsString::from("--device"));
        args.push(OsString::from(dev.to_string()));
        args.push(OsString::from("--zone"));
        args.push(OsString::from(zone.to_string()));
        args.push(OsString::from("--size"));
        args.push(OsString::from(DEFAULT_ARGB_LEDS.to_string()));
    }
    crate::system::log::info(&format!(
        "rgb: initializing {} empty addressable zone(s) to {DEFAULT_ARGB_LEDS} LEDs: {args:?}",
        zones.len()
    ));
    let Ok(mut child) = Command::new(exe)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    else {
        return;
    };
    let rx = spawn_reader(child.stdout.take(), RUN_CAP);
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                if let Ok(raw) = rx.recv_timeout(Duration::from_millis(500)) {
                    let msg = String::from_utf8_lossy(&raw);
                    let trimmed = msg.trim();
                    if !trimmed.is_empty() {
                        if first_cli_error(trimmed).is_some() {
                            crate::system::log::error(&format!("rgb: zone init failed: {trimmed}"));
                        } else {
                            crate::system::log::info(&format!("rgb: zone init output: {trimmed}"));
                        }
                    }
                }
                break;
            }
            Ok(None) if start.elapsed() < SCAN_WAIT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) | Err(_) => {
                *STRAY.lock().unwrap() = Some(child);
                break;
            }
        }
    }
}

/// The argument list for one run, always starting with `--noautoconnect`. A mode `off` takes no colour or
/// brightness. Several devices chain into one command.
pub fn build_args(action: &RgbAction) -> Vec<OsString> {
    let mut args = vec![OsString::from("--noautoconnect")];
    match action {
        RgbAction::Profile(path) => {
            args.push(OsString::from("--profile"));
            args.push(path.as_os_str().to_owned());
        }
        RgbAction::All {
            mode,
            color,
            brightness,
        } => push_mode(&mut args, None, mode, color, *brightness),
        RgbAction::PerDevice(items) => {
            for d in items {
                push_mode(&mut args, Some(d.index), &d.mode, &d.color, d.brightness);
            }
        }
    }
    args
}

fn push_mode(
    args: &mut Vec<OsString>,
    device: Option<u8>,
    mode: &str,
    color: &str,
    brightness: u8,
) {
    if let Some(index) = device {
        args.push(OsString::from("--device"));
        args.push(OsString::from(index.to_string()));
    }
    args.push(OsString::from("--mode"));
    args.push(OsString::from(mode));
    if mode.eq_ignore_ascii_case("off") {
        return;
    }
    if is_colorless_mode(mode) {
        args.push(OsString::from("--brightness"));
        args.push(OsString::from(brightness.to_string()));
        return;
    }
    // Many controllers (ASUS Aura USB Direct/Static/Breathing, Corsair DRAM Direct/Custom, HID LampArray)
    // ignore `--brightness` because their modes lack MODE_FLAG_HAS_BRIGHTNESS. Scaling the RGB hex gives
    // linear brightness everywhere, while `--brightness 100` prevents double-dimming on modes that do have it.
    args.push(OsString::from("--color"));
    args.push(OsString::from(scale_color(color, brightness)));
    args.push(OsString::from("--brightness"));
    args.push(OsString::from("100"));
}

/// Scales an `RRGGBB` hex string by `brightness` (0..=100). Non-6-digit inputs pass through unchanged.
pub fn scale_color(color: &str, brightness: u8) -> String {
    let pct = u16::from(brightness.min(100));
    if pct == 100 || color.len() != 6 {
        return color.to_ascii_uppercase();
    }
    let Ok(r) = u8::from_str_radix(&color[0..2], 16) else {
        return color.to_ascii_uppercase();
    };
    let Ok(g) = u8::from_str_radix(&color[2..4], 16) else {
        return color.to_ascii_uppercase();
    };
    let Ok(b) = u8::from_str_radix(&color[4..6], 16) else {
        return color.to_ascii_uppercase();
    };
    let scale = |c: u8| ((u16::from(c) * pct + 50) / 100) as u8;
    format!("{:02X}{:02X}{:02X}", scale(r), scale(g), scale(b))
}

fn is_colorless_mode(mode: &str) -> bool {
    const COLORLESS: [&str; 14] = [
        "off",
        "autonomous",
        "rainbow",
        "rainbow wave",
        "spectrum cycle",
        "spectrum cycle breathing",
        "spectrum cycle chase fade",
        "spectrum cycle chase",
        "spectrum cycle wave",
        "chase rainbow pulse",
        "random flicker",
        "gentle transition",
        "wave propagation",
        "color cycle",
    ];
    COLORLESS.iter().any(|m| mode.eq_ignore_ascii_case(m))
}

/// OpenRGB's CLI prints errors to stdout and often exits with code 0 (`cli.cpp` `ParseMode`, `ApplyOptions`).
/// Extracts the first error line so SysVane reports failures instead of silently treating them as success.
pub fn first_cli_error(stdout: &str) -> Option<String> {
    stdout.lines().map(str::trim).find_map(|line| {
        if line.starts_with("Error:")
            || line.starts_with("Wrong number of colors")
            || line.starts_with("Profile failed to load")
        {
            Some(line.to_owned())
        } else {
            None
        }
    })
}

/// The installed exe, checked for the elevated case. Shared by every launch.
fn checked_exe() -> Result<PathBuf, String> {
    let exe = locate()?;
    if is_elevated() && !trust::trusted_file(&exe) {
        return Err("OpenRGB is not owned by an administrator; refused".to_owned());
    }
    Ok(exe)
}

/// True while a timed-out device scan is still running. A scan that has ended is dropped here.
fn stray_running() -> bool {
    let mut stray = STRAY.lock().unwrap();
    let alive = match stray.as_mut() {
        Some(child) => matches!(child.try_wait(), Ok(None)),
        None => false,
    };
    if !alive {
        *stray = None;
    }
    alive
}

/// Parses `openrgb --list-devices`: a controller header `N: Name` at column 0, then its indented `Modes:` line,
/// where `[Mode]` marks the active one and `'Two Words'` is quoted. Modes that `valid_mode` refuses are skipped.
pub fn parse_devices(text: &str) -> Vec<DetectedDevice> {
    let mut found = Vec::new();
    // The header a `Modes:` line belongs to; None after a line that is not a usable header.
    let mut current = None;
    for line in text.lines() {
        if line.starts_with(char::is_whitespace) {
            if let (Some(i), Some(list)) = (current, line.trim().strip_prefix("Modes:")) {
                let dev: &mut DetectedDevice = &mut found[i];
                dev.modes = parse_modes(list);
            }
            continue;
        }
        current = None;
        let Some((num, name)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) || name.is_empty() {
            continue;
        }
        let Ok(index) = num.parse::<u8>() else {
            continue;
        };
        current = Some(found.len());
        found.push(DetectedDevice {
            index,
            name: name.to_owned(),
            modes: Vec::new(),
        });
    }
    found
}

fn parse_modes(list: &str) -> Vec<String> {
    let mut modes = Vec::new();
    let mut rest = list.trim_start();
    while !rest.is_empty() {
        let (token, after) = if let Some(quoted) = rest.strip_prefix("['") {
            quoted.split_once("']").unwrap_or((quoted, ""))
        } else if let Some(quoted) = rest.strip_prefix('\'') {
            quoted.split_once('\'').unwrap_or((quoted, ""))
        } else {
            rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
        };
        let name = token.trim_matches(['[', ']', '\'']);
        if let Ok(mode) = valid_mode(name) {
            modes.push(mode);
        }
        rest = after.trim_start();
    }
    modes
}

/// The installed `openrgb.exe`, from the two fixed folders only. A link is not accepted.
fn locate() -> Result<PathBuf, String> {
    let roots = [
        std::env::var_os("ProgramFiles")
            .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from),
        std::env::var_os("ProgramFiles(x86)")
            .map_or_else(|| PathBuf::from(r"C:\Program Files (x86)"), PathBuf::from),
    ];
    roots
        .iter()
        .map(|r| r.join("OpenRGB").join("openrgb.exe"))
        .find(|p| {
            // The folder must be a real folder too: a junction there would send the exe anywhere.
            let folder_ok = p
                .parent()
                .and_then(|d| std::fs::symlink_metadata(d).ok())
                .is_some_and(|m| {
                    m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                });
            folder_ok && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
        })
        .ok_or_else(|| NOT_INSTALLED.to_owned())
}

struct Proc {
    child: Child,
    output: std::sync::mpsc::Receiver<Vec<u8>>,
}

impl Run for Proc {
    fn poll(&mut self) -> Option<Result<(), String>> {
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => {
                let raw = self
                    .output
                    .recv_timeout(Duration::from_millis(500))
                    .unwrap_or_default();
                let text = String::from_utf8_lossy(&raw);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    crate::system::log::info(&format!("rgb: openrgb output: {trimmed}"));
                }
                if let Some(err) = first_cli_error(trimmed) {
                    return Some(Err(err));
                }
                if status.success() {
                    Some(Ok(()))
                } else {
                    Some(Err(match status.code() {
                        Some(code) => format!("OpenRGB exited with code {code}"),
                        None => "OpenRGB exited without a code".to_owned(),
                    }))
                }
            }
            Err(e) => Some(Err(format!("cannot check OpenRGB: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn one(index: u8, mode: &str, color: &str, brightness: u8) -> DeviceApply {
        DeviceApply {
            index,
            mode: mode.into(),
            color: color.into(),
            brightness,
        }
    }

    #[test]
    fn profile_runs_the_file_only() {
        let action = RgbAction::Profile(PathBuf::from(r"C:\data\a.orp"));
        assert_eq!(
            build_args(&action),
            os(&["--noautoconnect", "--profile", r"C:\data\a.orp"])
        );
    }

    #[test]
    fn all_devices_set_mode_colour_and_brightness() {
        let action = RgbAction::All {
            mode: "static".into(),
            color: "3ECF8E".into(),
            brightness: 80,
        };
        assert_eq!(
            build_args(&action),
            os(&[
                "--noautoconnect",
                "--mode",
                "static",
                "--color",
                "32A672",
                "--brightness",
                "100"
            ])
        );
    }

    #[test]
    fn off_omits_colour_and_brightness() {
        let action = RgbAction::All {
            mode: "Off".into(),
            color: "3ECF8E".into(),
            brightness: 80,
        };
        assert_eq!(
            build_args(&action),
            os(&["--noautoconnect", "--mode", "Off"])
        );
    }

    #[test]
    fn colorless_modes_omit_colour_and_keep_brightness() {
        let action = RgbAction::All {
            mode: "Rainbow".into(),
            color: "3ECF8E".into(),
            brightness: 60,
        };
        assert_eq!(
            build_args(&action),
            os(&["--noautoconnect", "--mode", "Rainbow", "--brightness", "60"])
        );
    }

    #[test]
    fn each_device_chains_its_own_settings() {
        let action = RgbAction::PerDevice(vec![
            one(0, "static", "FF0000", 100),
            one(2, "Off", "000000", 0),
            one(3, "Breathing", "00FF00", 40),
        ]);
        assert_eq!(
            build_args(&action),
            os(&[
                "--noautoconnect",
                "--device",
                "0",
                "--mode",
                "static",
                "--color",
                "FF0000",
                "--brightness",
                "100",
                "--device",
                "2",
                "--mode",
                "Off",
                "--device",
                "3",
                "--mode",
                "Breathing",
                "--color",
                "006600",
                "--brightness",
                "100",
            ])
        );
    }

    #[test]
    fn scale_color_and_cli_error_detection_work() {
        assert_eq!(scale_color("FFFFFF", 100), "FFFFFF");
        assert_eq!(scale_color("FFFFFF", 50), "808080");
        assert_eq!(scale_color("3ECF8E", 0), "000000");
        assert_eq!(first_cli_error("Profile loaded successfully\n"), None);
        assert_eq!(
            first_cli_error("Error: Mode 'static' not available for device 'ROG OMNI RECEIVER'\n"),
            Some("Error: Mode 'static' not available for device 'ROG OMNI RECEIVER'".into())
        );
        assert_eq!(
            first_cli_error("Wrong number of colors specified for mode Color Pulse\n"),
            Some("Wrong number of colors specified for mode Color Pulse".into())
        );
    }

    #[test]
    fn parses_every_controller_with_its_modes() {
        let text = "0: ASUS TUF GAMING B850M-PLUS WIFI\r\n  Type: Motherboard\r\n  Modes: [Direct] Off Static Breathing 'Spectrum Cycle' Rainbow\r\n  LEDs:\r\n1: Corsair Vengeance\n  Modes: Static --evil 'Pulse Wave' Off\n";
        let found = parse_devices(text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].index, 0);
        assert_eq!(found[0].name, "ASUS TUF GAMING B850M-PLUS WIFI");
        assert_eq!(
            found[0].modes,
            [
                "Direct",
                "Off",
                "Static",
                "Breathing",
                "Spectrum Cycle",
                "Rainbow"
            ]
        );
        assert_eq!(found[1].name, "Corsair Vengeance");
        assert_eq!(
            found[1].modes,
            ["Static", "Pulse Wave", "Off"],
            "--evil skipped"
        );
    }

    #[test]
    fn a_modes_line_without_a_header_belongs_to_nothing() {
        assert!(parse_devices("  Modes: Static\n").is_empty());
        assert!(parse_devices("x: Not a number\n  Modes: Static\n").is_empty());
    }

    #[test]
    fn detects_only_unconfigured_zero_led_addressable_zones() {
        let text = concat!(
            "0: Corsair Vengeance RGB DDR5\n",
            "  Zones: 'Corsair DRAM'\n",
            "  LEDs: 'Corsair DRAM LED 1'\n",
            "2: ASUS TUF GAMING B850M-PLUS WIFI\n",
            "  Zones: 'Addressable RGB Header 1' 'Addressable RGB Header 2' 'Aura Mainboard'\n",
            "  LEDs: 'addressable rgb header 1, LED 1' 'Aura Mainboard, LED 1'\n",
            "3: ROG OMNI RECEIVER\n",
            "  Zones: 'Mouse'\n",
        );
        assert_eq!(parse_empty_addressable_zones(text), vec![(2, 1)]);
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// The outcome the next poll reports, once. `None` keeps the run going.
    pub type End = Arc<Mutex<Option<Result<(), String>>>>;

    /// Records each start and each device scan, and gives runs that end when the test says so.
    #[derive(Clone, Default)]
    pub struct FakeBackend {
        pub starts: Arc<Mutex<Vec<RgbAction>>>,
        pub end: End,
        pub lists: Arc<Mutex<u32>>,
        pub detected: Arc<Mutex<Vec<DetectedDevice>>>,
        pub fail_list: Arc<Mutex<Option<String>>>,
    }

    impl Backend for FakeBackend {
        fn start(&self, action: &RgbAction) -> Result<Box<dyn Run>, String> {
            self.starts.lock().unwrap().push(action.clone());
            Ok(Box::new(FakeRun(self.end.clone())))
        }

        fn list_devices(&self) -> Result<Vec<DetectedDevice>, String> {
            *self.lists.lock().unwrap() += 1;
            if let Some(e) = self.fail_list.lock().unwrap().clone() {
                return Err(e);
            }
            Ok(self.detected.lock().unwrap().clone())
        }
    }

    pub struct FakeRun(End);

    impl Run for FakeRun {
        fn poll(&mut self) -> Option<Result<(), String>> {
            self.0.lock().unwrap().take()
        }
    }
}
