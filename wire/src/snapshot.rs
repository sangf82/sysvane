use crate::command::{ControlId, ControlValue, DeviceId};
use serde::{Deserialize, Serialize};

/// Everything one tick sends to the UI. A reading that cannot be taken is `None`, never a guessed value.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Snapshot {
    pub protocol: u32,
    pub host: Host,
    pub cpu: Cpu,
    pub mem: Mem,
    pub disks: Vec<Disk>,
    pub nets: Vec<Net>,
    /// All detected GPUs (discrete first, then integrated). Empty when none is readable.
    pub gpus: Vec<Gpu>,
    /// Empty when no sensor is readable.
    pub temps: Vec<Temp>,
    /// The busiest ones, the most CPU first.
    pub processes: Vec<Proc>,
    /// What the core controls: itself and, later, device modules.
    pub devices: Vec<Device>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum DeviceStatus {
    Ok,
    /// The last command failed or the module stopped answering; `Device::error` says why.
    Failed,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Device {
    pub id: DeviceId,
    /// What the user sees, such as "AL258Q · Display 2". Empty for the core and the fake device.
    pub name: String,
    /// Device model name when separate from `name` (e.g., "Levita Vision" for the cooler LCD).
    pub model: Option<String>,
    pub status: DeviceStatus,
    pub error: Option<String>,
    pub controls: Vec<Control>,
    /// Profiles `ControlId::Profile` can apply, built-in first.
    pub profiles: Vec<String>,
    /// Display modes `ControlId::DisplayMode` accepts, best first. Empty for devices without one.
    pub modes: Vec<String>,
    /// Colour presets (MCCS 1..=13) `ControlId::ColorPreset` lists. Empty: the device lists none.
    pub presets: Vec<u16>,
    /// Monitor settings the capability scan found beyond the named controls, set with `ControlId::Vcp(code)`.
    pub extras: Vec<Extra>,
    /// LCD only: the cards of the shown theme, in the order `ControlId::MoveCard` numbers them. At most 32.
    pub cards: Vec<LcdCard>,
    /// A command or read is running on the device now, such as a profile being written.
    pub busy: bool,
    /// RGB only: the controllers OpenRGB listed at the last scan. Empty for other devices.
    pub rgb_devices: Vec<RgbDevice>,
}

/// RGB only: one controller listed by OpenRGB, with its saved per-device setting.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct RgbDevice {
    pub index: u8,
    pub name: String,
    /// Mode names this controller declares (e.g. "Static", "Off", "Breathing").
    pub modes: Vec<String>,
    pub mode: String,
    /// 6-digit uppercase hex RGB (`RRGGBB`), e.g. `"3ECF8E"`.
    pub color: String,
    /// 0 to 100.
    pub brightness: u8,
}

/// A generic monitor setting: its value is the `Control` with id `Vcp(code)`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Extra {
    pub code: u8,
    /// English key such as `sharpness`; the UI translates it.
    pub label: String,
    pub kind: ExtraKind,
    /// List: the raw values the monitor declares, in its order. Empty for a range.
    pub values: Vec<u16>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum ExtraKind {
    /// The control value is 0 to 100, a percentage of the monitor's maximum.
    Range,
    /// The control value is one of `values`.
    List,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Control {
    pub id: ControlId,
    pub value: ControlValue,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Host {
    pub name: String,
    pub os_version: String,
    pub kernel: String,
    pub arch: String,
    pub uptime_s: u64,
    pub processes: u32,
    pub threads: u32,
    pub handles: u32,
    pub admin: bool,
    pub core_version: String,
    pub pawnio: bool,
    pub log_dir: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Cpu {
    pub name: String,
    pub vendor: String,
    pub logical: usize,
    pub physical: Option<usize>,
    pub usage: f32,
    pub cores: Vec<f32>,
    /// Effective clock including boost.
    pub mhz: Option<u64>,
    pub base_mhz: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Mem {
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub cached: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub commit_used: u64,
    pub commit_limit: u64,
    pub paged_pool: u64,
    pub nonpaged_pool: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Disk {
    pub mount: String,
    pub name: String,
    pub fs: String,
    pub kind: String,
    pub removable: bool,
    pub used: u64,
    pub total: u64,
    pub read_bps: u64,
    pub write_bps: u64,
    pub active_pct: Option<f32>,
    pub resp_ms: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Net {
    pub name: String,
    pub mac: String,
    pub ips: Vec<String>,
    pub mtu: u64,
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub rx_total: u64,
    pub tx_total: u64,
}

/// What a temperature reading belongs to, so the UI never has to guess from the label.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum TempKind {
    /// The CPU package (Tctl).
    Cpu,
    /// One core complex die.
    Ccd,
    Sensor,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Temp {
    pub label: String,
    pub celsius: f32,
    pub kind: TempKind,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub ppid: Option<u32>,
    pub name: String,
    pub user: Option<String>,
    /// Percent of the whole CPU, like Task Manager (not per core).
    pub cpu: f32,
    pub mem: u64,
    pub virt: u64,
    pub read_bps: u64,
    pub write_bps: u64,
    /// Seconds since the Unix epoch, and the seconds since then.
    pub start: Option<u64>,
    pub run_s: Option<u64>,
    pub exe: Option<String>,
    pub cmd: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Gpu {
    pub name: String,
    pub vendor: String,
    pub integrated: bool,
    pub driver: Option<String>,
    pub util: u32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub temp_c: Option<u32>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    pub clock_gr_mhz: Option<u32>,
    pub clock_mem_mhz: Option<u32>,
    pub fan_pct: Option<u32>,
    pub fan_rpm: Option<u32>,
    pub enc_util: Option<u32>,
    pub dec_util: Option<u32>,
    pub pcie_gen: Option<u32>,
    pub pcie_width: Option<u32>,
}

/// One overlay card of the LCD theme on screen, so the UI can place a drag handle at its true position.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct LcdCard {
    /// `value`, `text`, `clock`, `date` or `weekday`.
    pub kind: String,
    pub x: i32,
    pub y: i32,
    pub size: u32,
    /// Drawn width and height in panel pixels, measured with the font the renderer draws with; for a value card
    /// the current string, so it follows the digits. 0 when not known yet.
    pub w: u32,
    pub h: u32,
    /// The text, or for a value card its source such as `cpu_usage`. At most 24 characters.
    pub label: String,
}
