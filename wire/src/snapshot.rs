use crate::command::{ControlId, ControlValue, DeviceId};
use crate::id::SettingKey;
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
    /// Wireless peripheral batteries reported by device modules. Empty when none are available.
    pub batteries: Vec<BatteryDevice>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum DeviceStatus {
    Ok,
    /// The last command failed or the module stopped answering; `Device::error` says why.
    Failed,
}

/// Capabilities a device driver can declare (D-6). Shared across `wire` and `core`.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "snake_case")]
pub enum DeviceCapability {
    Lighting,
    Fan,
    Display,
    Keyboard,
    Mouse,
    Headset,
    Lcd,
    Battery,
}

/// Current link/power state of a physical or paired logical device.
#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    #[default]
    Online,
    Sleeping,
    Disconnected,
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
    /// Fan only: monitored fan headers and their read-only state. Empty for other devices.
    pub fans: Vec<FanHeader>,
    /// Capabilities declared by this device or paired logical child.
    #[serde(default)]
    pub capabilities: Vec<DeviceCapability>,
    /// Link/power state of this device (for wireless peripherals/receivers).
    #[serde(default)]
    pub connection: ConnectionState,
    /// True when this device's identity stays stable across restarts and port moves.
    #[serde(default)]
    pub stable: bool,
    /// Parent device when this entry is a paired logical child (for example, a mouse behind a receiver).
    #[serde(default)]
    pub parent: Option<DeviceId>,
}

/// RGB only: one controller listed by OpenRGB, with its saved per-device setting and optional zone detail.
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
    /// Effect speed 0 to 100 when supported by the active mode.
    pub speed: Option<u8>,
    /// Effect direction when supported by the active mode.
    pub direction: Option<RgbDirection>,
    /// Capabilities declared for each mode in `modes`. Empty when not reported by the backend.
    pub mode_caps: Vec<RgbModeCaps>,
    /// Per-zone lighting configurations. Empty for single-zone or legacy scans.
    pub zones: Vec<RgbZone>,
}

/// Direction of an animated RGB effect.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum RgbDirection {
    Forward,
    Backward,
    Left,
    Right,
    Up,
    Down,
    Clockwise,
    CounterClockwise,
}

/// Which controls a given RGB mode accepts on a device.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct RgbModeCaps {
    /// Mode name matching an entry in `RgbDevice::modes`.
    pub mode: String,
    pub color: bool,
    pub speed: bool,
    pub direction: bool,
    pub brightness: bool,
    /// True when this mode can be configured independently per zone.
    pub per_zone: bool,
}

/// Per-zone RGB setting inside an `RgbDevice`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct RgbZone {
    pub index: u8,
    pub name: String,
    pub led_count: u16,
    pub mode: String,
    /// 6-digit uppercase hex RGB (`RRGGBB`), e.g. `"3ECF8E"`.
    pub color: String,
    /// Effect speed 0 to 100 when supported by the zone's active mode.
    pub speed: Option<u8>,
    /// Effect direction when supported by the zone's active mode.
    pub direction: Option<RgbDirection>,
    /// 0 to 100.
    pub brightness: u8,
}

/// Type of wireless peripheral reporting battery state.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum BatteryKind {
    Keyboard,
    Mouse,
    Headset,
    Controller,
    Other,
}

/// How the battery-reporting peripheral connects to the PC.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionKind {
    /// Dedicated 2.4 GHz dongle or receiver (e.g. ROG Omni Receiver).
    Wireless24,
    Bluetooth,
    Wired,
    Unknown,
}

/// Battery link/read state. Distinguishes `Unreadable` from a genuine `Ok` with `percent: Some(0)`.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum BatteryStatus {
    Ok,
    Sleeping,
    Disconnected,
    Unreadable,
}

/// Battery reading for one wireless device. `percent: None` means unavailable/unreadable; `Some(0)` is 0%.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct BatteryDevice {
    pub id: String,
    pub name: String,
    pub kind: BatteryKind,
    pub connection: ConnectionKind,
    pub status: BatteryStatus,
    /// 0 to 100 when readable or last known (e.g. while sleeping). `None` when unreadable/never read.
    pub percent: Option<u8>,
    /// `None` when charging state cannot be determined.
    pub charging: Option<bool>,
    /// Unix timestamp in seconds when `percent`/`charging` was last read. `None` if never read.
    pub read_at_s: Option<u64>,
    /// Low-battery warning threshold (1 to 50).
    pub low_threshold_pct: u8,
}

/// What a fan header is for. Closed: unknown kinds are rejected.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum FanKind {
    Pump,
    CpuFan,
    ChassisFan,
}

/// Who owns a fan header now.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum FanMode {
    /// BIOS Q-Fan (or any firmware curve) owns the header.
    Bios,
    /// Software owns the header.
    Manual,
}

/// Temperature sensor driving a fan curve.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum FanTempSource {
    Cpu,
    Gpu,
    Motherboard,
    Coolant,
    Unknown,
}

/// Fan profile preset name. Ownership (`bios` vs `manual`) lives on `FanMode`.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum FanProfile {
    Silent,
    Standard,
    Turbo,
    FullSpeed,
}

/// One validated `(temp_c, duty_pct)` point on a fan curve.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct FanCurvePoint {
    /// 20.0 to 100.0 °C, strictly increasing across a curve.
    pub temp_c: f32,
    /// `min_duty_pct..=100`, non-decreasing across a curve.
    pub duty_pct: u8,
}

/// One fan header on a board or controller. Read-only in this protocol version.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct FanHeader {
    pub id: u8,
    pub name: String,
    pub kind: FanKind,
    /// Measured fan speed in RPM; `None` when unreadable.
    pub rpm: Option<u32>,
    /// Current duty percentage (`0..=100`); `None` when unreadable.
    pub duty_pct: Option<u8>,
    /// `None` when ownership cannot be read from hardware.
    pub mode: Option<FanMode>,
    pub temp_source: FanTempSource,
    /// Hard minimum duty percentage enforced by the core for `kind`.
    pub min_duty_pct: u8,
    /// `None` when no preset is known or readable from hardware.
    pub profile: Option<FanProfile>,
    /// Multi-point curve (empty when BIOS-owned with no software curve, else 2..=8 points).
    pub curve: Vec<FanCurvePoint>,
    /// Reason writes are refused (e.g. read-only build). `None` only when writable.
    pub write_denied_reason: Option<String>,
}

/// A generic setting descriptor: either a monitor VCP setting (`code > 0`, `key: None`, controlled via
/// `ControlId::Vcp(code)`) or a peripheral setting (`code: 0`, `key: Some(k)`, controlled via
/// `ControlId::Setting(k)`). Its current value lives in `Device.controls`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Extra {
    pub code: u8,
    /// Stable key for `ControlId::Setting(key)`; `None` for VCP monitor extras.
    #[serde(default)]
    pub key: Option<SettingKey>,
    /// English key such as `sharpness` or `sidetone`; the UI translates it.
    pub label: String,
    pub kind: ExtraKind,
    /// List (monitor VCP): the raw values the monitor declares, in its order. Empty for a range/toggle.
    pub values: Vec<u16>,
    /// List (peripheral setting): allowed text choices (e.g. `["flat", "bass"]` or `["125", "1000"]`).
    #[serde(default)]
    pub choices: Vec<String>,
    /// Range bounds and step (inclusive). `None` when not a ranged peripheral setting.
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub step: Option<i64>,
    /// Optional unit shown in UI (`"%"`, `"min"`, `"DPI"`, `"Hz"`).
    #[serde(default)]
    pub unit: Option<String>,
    /// True when the setting is displayed only; core refuses writes targeting it.
    #[serde(default)]
    pub read_only: bool,
}

impl Extra {
    /// Monitor VCP extra controlled via `ControlId::Vcp(code)`.
    pub fn vcp(code: u8, label: impl Into<String>, kind: ExtraKind, values: Vec<u16>) -> Self {
        Self {
            code,
            key: None,
            label: label.into(),
            kind,
            values,
            choices: Vec::new(),
            min: None,
            max: None,
            step: None,
            unit: None,
            read_only: false,
        }
    }

    /// Boolean peripheral setting controlled via `ControlId::Setting(key)`.
    pub fn toggle(key: SettingKey, label: impl Into<String>, read_only: bool) -> Self {
        Self {
            code: 0,
            key: Some(key),
            label: label.into(),
            kind: ExtraKind::Toggle,
            values: Vec::new(),
            choices: Vec::new(),
            min: None,
            max: None,
            step: None,
            unit: None,
            read_only,
        }
    }

    /// Ranged integer peripheral setting controlled via `ControlId::Setting(key)`.
    pub fn range(
        key: SettingKey,
        label: impl Into<String>,
        min: i64,
        max: i64,
        step: i64,
        unit: Option<&str>,
        read_only: bool,
    ) -> Self {
        Self {
            code: 0,
            key: Some(key),
            label: label.into(),
            kind: ExtraKind::Range,
            values: Vec::new(),
            choices: Vec::new(),
            min: Some(min),
            max: Some(max),
            step: Some(step.max(1)),
            unit: unit.map(str::to_owned),
            read_only,
        }
    }

    /// Enumerated text peripheral setting controlled via `ControlId::Setting(key)`.
    pub fn list(
        key: SettingKey,
        label: impl Into<String>,
        choices: Vec<String>,
        unit: Option<&str>,
        read_only: bool,
    ) -> Self {
        Self {
            code: 0,
            key: Some(key),
            label: label.into(),
            kind: ExtraKind::List,
            values: Vec::new(),
            choices,
            min: None,
            max: None,
            step: None,
            unit: unit.map(str::to_owned),
            read_only,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum ExtraKind {
    /// Control value is an integer (0..=100 for VCP, or `min..=max` stepped by `step` for peripheral settings).
    Range,
    /// Control value is one of `values` (VCP) or `choices` (peripheral settings).
    List,
    /// Control value is a boolean (`true` / `false`).
    Toggle,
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
    pub data_dir_error: Option<String>,
    pub quarantined_data_dir: Option<String>,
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
