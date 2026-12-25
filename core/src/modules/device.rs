//! Core device framework types: capabilities, connection state, logical child devices (for wireless
//! receivers carrying paired peripherals), and flat capability snapshots.

use sysvane_wire::{BatteryDevice, Extra, FanHeader, LcdCard, RgbDevice};
pub use sysvane_wire::{ConnectionState, DeviceCapability as CapabilityKind, StableId};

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
    /// Per-child RGB controllers (e.g. lighting on a paired keyboard or mouse).
    pub rgb_devices: Vec<RgbDevice>,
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
