//! Core device framework types: capabilities, connection state, logical child devices (for wireless
//! receivers carrying paired peripherals), and flat capability snapshots.

pub use sysvane_wire::StableId;
use sysvane_wire::{BatteryDevice, Extra, FanHeader, LcdCard, RgbDevice};

/// Capabilities a device driver can declare (D-6). Shared services and safety gates key off these
/// rather than vendor or driver names.
#[allow(dead_code)] // shortcut: Keyboard/Mouse/Headset/Battery used by incoming ROG & SteelSeries drivers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CapabilityKind {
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
#[allow(dead_code)] // shortcut: Sleeping/Disconnected used by incoming wireless drivers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConnectionState {
    #[default]
    Online,
    Sleeping,
    Disconnected,
}

/// A logical device owned by a parent `Host` thread (for example, a paired keyboard or mouse behind
/// a single ROG Omni Receiver USB handle). Published in `Snapshot.devices` with `parent: Some(parent_id)`
/// and addressed directly via `DeviceId::Id(stable_id)`.
#[derive(Clone, Debug, PartialEq)]
pub struct LogicalDevice {
    pub stable_id: StableId,
    pub stable: bool,
    pub name: String,
    pub model: Option<String>,
    pub capabilities: &'static [CapabilityKind],
    pub connection: ConnectionState,
    /// Declared generic settings for this child device (`ControlId::Setting(key)`).
    pub extras: Vec<Extra>,
    /// Current control values for this child device (e.g. `Control { id: Setting("dpi"), value }`).
    pub controls: Vec<sysvane_wire::Control>,
}

/// Flat capability-grouped snapshot emitted by a `DeviceDriver` after each job/tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CapabilitySnapshot {
    pub profiles: Vec<String>,
    pub modes: Vec<String>,
    pub presets: Vec<u16>,
    pub extras: Vec<Extra>,
    pub cards: Vec<LcdCard>,
    pub lighting: Vec<RgbDevice>,
    pub fans: Vec<FanHeader>,
    pub batteries: Vec<BatteryDevice>,
}
