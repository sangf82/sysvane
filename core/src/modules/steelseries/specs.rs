// Based on Sapd/HeadsetControl (GPL-3.0-or-later)
// Repository: https://github.com/Sapd/HeadsetControl
// Commit: 580e62d43a1f6bb9be0c2f90a589fc68a2ae6c25
// License: GNU General Public License v3.0 (see COPYING in this directory).

//! Declarative `DeviceSpec` and `HidAllowlist` for SteelSeries Arctis Nova 3P Wireless.
//!
//! Safety: the production `SPECS` table uses `READ_ONLY_ALLOWLIST` (only `[0x00, 0xB0]`).
//! Write commands are allowlisted ONLY in `#[cfg(test)] FULL_TEST_ALLOWLIST` for fake-device tests
//! until the owner explicitly approves the first real hardware write.

use super::protocol::{
    CONTROL_INTERFACE, CONTROL_USAGE_ID, CONTROL_USAGE_PAGE, PRODUCT_ID_NOVA_3P, VENDOR_ID,
};
use crate::modules::device::CapabilityKind;
use crate::modules::hid::{HidAllowlist, HidCommandRule, HidReportKind};
use crate::modules::registry::{DeviceSpec, MatchRule};

/// Production allowlist: strictly read-only status query (`0xB0`) over Output reports.
///
/// Why Output instead of Feature report: upstream commit `9ab50318` (#556) documents that
/// Windows pads feature reports to ~1060 bytes on this device and the firmware silently ignores
/// oversized reports; switching to Output reports fixed Windows 11 support.
pub const READ_ONLY_RULES: &[HidCommandRule] = &[HidCommandRule {
    kind: HidReportKind::Output,
    prefix: &[0x00, 0xB0],
    min_len: 2,
    max_len: 2,
    read_query: true,
    source: "Sapd/HeadsetControl@580e62d4 lib/devices/protocols/steelseries_protocol.hpp:253-269 (readDeviceStatus); #556",
}];

pub const READ_ONLY_ALLOWLIST: HidAllowlist = HidAllowlist::new(READ_ONLY_RULES);

/// Test-only allowlist covering the read query plus the 4 setting writes and `saveStateNova3P` (`0x09`).
/// NEVER includes firmware update, pairing, unpair, or factory reset commands.
#[cfg(test)]
pub const FULL_TEST_RULES: &[HidCommandRule] = &[
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x00, 0xB0],
        min_len: 2,
        max_len: 2,
        read_query: true,
        source: "Sapd/HeadsetControl@580e62d4 lib/devices/protocols/steelseries_protocol.hpp:253-269 (readDeviceStatus)",
    },
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x00, 0x09],
        min_len: 2,
        max_len: 2,
        read_query: false,
        source: "Sapd/HeadsetControl@580e62d4 lib/devices/steelseries_arctis_nova_3p_wireless.hpp:160-164 (saveStateNova3P, writes flash)",
    },
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x00, 0x39],
        min_len: 3,
        max_len: 3,
        read_query: false,
        source: "Sapd/HeadsetControl@580e62d4 lib/devices/steelseries_arctis_nova_3p_wireless.hpp:200-220 (setSidetone)",
    },
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x00, 0x37],
        min_len: 3,
        max_len: 3,
        read_query: false,
        source: "Sapd/HeadsetControl@580e62d4 lib/devices/steelseries_arctis_nova_3p_wireless.hpp:262-280 (setMicVolume; #589 0..=15)",
    },
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x00, 0xA3],
        min_len: 3,
        max_len: 3,
        read_query: false,
        source: "Sapd/HeadsetControl@580e62d4 lib/devices/steelseries_arctis_nova_3p_wireless.hpp:222-260 (setInactiveTime)",
    },
    HidCommandRule {
        kind: HidReportKind::Output,
        prefix: &[0x00, 0x33],
        min_len: 64,
        max_len: 64,
        read_query: false,
        source: "Sapd/HeadsetControl@580e62d4 lib/devices/steelseries_arctis_nova_3p_wireless.hpp:314-350 (setEqualizer / setEqualizerPreset)",
    },
];

#[cfg(test)]
pub const FULL_TEST_ALLOWLIST: HidAllowlist = HidAllowlist::new(FULL_TEST_RULES);

/// Production device specs registered with `Registry`.
pub const SPECS: &[DeviceSpec] = &[DeviceSpec {
    id: "steelseries-arctis-nova-3p-wireless",
    vendor: "SteelSeries",
    model: "Arctis Nova 3P Wireless",
    match_rule: MatchRule::Hid {
        vid: VENDOR_ID,
        pid: PRODUCT_ID_NOVA_3P,
        usage_page: Some(CONTROL_USAGE_PAGE),
        usage: Some(CONTROL_USAGE_ID),
        interface: Some(CONTROL_INTERFACE),
    },
    capabilities: &[CapabilityKind::Headset, CapabilityKind::Battery],
    allowlist: READ_ONLY_ALLOWLIST,
}];

#[cfg(test)]
pub const TEST_WRITE_SPECS: &[DeviceSpec] = &[DeviceSpec {
    id: "steelseries-arctis-nova-3p-wireless",
    vendor: "SteelSeries",
    model: "Arctis Nova 3P Wireless",
    match_rule: MatchRule::Hid {
        vid: VENDOR_ID,
        pid: PRODUCT_ID_NOVA_3P,
        usage_page: Some(CONTROL_USAGE_PAGE),
        usage: Some(CONTROL_USAGE_ID),
        interface: Some(CONTROL_INTERFACE),
    },
    capabilities: &[CapabilityKind::Headset, CapabilityKind::Battery],
    allowlist: FULL_TEST_ALLOWLIST,
}];
