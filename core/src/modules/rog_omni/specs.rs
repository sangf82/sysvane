// Derived from GPL-3.0 upstream protocol definitions (approved under D-7):
// - ferloom/Wireless-Device-Battery-Monitor @ de3c4573cb48dab4ce157c938f5db15e18f96f27
//   src/drivers/rog_omni.rs (GPL-3.0)
// - seerge/g-helper @ ddece35f5cb3b19b46ad88db1e06d3db036f511f
//   app/Peripherals/PeripheralsProvider.cs, Mouse/AsusMouse.cs, Mouse/Models/KerisIIAce.cs,
//   Keyboard/AsusKeyboard.cs, Keyboard/Models/Azoth.cs (GPL-3.0)
// See THIRD-PARTY-NOTICES.md at the repository root for full attribution.

//! Static model specs and strictly read-only per-collection HID allowlists for the ASUS ROG Omni
//! Receiver (`0B05:1ACE`). Every rule enforces exact `prefix` **and** exact `max_len == prefix.len()`
//! and cites an exact upstream file, pinned commit SHA, and line range.
//!
//! Splitting `SPECS` into 3 `DeviceSpec` entries (one per `MI_02` vendor collection) enforces both
//! `usage_page` and report-ID-scoped allowlist right inside `HidEnumerator::open()`.
//!
//! Write commands (`0x51`, `0x50`, OLED `0x61`/`0x63`/`0x68`/`0x69`) are intentionally omitted
//! from all production allowlists. Firmware update, pairing, unpairing, and reset opcodes are never
//! included anywhere in this driver.

use crate::modules::device::CapabilityKind;
use crate::modules::hid::{HidAllowlist, HidCommandRule, HidReportKind};
use crate::modules::registry::{DeviceSpec, MatchRule};

pub const RECEIVER_VID: u16 = 0x0B05;
pub const RECEIVER_PID: u16 = 0x1ACE;

/// Paired product ID for the ROG Azoth keyboard on the Omni Receiver.
/// Source: g-helper `PeripheralsProvider.cs:772`, Wireless-Device-Battery-Monitor `rog_omni.rs:54`.
pub const PID_AZOTH: u16 = 0x1A85;

/// Paired product IDs for the ROG Keris II Ace mouse on the Omni Receiver.
/// Source: g-helper `PeripheralsProvider.cs:805`, Wireless-Device-Battery-Monitor `rog_omni.rs:46`.
pub const PID_KERIS_II_ACE_A: u16 = 0x1B1A;
pub const PID_KERIS_II_ACE_B: u16 = 0x1B18;

/// Collection usage pages on `MI_02`.
pub const COL_PAIRS_USAGE_PAGE: u16 = 0xFF02;
pub const COL_KEYBOARD_USAGE_PAGE: u16 = 0xFF00;
pub const COL_MOUSE_USAGE_PAGE: u16 = 0xFF01;
pub const COL_USAGE: u16 = 0x0001;

/// Keris II Ace hardware limits (`g-helper` `KerisIIAce.cs:14-95`, `AsusMouse.cs:1346-1369`).
pub const KERIS_DPI_MIN: i64 = 100;
pub const KERIS_DPI_MAX: i64 = 42_000;
pub const KERIS_DPI_STEP: i64 = 50;
pub const KERIS_DPI_PROFILE_COUNT: usize = 4;
pub const KERIS_LOW_BATTERY_MAX: i64 = 50;
pub const KERIS_LOW_BATTERY_STEP: i64 = 10;

/// Read-only rules for `mi_02&col01` (report ID `0x01`, usage page `0xFF02`): pair list only.
pub const COL1_READ_ONLY_RULES: &[HidCommandRule] = &[HidCommandRule {
    kind: HidReportKind::Output,
    prefix: &[0x01, 0xA0, 0x00, 0x00],
    min_len: 4,
    max_len: 4,
    read_query: true,
    source: "ferloom/Wireless-Device-Battery-Monitor@de3c4573cb48dab4ce157c938f5db15e18f96f27 src/drivers/rog_omni.rs:79-82; seerge/g-helper@ddece35f5cb3b19b46ad88db1e06d3db036f511f app/Peripherals/PeripheralsProvider.cs:674",
}];

/// Read-only rules for `mi_02&col02` (report ID `0x02`, usage page `0xFF00`): keyboard power only.
pub const COL2_READ_ONLY_RULES: &[HidCommandRule] = &[HidCommandRule {
    kind: HidReportKind::Output,
    prefix: &[0x02, 0x12, 0x01],
    min_len: 3,
    max_len: 3,
    read_query: true,
    source: "ferloom/Wireless-Device-Battery-Monitor@de3c4573cb48dab4ce157c938f5db15e18f96f27 src/drivers/rog_omni.rs:83-86; seerge/g-helper@ddece35f5cb3b19b46ad88db1e06d3db036f511f app/Peripherals/Keyboard/AsusKeyboard.cs:409-445",
}];

/// Read-only rules for `mi_02&col03` (report ID `0x03`, usage page `0xFF01`): mouse queries only.
pub const COL3_READ_ONLY_RULES: &[HidCommandRule] = &[
    // Mouse battery + charging + sleep timeout + low-battery warning
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x03, 0x12, 0x07],
        min_len: 3,
        max_len: 3,
        read_query: true,
        source: "ferloom/Wireless-Device-Battery-Monitor@de3c4573cb48dab4ce157c938f5db15e18f96f27 src/drivers/rog_omni.rs:87-90; seerge/g-helper@ddece35f5cb3b19b46ad88db1e06d3db036f511f app/Peripherals/Mouse/AsusMouse.cs:782-824",
    },
    // Mouse active profile & active DPI profile (`response[12]` is 1..=4)
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x03, 0x12, 0x00],
        min_len: 3,
        max_len: 3,
        read_query: true,
        source: "seerge/g-helper@ddece35f5cb3b19b46ad88db1e06d3db036f511f app/Peripherals/Mouse/AsusMouse.cs:917-951",
    },
    // Mouse Omni Booster capability check
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x03, 0x7D, 0x20, 0x02],
        min_len: 4,
        max_len: 4,
        read_query: true,
        source: "seerge/g-helper@ddece35f5cb3b19b46ad88db1e06d3db036f511f app/Peripherals/PeripheralsProvider.cs:709-712",
    },
    // Mouse polling rate query
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x03, 0x12, 0x04, 0x00],
        min_len: 4,
        max_len: 4,
        read_query: true,
        source: "seerge/g-helper@ddece35f5cb3b19b46ad88db1e06d3db036f511f app/Peripherals/Mouse/AsusMouse.cs:1063-1066,1081-1114,1142",
    },
    // Mouse XY DPI table query (Keris II Ace has HasXYDPI() == true)
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x03, 0x12, 0x04, 0x02],
        min_len: 4,
        max_len: 4,
        read_query: true,
        source: "seerge/g-helper@ddece35f5cb3b19b46ad88db1e06d3db036f511f app/Peripherals/Mouse/AsusMouse.cs:1414-1422,1447-1468,1497; Models/KerisIIAce.cs:57-60",
    },
    // Mouse logo lighting query (default SupportedLightingZones = [Logo])
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x03, 0x12, 0x03, 0x00],
        min_len: 4,
        max_len: 4,
        read_query: true,
        source: "seerge/g-helper@ddece35f5cb3b19b46ad88db1e06d3db036f511f app/Peripherals/Mouse/AsusMouse.cs:1994-1997,2055-2065,2092-2126",
    },
];

pub const SPEC_COL1_PAIRS: DeviceSpec = DeviceSpec {
    id: "asus-rog-omni-1ace-col1",
    vendor: "ASUS",
    model: "ROG Omni Receiver",
    match_rule: MatchRule::Hid {
        vid: RECEIVER_VID,
        pid: RECEIVER_PID,
        usage_page: Some(COL_PAIRS_USAGE_PAGE),
        usage: Some(COL_USAGE),
        interface: Some(2),
    },
    capabilities: &[
        CapabilityKind::Keyboard,
        CapabilityKind::Mouse,
        CapabilityKind::Battery,
    ],
    allowlist: HidAllowlist::new(COL1_READ_ONLY_RULES),
};

pub const SPEC_COL2_KEYBOARD: DeviceSpec = DeviceSpec {
    id: "asus-rog-omni-1ace-col2",
    vendor: "ASUS",
    model: "ROG Omni Receiver (Keyboard)",
    match_rule: MatchRule::Hid {
        vid: RECEIVER_VID,
        pid: RECEIVER_PID,
        usage_page: Some(COL_KEYBOARD_USAGE_PAGE),
        usage: Some(COL_USAGE),
        interface: Some(2),
    },
    capabilities: &[CapabilityKind::Keyboard, CapabilityKind::Battery],
    allowlist: HidAllowlist::new(COL2_READ_ONLY_RULES),
};

pub const SPEC_COL3_MOUSE: DeviceSpec = DeviceSpec {
    id: "asus-rog-omni-1ace-col3",
    vendor: "ASUS",
    model: "ROG Omni Receiver (Mouse)",
    match_rule: MatchRule::Hid {
        vid: RECEIVER_VID,
        pid: RECEIVER_PID,
        usage_page: Some(COL_MOUSE_USAGE_PAGE),
        usage: Some(COL_USAGE),
        interface: Some(2),
    },
    capabilities: &[CapabilityKind::Mouse, CapabilityKind::Battery],
    allowlist: HidAllowlist::new(COL3_READ_ONLY_RULES),
};

/// All three per-collection specs registered in `Registry`. `bus.open(info, spec)` verifies the
/// exact `usage_page`, `usage`, `interface`, and report-ID allowlist on every handle independently.
pub const SPECS: &[DeviceSpec] = &[SPEC_COL1_PAIRS, SPEC_COL2_KEYBOARD, SPEC_COL3_MOUSE];

/// Supported paired peripherals scoped strictly to the two models requested and verified in source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportedModel {
    Azoth,
    KerisIIAce,
}

impl SupportedModel {
    pub fn from_pid(pid: u16) -> Option<Self> {
        match pid {
            PID_AZOTH => Some(Self::Azoth),
            PID_KERIS_II_ACE_A | PID_KERIS_II_ACE_B => Some(Self::KerisIIAce),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Azoth => "ROG Azoth",
            Self::KerisIIAce => "ROG Keris II Ace",
        }
    }

    pub fn model_name(self) -> &'static str {
        match self {
            Self::Azoth => "ROG Azoth (OMNI)",
            Self::KerisIIAce => "ROG Keris II Ace (OMNI)",
        }
    }

    pub fn is_keyboard(self) -> bool {
        matches!(self, Self::Azoth)
    }

    pub fn is_mouse(self) -> bool {
        matches!(self, Self::KerisIIAce)
    }

    /// Capabilities declared in production read-only mode.
    /// `CapabilityKind::Lighting` is omitted because Azoth has no RGB read command in G-Helper and
    /// `wire::RgbDevice` has no `read_only` flag yet (so exporting clickable mouse RGB would fail).
    pub fn capabilities(self) -> &'static [CapabilityKind] {
        match self {
            Self::Azoth => &[CapabilityKind::Keyboard, CapabilityKind::Battery],
            Self::KerisIIAce => &[CapabilityKind::Mouse, CapabilityKind::Battery],
        }
    }
}
