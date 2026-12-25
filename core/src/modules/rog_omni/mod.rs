// Derived from GPL-3.0 upstream protocol implementations (approved under D-7):
// - ferloom/Wireless-Device-Battery-Monitor @ de3c4573cb48dab4ce157c938f5db15e18f96f27
//   src/drivers/rog_omni.rs (GPL-3.0)
// - seerge/g-helper @ ddece35f5cb3b19b46ad88db1e06d3db036f511f
//   app/Peripherals/PeripheralsProvider.cs, Mouse/AsusMouse.cs, Mouse/Models/KerisIIAce.cs,
//   Keyboard/AsusKeyboard.cs, Keyboard/Models/Azoth.cs (GPL-3.0)
// See THIRD-PARTY-NOTICES.md at the repository root for full attribution.

//! Dynamic HID driver for the ASUS ROG Omni Receiver (`0B05:1ACE`), hosting paired:
//! - **ROG Azoth** (`0x1A85`, `mi_02&col02`, report ID `0x02`, usage page `0xFF00`)
//! - **ROG Keris II Ace** (`0x1B1A` / `0x1B18`, `mi_02&col03`, report ID `0x03`, usage page `0xFF01`)
//!
//! Pair list is read from `mi_02&col01` (report ID `0x01`, usage page `0xFF02`).
//!
//! **Production build is strictly read-only:** each collection is opened with its own
//! `DeviceSpec` (`SPEC_COL1_PAIRS`, `SPEC_COL2_KEYBOARD`, `SPEC_COL3_MOUSE`), enforcing exact
//! `usage_page`, `usage`, `interface`, exact command `prefix`, and `max_len == prefix.len()`.
//! All declared `Extra` settings have `read_only: true`, `writes_enabled` is `false`, and
//! `rgb_devices` is omitted in read-only mode because `wire::RgbDevice` has no `read_only` flag.
//!
//! **Polling cadence & backoff:**
//! - Pair list (`01 A0 00 00`): on `start()`, `reapply()`, and every **60 s** (receiver firmware
//!   only; does not wake sleeping peripherals).
//! - Battery & sleep timeout: on `start()`, `reapply()`, when a newly paired PID appears, and
//!   every **5 min (300 s)** for online devices.
//! - Sleeping backoff: neither upstream source documents a passive "is sleeping?" bit in the pair
//!   list — sleep is only detected by `FF AA` (or mouse `0%`) on a power query. A sleeping child
//!   backs off to **15 min (900 s)** while preserving its last known reading.
//! - Error / missing-collection backoff: **5 s -> 15 s -> 60 s**; never spins in a 50 ms loop.
//! - Time budgets: each `query_matching` has a **300 ms** total deadline and stops early on empty
//!   frames (`[rid, 0, 0, 0]`); `start()`/`reapply()` have a **2.5 s** total budget (strictly below
//!   `Host`'s 5 s watchdog `DEADLINE`), deferring static mouse settings to the next `tick()` if
//!   remaining budget is low.

pub mod protocol;
pub mod specs;

use crate::modules::device::{CapabilityKind, CapabilitySnapshot, ConnectionState, LogicalDevice};
use crate::modules::hid::{GuardedHid, HidDeviceInfo, HidEnumerator, HidError, HidReportKind};
use crate::modules::registry::{DeviceSpec, DriverEntry};
use crate::modules::{DeviceDriver, Host};
use protocol::{
    MouseLighting, PollingRate, PowerAnswer, PowerOffSetting, decode_keyboard_power,
    decode_mouse_active_dpi_profile, decode_mouse_booster, decode_mouse_dpi_profiles,
    decode_mouse_polling_rate, decode_mouse_power, decode_pairs, is_empty_frame,
    keyboard_power_request, matches_reply_header, mouse_booster_request, mouse_dpi_request,
    mouse_polling_rate_request, mouse_power_request, mouse_profile_request, pairs_request,
};
use specs::{
    COL_KEYBOARD_USAGE_PAGE, COL_MOUSE_USAGE_PAGE, COL_PAIRS_USAGE_PAGE, COL_USAGE, KERIS_DPI_MAX,
    KERIS_DPI_MIN, KERIS_DPI_STEP, KERIS_LOW_BATTERY_MAX, KERIS_LOW_BATTERY_STEP, SPEC_COL1_PAIRS,
    SPEC_COL2_KEYBOARD, SPEC_COL3_MOUSE, SPECS, SupportedModel,
};
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysvane_wire::{
    BatteryDevice, BatteryKind, BatteryStatus, ConnectionKind, Control, ControlId, ControlValue,
    DeviceId, Extra, SettingKey, StableId,
};

const PAIR_POLL_INTERVAL: Duration = Duration::from_secs(60);
const BATTERY_POLL_ONLINE: Duration = Duration::from_secs(300);
const BATTERY_POLL_SLEEPING: Duration = Duration::from_secs(900);
const RETRY_STEPS: &[Duration] = &[
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
];
#[cfg(test)]
const IO_TIMEOUT: Duration = Duration::from_millis(120);
const QUERY_BUDGET: Duration = Duration::from_millis(300);
const DRAIN_BUDGET: Duration = Duration::from_millis(50);
const DRAIN_TIMEOUT: Duration = Duration::from_millis(5);
const JOB_BUDGET: Duration = Duration::from_millis(2_500);
const SETTINGS_MIN_BUDGET: Duration = Duration::from_millis(600);
const MAX_DRAIN_READS: usize = 8;
const MAX_REPLY_READS: usize = 6;
const MAX_CONSECUTIVE_TIMEOUTS: u8 = 3;
const MAX_SETTINGS_ATTEMPTS: u8 = 3;
const MIN_VENDOR_REPORT_LEN: u16 = 16;

#[derive(Clone, Copy, Debug)]
struct RetryBackoff {
    steps: &'static [Duration],
    attempt: usize,
    next_at: Option<Instant>,
}

impl RetryBackoff {
    const fn new(steps: &'static [Duration]) -> Self {
        Self {
            steps,
            attempt: 0,
            next_at: None,
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        self.next_at.is_none_or(|t| now >= t)
    }

    fn remaining(&self, now: Instant) -> Duration {
        self.next_at
            .map_or(Duration::ZERO, |t| t.saturating_duration_since(now))
    }

    fn schedule_after(&mut self, now: Instant, wait: Duration) {
        self.attempt = 0;
        self.next_at = Some(now + wait);
    }

    fn schedule_failure(&mut self, now: Instant) {
        let idx = self.attempt.min(self.steps.len().saturating_sub(1));
        let wait = self.steps.get(idx).copied().unwrap_or(PAIR_POLL_INTERVAL);
        self.attempt = (self.attempt + 1).min(self.steps.len());
        self.next_at = Some(now + wait);
    }

    fn reset_due(&mut self) {
        self.attempt = 0;
        self.next_at = None;
    }
}

#[derive(Clone, Debug)]
struct PairedState {
    pid: u16,
    model: SupportedModel,
    connection: ConnectionState,
    battery_pct: Option<u8>,
    charging: Option<bool>,
    read_at_s: Option<u64>,
    sleep_timeout: Option<PowerOffSetting>,
    low_battery_warning: Option<u8>,
    // Mouse-only read-back state (None when unreadable / not yet fetched)
    booster: Option<bool>,
    active_dpi_profile: Option<u8>,
    polling_rate: Option<PollingRate>,
    dpi_profiles: Option<Vec<i64>>,
    #[cfg_attr(not(test), allow(dead_code))]
    dpi_colors: Option<Vec<[u8; 3]>>,
    lighting: Option<MouseLighting>,
    settings_loaded: bool,
    settings_attempts: u8,
    settings_retry: RetryBackoff,
    battery_retry: RetryBackoff,
    consecutive_timeouts: u8,
    unpaired: bool,
}

impl PairedState {
    fn new(pid: u16, model: SupportedModel, retry_steps: &'static [Duration]) -> Self {
        Self {
            pid,
            model,
            connection: ConnectionState::Disconnected,
            battery_pct: None,
            charging: None,
            read_at_s: None,
            sleep_timeout: None,
            low_battery_warning: None,
            booster: None,
            active_dpi_profile: None,
            polling_rate: None,
            dpi_profiles: None,
            dpi_colors: None,
            lighting: None,
            settings_loaded: false,
            settings_attempts: 0,
            settings_retry: RetryBackoff::new(retry_steps),
            battery_retry: RetryBackoff::new(retry_steps),
            consecutive_timeouts: 0,
            unpaired: false,
        }
    }

    fn child_key(&self) -> String {
        format!("pid-{:04x}", self.pid)
    }

    fn clear_readings(&mut self) {
        self.connection = ConnectionState::Disconnected;
        self.battery_pct = None;
        self.charging = None;
        self.read_at_s = None;
        self.sleep_timeout = None;
        self.low_battery_warning = None;
        self.booster = None;
        self.active_dpi_profile = None;
        self.polling_rate = None;
        self.dpi_profiles = None;
        self.dpi_colors = None;
        self.lighting = None;
        self.settings_loaded = false;
        self.settings_attempts = 0;
        self.settings_retry.reset_due();
        self.consecutive_timeouts = 0;
    }

    fn record_timeout_or_malformed(&mut self, now: Instant, sleep_interval: Duration) {
        self.consecutive_timeouts = self.consecutive_timeouts.saturating_add(1);
        match self.connection {
            // Never flip a sleeping device back to Online on timeout/malformed reply!
            ConnectionState::Sleeping => {
                self.battery_retry.schedule_after(now, sleep_interval);
            }
            // First poll failed while paired: mark Online + Unreadable consistently for KB & mouse.
            ConnectionState::Disconnected => {
                self.connection = ConnectionState::Online;
                self.battery_retry.schedule_failure(now);
            }
            ConnectionState::Online => {
                if self.consecutive_timeouts >= MAX_CONSECUTIVE_TIMEOUTS {
                    self.battery_pct = None;
                    self.charging = None;
                    self.read_at_s = None;
                }
                self.battery_retry.schedule_failure(now);
            }
        }
    }
}

pub struct RogOmniDriver<B: HidEnumerator + 'static> {
    bus: B,
    stable_id: StableId,
    is_stable: bool,
    col1_info: HidDeviceInfo,
    col2_info: Option<HidDeviceInfo>,
    col3_info: Option<HidDeviceInfo>,
    spec_col1: DeviceSpec,
    spec_col2: DeviceSpec,
    spec_col3: DeviceSpec,
    col_pairs: Option<GuardedHid>,
    col_kb: Option<GuardedHid>,
    col_mouse: Option<GuardedHid>,
    col1_reopen: RetryBackoff,
    col2_reopen: RetryBackoff,
    col3_reopen: RetryBackoff,
    /// Strictly `false` in production (`driver_entry`); enabled only inside `#[cfg(test)]`.
    #[cfg_attr(not(test), allow(dead_code))]
    writes_enabled: bool,
    paired: BTreeMap<u16, PairedState>,
    last_unknown_pids: Vec<u16>,
    empty_pair_confirmations: u8,
    pair_retry: RetryBackoff,
    pair_interval: Duration,
    online_battery_interval: Duration,
    sleep_battery_interval: Duration,
    retry_steps: &'static [Duration],
    query_budget: Duration,
    job_budget: Duration,
    drain_stale: bool,
    pairs_ok: bool,
    last_ok: bool,
    clock: Box<dyn Fn() -> u64 + Send>,
}

fn unix_now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn is_vendor_collection(info: &HidDeviceInfo, col: u8, expected_page: u16) -> bool {
    let needle = format!("mi_02&col{col:02}");
    info.path.to_ascii_lowercase().contains(&needle)
        && info.usage_page == expected_page
        && info.usage == COL_USAGE
        && info.input_report_len >= MIN_VENDOR_REPORT_LEN
        && info.output_report_len >= MIN_VENDOR_REPORT_LEN
}

fn open_logged<B: HidEnumerator>(
    bus: &B,
    info: &HidDeviceInfo,
    spec: &DeviceSpec,
    label: &str,
) -> Result<GuardedHid, HidError> {
    bus.open(info, spec).map_err(|e| {
        crate::system::log::error(&format!("rog_omni: failed to open {label}: {e}"));
        e
    })
}

/// Builds the production `DriverEntry` for `Registry` using per-collection read-only `SPECS`.
pub fn driver_entry(bus: impl HidEnumerator + Clone + 'static) -> DriverEntry {
    DriverEntry::new("rog_omni", SPECS, move |collections, _matched_spec| {
        let Some(col1_info) = collections
            .iter()
            .find(|c| is_vendor_collection(c, 1, COL_PAIRS_USAGE_PAGE))
            .cloned()
        else {
            return Vec::new();
        };
        let col2_info = collections
            .iter()
            .find(|c| is_vendor_collection(c, 2, COL_KEYBOARD_USAGE_PAGE))
            .cloned();
        let col3_info = collections
            .iter()
            .find(|c| is_vendor_collection(c, 3, COL_MOUSE_USAGE_PAGE))
            .cloned();

        let col_pairs = open_logged(&bus, &col1_info, &SPEC_COL1_PAIRS, "col01 (pairs)").ok();
        let col_kb = col2_info
            .as_ref()
            .and_then(|c| open_logged(&bus, c, &SPEC_COL2_KEYBOARD, "col02 (keyboard)").ok());
        let col_mouse = col3_info
            .as_ref()
            .and_then(|c| open_logged(&bus, c, &SPEC_COL3_MOUSE, "col03 (mouse)").ok());

        let now = Instant::now();
        let mut col1_reopen = RetryBackoff::new(RETRY_STEPS);
        let mut col2_reopen = RetryBackoff::new(RETRY_STEPS);
        let mut col3_reopen = RetryBackoff::new(RETRY_STEPS);
        if col_pairs.is_none() {
            col1_reopen.schedule_failure(now);
        }
        if col2_info.is_some() && col_kb.is_none() {
            col2_reopen.schedule_failure(now);
        }
        if col3_info.is_some() && col_mouse.is_none() {
            col3_reopen.schedule_failure(now);
        }

        vec![Host::spawn(RogOmniDriver {
            bus: bus.clone(),
            stable_id: col1_info.stable_id(),
            is_stable: col1_info.has_stable_serial(),
            col1_info,
            col2_info,
            col3_info,
            spec_col1: SPEC_COL1_PAIRS,
            spec_col2: SPEC_COL2_KEYBOARD,
            spec_col3: SPEC_COL3_MOUSE,
            col_pairs,
            col_kb,
            col_mouse,
            col1_reopen,
            col2_reopen,
            col3_reopen,
            writes_enabled: false,
            paired: BTreeMap::new(),
            last_unknown_pids: Vec::new(),
            empty_pair_confirmations: 0,
            pair_retry: RetryBackoff::new(RETRY_STEPS),
            pair_interval: PAIR_POLL_INTERVAL,
            online_battery_interval: BATTERY_POLL_ONLINE,
            sleep_battery_interval: BATTERY_POLL_SLEEPING,
            retry_steps: RETRY_STEPS,
            query_budget: QUERY_BUDGET,
            job_budget: JOB_BUDGET,
            drain_stale: true,
            pairs_ok: false,
            last_ok: false,
            clock: Box::new(unix_now_s),
        })]
    })
}

/// Sends a read query on `col` under a strict wall-clock `budget`, optionally draining stale
/// packets first (Armoury Crate contention tolerance on real hardware), stopping early on empty
/// frames (`[rid, 0, 0, 0]`) and reading until a reply matching `req[..match_len]` arrives.
fn query_matching(
    col: &mut GuardedHid,
    req: &[u8],
    match_len: usize,
    budget: Duration,
    drain_stale: bool,
) -> Result<Option<Vec<u8>>, HidError> {
    let in_len = col.info().input_report_len as usize;
    if in_len == 0 {
        return Err(HidError::InvalidReport("input_report_len is 0".into()));
    }
    let overall_deadline = Instant::now() + budget;
    let mut buf = vec![0u8; in_len];

    if drain_stale {
        let drain_deadline = (Instant::now() + DRAIN_BUDGET).min(overall_deadline);
        for _ in 0..MAX_DRAIN_READS {
            let rem = drain_deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            match col.read(&mut buf, DRAIN_TIMEOUT.min(rem)) {
                Ok(_) => continue,
                Err(HidError::Timeout) => break,
                Err(e) => return Err(e),
            }
        }
    }

    let rem = overall_deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
        return Ok(None);
    }
    col.query(HidReportKind::Output, req, rem)?;
    read_matching_reply(col, req, match_len, &mut buf, overall_deadline)
}

fn read_matching_reply(
    col: &mut GuardedHid,
    req: &[u8],
    match_len: usize,
    buf: &mut [u8],
    deadline: Instant,
) -> Result<Option<Vec<u8>>, HidError> {
    for _ in 0..MAX_REPLY_READS {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Ok(None);
        }
        // Use the remaining query budget directly so one slow RF reply waits up to QUERY_BUDGET
        // instead of cutting off early at IO_TIMEOUT (#4).
        match col.read(buf, rem) {
            Ok(n) => {
                let slice = &buf[..n];
                if is_empty_frame(slice) {
                    return Ok(None);
                }
                if matches_reply_header(req, slice, match_len) {
                    return Ok(Some(slice.to_vec()));
                }
                // Stale/unrelated packet (e.g. concurrent Armoury Crate traffic); keep reading.
            }
            Err(HidError::Timeout) => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

#[cfg(test)]
fn send_and_ack(
    col: &mut GuardedHid,
    packet: &[u8],
    match_len: usize,
    budget: Duration,
) -> Result<Option<Vec<u8>>, HidError> {
    let in_len = col.info().input_report_len as usize;
    if in_len == 0 {
        return Err(HidError::InvalidReport("input_report_len is 0".into()));
    }
    let deadline = Instant::now() + budget;
    let mut buf = vec![0u8; in_len];
    col.send(HidReportKind::Output, packet, IO_TIMEOUT.min(budget))?;
    read_matching_reply(col, packet, match_len, &mut buf, deadline)
}

fn is_fatal_handle_error(err: &HidError) -> bool {
    matches!(
        err,
        HidError::Disconnected | HidError::PermissionDenied | HidError::Io(_)
    )
}

impl<B: HidEnumerator + 'static> RogOmniDriver<B> {
    fn try_reopen_missing(&mut self, now: Instant, force: bool, deadline: Option<Instant>) {
        if self.col_pairs.is_none()
            && (force || self.col1_reopen.is_due(now))
            && deadline.is_none_or(|d| Instant::now() < d)
        {
            match open_logged(&self.bus, &self.col1_info, &self.spec_col1, "col01 (pairs)") {
                Ok(h) => {
                    self.col_pairs = Some(h);
                    self.col1_reopen.reset_due();
                }
                Err(_) => {
                    self.col1_reopen.schedule_failure(now);
                }
            }
        }
        if self.col_kb.is_none()
            && let Some(info) = self.col2_info.clone()
            && (force || self.col2_reopen.is_due(now))
            && deadline.is_none_or(|d| Instant::now() < d)
        {
            match open_logged(&self.bus, &info, &self.spec_col2, "col02 (keyboard)") {
                Ok(h) => {
                    self.col_kb = Some(h);
                    self.col2_reopen.reset_due();
                }
                Err(_) => {
                    self.col2_reopen.schedule_failure(now);
                }
            }
        }
        if self.col_mouse.is_none()
            && let Some(info) = self.col3_info.clone()
            && (force || self.col3_reopen.is_due(now))
            && deadline.is_none_or(|d| Instant::now() < d)
        {
            match open_logged(&self.bus, &info, &self.spec_col3, "col03 (mouse)") {
                Ok(h) => {
                    self.col_mouse = Some(h);
                    self.col3_reopen.reset_due();
                }
                Err(_) => {
                    self.col3_reopen.schedule_failure(now);
                }
            }
        }
    }

    fn reopen_all_handles(&mut self, now: Instant, deadline: Instant) {
        self.col_pairs = None;
        self.col_kb = None;
        self.col_mouse = None;
        self.col1_reopen.reset_due();
        self.col2_reopen.reset_due();
        self.col3_reopen.reset_due();
        // Replace stale handles in one reapply(), respecting job deadline between opens;
        // any handle deferred past deadline stays due for the next tick() (#4).
        self.try_reopen_missing(now, true, Some(deadline));
    }

    fn missing_paired_handle_error(&self) -> Option<String> {
        if self.col_pairs.is_none() {
            return Some("receiver col01 (pairs) handle unavailable".into());
        }
        let has_kb = self
            .paired
            .values()
            .any(|s| !s.unpaired && s.model.is_keyboard());
        let has_mouse = self
            .paired
            .values()
            .any(|s| !s.unpaired && s.model.is_mouse());
        if has_kb && self.col_kb.is_none() {
            return Some("keyboard col02 handle unavailable".into());
        }
        if has_mouse && self.col_mouse.is_none() {
            return Some("mouse col03 handle unavailable".into());
        }
        None
    }

    fn budget_for(&self, job_deadline: Instant) -> Duration {
        self.query_budget
            .min(job_deadline.saturating_duration_since(Instant::now()))
    }

    fn refresh_pairs(&mut self, job_deadline: Instant) -> Result<(), String> {
        let now = Instant::now();
        let budget = self.budget_for(job_deadline);
        let Some(col) = self.col_pairs.as_mut() else {
            self.pair_retry.schedule_failure(now);
            self.pairs_ok = false;
            self.last_ok = false;
            return Err("receiver col01 (pairs) handle unavailable".into());
        };
        if budget.is_zero() {
            self.pair_retry.schedule_failure(now);
            self.pairs_ok = false;
            self.last_ok = false;
            return Err("receiver pairs query deferred (budget exhausted)".into());
        }
        let req = pairs_request();
        let reply = match query_matching(col, &req, 2, budget, self.drain_stale) {
            Ok(r) => r,
            Err(e) => {
                if is_fatal_handle_error(&e) {
                    self.col_pairs = None;
                    self.col1_reopen.schedule_failure(now);
                }
                self.pair_retry.schedule_failure(now);
                self.pairs_ok = false;
                self.last_ok = false;
                return Err(format!("receiver pairs query failed: {e}"));
            }
        };
        let Some(bytes) = reply else {
            // Timeout / empty reply: do NOT claim Ok (#1).
            self.pair_retry.schedule_failure(now);
            self.pairs_ok = false;
            self.last_ok = false;
            return Err("receiver pairs query timed out".into());
        };
        let Some(pids) = decode_pairs(&bytes) else {
            crate::system::log::error("rog_omni: malformed pair list reply");
            self.pair_retry.schedule_failure(now);
            self.pairs_ok = false;
            self.last_ok = false;
            return Err("receiver returned malformed pair list".into());
        };
        self.pair_retry.schedule_after(now, self.pair_interval);
        self.pairs_ok = true;

        let had_active = self.paired.values().any(|s| !s.unpaired);
        if pids.is_empty() && had_active {
            // Require 2 consecutive empty pair lists before unpairing active devices (#5).
            self.empty_pair_confirmations = self.empty_pair_confirmations.saturating_add(1);
            if self.empty_pair_confirmations < 2 {
                self.last_ok = self.missing_paired_handle_error().is_none();
                return Ok(());
            }
        }
        self.empty_pair_confirmations = 0;

        let mut present_supported = Vec::new();
        let mut unknown = Vec::new();
        for pid in pids {
            if let Some(model) = SupportedModel::from_pid(pid) {
                present_supported.push(pid);
                let entry = self
                    .paired
                    .entry(pid)
                    .or_insert_with(|| PairedState::new(pid, model, self.retry_steps));
                if entry.unpaired {
                    entry.unpaired = false;
                    entry.clear_readings();
                    entry.battery_retry.reset_due();
                }
            } else {
                unknown.push(pid);
            }
        }
        if unknown != self.last_unknown_pids {
            if !unknown.is_empty() {
                let ids: Vec<String> = unknown.iter().map(|p| format!("{p:04X}")).collect();
                crate::system::log::info(&format!(
                    "rog_omni: ignoring unsupported paired PID(s): {}",
                    ids.join(", ")
                ));
            }
            self.last_unknown_pids = unknown;
        }

        for (pid, st) in &mut self.paired {
            if !present_supported.contains(pid) && !st.unpaired {
                st.unpaired = true;
                st.clear_readings();
            }
        }
        self.last_ok = self.missing_paired_handle_error().is_none();
        Ok(())
    }

    fn poll_due_devices(&mut self, force: bool, job_deadline: Instant) -> Result<(), String> {
        let now = Instant::now();
        let due_pids: Vec<u16> = self
            .paired
            .iter()
            .filter(|(_, st)| {
                !st.unpaired
                    && (force
                        || st.battery_retry.is_due(now)
                        || (st.model.is_mouse()
                            && st.connection == ConnectionState::Online
                            && !st.settings_loaded
                            && st.settings_retry.is_due(now)))
            })
            .map(|(&pid, _)| pid)
            .collect();

        for pid in due_pids {
            if Instant::now() >= job_deadline {
                break;
            }
            let model = self.paired[&pid].model;
            if model.is_keyboard() {
                self.poll_keyboard(pid, job_deadline);
            } else if model.is_mouse() {
                self.poll_mouse(pid, force, job_deadline);
            }
        }
        Ok(())
    }

    fn poll_keyboard(&mut self, pid: u16, job_deadline: Instant) {
        let now = Instant::now();
        let budget = self.budget_for(job_deadline);
        let Some(col) = self.col_kb.as_mut() else {
            let st = self.paired.get_mut(&pid).expect("pid present");
            // Advance timeout counter so stale battery degrades to Unreadable after 3 attempts (#1).
            st.record_timeout_or_malformed(now, self.sleep_battery_interval);
            return;
        };
        if budget.is_zero() {
            let st = self.paired.get_mut(&pid).expect("pid present");
            st.battery_retry.schedule_failure(now);
            return;
        }
        let req = keyboard_power_request();
        let reply = match query_matching(col, &req, 3, budget, self.drain_stale) {
            Ok(r) => r,
            Err(e) => {
                crate::system::log::error(&format!("rog_omni keyboard {pid:04X} poll failed: {e}"));
                if is_fatal_handle_error(&e) {
                    self.col_kb = None;
                    self.col2_reopen.schedule_failure(now);
                }
                let st = self.paired.get_mut(&pid).expect("pid present");
                st.record_timeout_or_malformed(now, self.sleep_battery_interval);
                return;
            }
        };
        let ts = (self.clock)();
        let st = self.paired.get_mut(&pid).expect("pid present");
        match reply.as_deref().and_then(decode_keyboard_power) {
            Some(PowerAnswer::Online {
                percent,
                charging,
                sleep_timeout,
                ..
            }) => {
                st.consecutive_timeouts = 0;
                st.connection = ConnectionState::Online;
                st.battery_pct = Some(percent);
                st.charging = Some(charging);
                st.read_at_s = Some(ts);
                if sleep_timeout.is_some() {
                    st.sleep_timeout = sleep_timeout;
                }
                st.battery_retry
                    .schedule_after(now, self.online_battery_interval);
            }
            Some(PowerAnswer::Asleep) => {
                st.consecutive_timeouts = 0;
                st.connection = ConnectionState::Sleeping;
                st.battery_retry
                    .schedule_after(now, self.sleep_battery_interval);
            }
            None => {
                st.record_timeout_or_malformed(now, self.sleep_battery_interval);
            }
        }
    }

    fn poll_mouse(&mut self, pid: u16, force_settings: bool, job_deadline: Instant) {
        let now = Instant::now();
        let need_battery = force_settings || self.paired[&pid].battery_retry.is_due(now);
        let mut need_settings = false;

        if need_battery {
            let budget = self.budget_for(job_deadline);
            let Some(col) = self.col_mouse.as_mut() else {
                let st = self.paired.get_mut(&pid).expect("pid present");
                st.record_timeout_or_malformed(now, self.sleep_battery_interval);
                st.settings_retry.schedule_failure(now);
                return;
            };
            if budget.is_zero() {
                let st = self.paired.get_mut(&pid).expect("pid present");
                st.battery_retry.schedule_failure(now);
                return;
            }
            let req = mouse_power_request();
            let reply = match query_matching(col, &req, 3, budget, self.drain_stale) {
                Ok(r) => r,
                Err(e) => {
                    crate::system::log::error(&format!(
                        "rog_omni mouse {pid:04X} poll failed: {e}"
                    ));
                    if is_fatal_handle_error(&e) {
                        self.col_mouse = None;
                        self.col3_reopen.schedule_failure(now);
                    }
                    let st = self.paired.get_mut(&pid).expect("pid present");
                    st.record_timeout_or_malformed(now, self.sleep_battery_interval);
                    return;
                }
            };
            let ts = (self.clock)();
            let was_online = self.paired[&pid].connection == ConnectionState::Online;
            let st = self.paired.get_mut(&pid).expect("pid present");
            match reply.as_deref().and_then(decode_mouse_power) {
                Some(PowerAnswer::Online {
                    percent,
                    charging,
                    sleep_timeout,
                    low_battery_warning,
                }) => {
                    st.consecutive_timeouts = 0;
                    st.connection = ConnectionState::Online;
                    st.battery_pct = Some(percent);
                    st.charging = Some(charging);
                    st.read_at_s = Some(ts);
                    if sleep_timeout.is_some() {
                        st.sleep_timeout = sleep_timeout;
                    }
                    if low_battery_warning.is_some() {
                        st.low_battery_warning = low_battery_warning;
                    }
                    st.battery_retry
                        .schedule_after(now, self.online_battery_interval);
                    if !was_online || force_settings {
                        // Reset retry budget whenever mouse wakes up or on reapply() (#2).
                        st.settings_attempts = 0;
                        st.settings_loaded = false;
                        st.settings_retry.reset_due();
                    }
                    need_settings = !st.settings_loaded && st.settings_retry.is_due(now);
                }
                Some(PowerAnswer::Asleep) => {
                    st.consecutive_timeouts = 0;
                    st.connection = ConnectionState::Sleeping;
                    st.battery_retry
                        .schedule_after(now, self.sleep_battery_interval);
                }
                None => {
                    st.record_timeout_or_malformed(now, self.sleep_battery_interval);
                }
            }
        } else {
            let st = &self.paired[&pid];
            need_settings = st.connection == ConnectionState::Online
                && !st.settings_loaded
                && st.settings_retry.is_due(now);
        }

        if need_settings {
            let remaining = job_deadline.saturating_duration_since(Instant::now());
            if remaining < SETTINGS_MIN_BUDGET && force_settings {
                // Defer static settings to an immediate follow-up tick so start()/reapply()
                // never risk exceeding Host's 5 s watchdog DEADLINE.
                self.paired.get_mut(&pid).unwrap().settings_retry.next_at =
                    Some(Instant::now() + Duration::from_millis(100));
                return;
            }
            self.load_mouse_settings(pid, force_settings, job_deadline);
        }
    }

    fn load_mouse_settings(&mut self, pid: u16, force_all: bool, job_deadline: Instant) {
        let now = Instant::now();
        let Some(col) = self.col_mouse.as_mut() else {
            self.paired
                .get_mut(&pid)
                .unwrap()
                .settings_retry
                .schedule_failure(now);
            return;
        };

        let (need_booster, need_profile, need_rate, need_dpi, need_lighting) = {
            let st = &self.paired[&pid];
            (
                force_all || st.booster.is_none(),
                force_all || st.active_dpi_profile.is_none(),
                force_all || st.polling_rate.is_none(),
                force_all || st.dpi_profiles.is_none(),
                self.writes_enabled && (force_all || st.lighting.is_none()),
            )
        };
        let existing_booster = if force_all {
            None
        } else {
            self.paired[&pid].booster
        };

        macro_rules! query_opt {
            ($req:expr, $mlen:expr) => {{
                let b = self
                    .query_budget
                    .min(job_deadline.saturating_duration_since(Instant::now()));
                if b.is_zero() {
                    None
                } else {
                    match query_matching(col, &$req, $mlen, b, self.drain_stale) {
                        Ok(r) => r,
                        Err(e) => {
                            if is_fatal_handle_error(&e) {
                                self.col_mouse = None;
                                self.col3_reopen.schedule_failure(now);
                                let st = self.paired.get_mut(&pid).unwrap();
                                st.settings_attempts = st.settings_attempts.saturating_add(1);
                                if st.settings_attempts >= MAX_SETTINGS_ATTEMPTS {
                                    st.settings_loaded = true;
                                } else {
                                    st.settings_retry.schedule_failure(now);
                                }
                                return;
                            }
                            None
                        }
                    }
                }
            }};
        }

        // Only query fields that are still missing (never re-poll already-known values — #2).
        let booster = if need_booster {
            query_opt!(mouse_booster_request(), 2)
                .as_deref()
                .and_then(decode_mouse_booster)
        } else {
            None
        };

        let active_profile = if need_profile {
            query_opt!(mouse_profile_request(), 3)
                .as_deref()
                .and_then(decode_mouse_active_dpi_profile)
        } else {
            None
        };

        let st_booster = booster.or(existing_booster);

        let polling_rate = if need_rate {
            query_opt!(mouse_polling_rate_request(), 4)
                .as_deref()
                .and_then(|b| decode_mouse_polling_rate(b, st_booster))
        } else {
            None
        };

        let dpi_profiles = if need_dpi {
            query_opt!(mouse_dpi_request(), 4)
                .as_deref()
                .and_then(decode_mouse_dpi_profiles)
        } else {
            None
        };

        // Never send 03 12 03 00 in read-only mode (removed from production allowlist — #2).
        let lighting = if need_lighting {
            #[cfg(test)]
            {
                query_opt!(protocol::mouse_lighting_request(), 3)
                    .as_deref()
                    .and_then(protocol::decode_mouse_lighting)
            }
            #[cfg(not(test))]
            {
                None
            }
        } else {
            None
        };

        let st = self.paired.get_mut(&pid).expect("pid present");
        st.settings_attempts = st.settings_attempts.saturating_add(1);
        if booster.is_some() {
            st.booster = booster;
        }
        if active_profile.is_some() {
            st.active_dpi_profile = active_profile;
        }
        if polling_rate.is_some() {
            st.polling_rate = polling_rate;
        }
        if dpi_profiles.is_some() {
            st.dpi_profiles = dpi_profiles;
        }
        if lighting.is_some() {
            st.lighting = lighting;
        }

        let complete = st.booster.is_some()
            && st.active_dpi_profile.is_some()
            && st.polling_rate.is_some()
            && st.dpi_profiles.is_some();
        if complete || st.settings_attempts >= MAX_SETTINGS_ATTEMPTS {
            // Cap retries at MAX_SETTINGS_ATTEMPTS per online session; retries on wake or reapply() (#2).
            st.settings_loaded = true;
            st.settings_retry.reset_due();
        } else {
            st.settings_loaded = false;
            st.settings_retry.schedule_failure(now);
        }
    }

    fn build_child(&self, st: &PairedState) -> LogicalDevice {
        let ro = !self.writes_enabled;
        let mut extras = Vec::new();
        let mut controls = Vec::new();
        let mut rgb_devices = Vec::new();

        // Sleep timeout (both Azoth and Keris II Ace)
        let sleep_key = SettingKey::new("sleep_timeout");
        extras.push(Extra::list(
            sleep_key.clone(),
            "sleep_timeout",
            PowerOffSetting::all_choices()
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            Some("min"),
            ro,
        ));
        if let Some(sleep) = st.sleep_timeout {
            controls.push(Control {
                id: ControlId::Setting(sleep_key),
                value: ControlValue::Text(sleep.as_choice().to_owned()),
            });
        }

        if st.model.is_mouse() {
            // DPI: only populate current value when BOTH active profile and table are known (#9).
            let dpi_key = SettingKey::new("dpi");
            extras.push(Extra::range(
                dpi_key.clone(),
                "dpi",
                KERIS_DPI_MIN,
                KERIS_DPI_MAX,
                KERIS_DPI_STEP,
                Some("DPI"),
                ro,
            ));
            if let (Some(active), Some(profiles)) =
                (st.active_dpi_profile, st.dpi_profiles.as_ref())
                && let Some(val) = profiles.get(usize::from(active.saturating_sub(1))).copied()
            {
                controls.push(Control {
                    id: ControlId::Setting(dpi_key),
                    value: ControlValue::Int(val),
                });
            }

            // Polling rate
            let pr_key = SettingKey::new("polling_rate");
            let booster = st.booster.unwrap_or(false);
            extras.push(Extra::list(
                pr_key.clone(),
                "polling_rate",
                PollingRate::supported_for_keris(booster)
                    .iter()
                    .map(|r| r.as_choice().to_owned())
                    .collect(),
                Some("Hz"),
                ro,
            ));
            if let Some(rate) = st.polling_rate {
                controls.push(Control {
                    id: ControlId::Setting(pr_key),
                    value: ControlValue::Text(rate.as_choice().to_owned()),
                });
            }

            // Low-battery warning threshold (mouse only; keyboard reply does not include it)
            let lbw_key = SettingKey::new("low_battery_warning");
            extras.push(Extra::range(
                lbw_key.clone(),
                "low_battery_warning",
                0,
                KERIS_LOW_BATTERY_MAX,
                KERIS_LOW_BATTERY_STEP,
                Some("%"),
                ro,
            ));
            if let Some(warn) = st.low_battery_warning {
                controls.push(Control {
                    id: ControlId::Setting(lbw_key),
                    value: ControlValue::Int(i64::from(warn)),
                });
            }

            // Only emit rgb_devices when writes are enabled, because wire::RgbDevice has no
            // read_only flag yet and would expose a broken clickable control in read-only builds.
            if self.writes_enabled
                && let Some(lit) = st.lighting
            {
                rgb_devices.push(lit.to_rgb_device(st.model.display_name()));
            }
        }

        LogicalDevice {
            stable_id: self.stable_id.child(&st.child_key()),
            stable: self.is_stable,
            name: st.model.display_name().to_owned(),
            model: Some(st.model.model_name().to_owned()),
            capabilities: st.model.capabilities(),
            connection: st.connection,
            extras,
            controls,
            rgb_devices,
        }
    }

    #[cfg(test)]
    fn apply_child_write(
        &mut self,
        pid: u16,
        control: ControlId,
        value: ControlValue,
    ) -> Result<(), String> {
        use protocol::{
            encode_keyboard_sleep, encode_mouse_dpi, encode_mouse_energy, encode_mouse_lighting,
            encode_mouse_polling_rate, encode_mouse_save,
        };
        let model = self
            .paired
            .get(&pid)
            .filter(|s| !s.unpaired)
            .map(|s| s.model)
            .ok_or_else(|| format!("paired device {pid:04X} not present"))?;

        if model.is_keyboard() {
            let Some(col) = self.col_kb.as_mut() else {
                return Err("keyboard collection unavailable".into());
            };
            return match (control, value) {
                (ControlId::Setting(key), ControlValue::Text(choice))
                    if key.as_str() == "sleep_timeout" =>
                {
                    let sleep = PowerOffSetting::from_choice(&choice)
                        .ok_or_else(|| format!("invalid sleep timeout: {choice}"))?;
                    let pkt = encode_keyboard_sleep(sleep);
                    send_and_ack(col, &pkt, 3, self.query_budget).map_err(String::from)?;
                    self.paired.get_mut(&pid).unwrap().sleep_timeout = Some(sleep);
                    Ok(())
                }
                _ => Err("unsupported keyboard control".into()),
            };
        }

        // Refuse partial writes when baseline device state has not been read yet (#10).
        let booster = self.paired[&pid]
            .booster
            .ok_or("cannot write polling rate before Booster state is read")?;
        let active_profile = self.paired[&pid].active_dpi_profile;
        let dpi_colors = self.paired[&pid].dpi_colors.clone();
        let current_sleep = self.paired[&pid].sleep_timeout;
        let current_warn = self.paired[&pid].low_battery_warning;
        let Some(col) = self.col_mouse.as_mut() else {
            return Err("mouse collection unavailable".into());
        };
        match (control, value) {
            (ControlId::Setting(key), ControlValue::Int(dpi)) if key.as_str() == "dpi" => {
                let profile =
                    active_profile.ok_or("cannot write DPI before active DPI profile is read")?;
                let colors = dpi_colors.ok_or("cannot write DPI before DPI colors are read")?;
                let idx = usize::from(profile.saturating_sub(1));
                let color = *colors
                    .get(idx)
                    .ok_or("DPI color missing for active profile")?;
                let pkt = encode_mouse_dpi(profile, dpi, color)?;
                send_and_ack(col, &pkt, 3, self.query_budget).map_err(String::from)?;
                send_and_ack(col, &encode_mouse_save(), 3, self.query_budget)
                    .map_err(String::from)?;
                if let Some(list) = self.paired.get_mut(&pid).unwrap().dpi_profiles.as_mut()
                    && let Some(slot) = list.get_mut(idx)
                {
                    *slot = dpi;
                }
                Ok(())
            }
            (ControlId::Setting(key), ControlValue::Text(choice))
                if key.as_str() == "polling_rate" =>
            {
                let rate = PollingRate::from_choice(&choice)
                    .ok_or_else(|| format!("invalid polling rate: {choice}"))?;
                let pkt = encode_mouse_polling_rate(rate, booster)?;
                send_and_ack(col, &pkt, 3, self.query_budget).map_err(String::from)?;
                send_and_ack(col, &encode_mouse_save(), 3, self.query_budget)
                    .map_err(String::from)?;
                self.paired.get_mut(&pid).unwrap().polling_rate = Some(rate);
                Ok(())
            }
            (ControlId::Setting(key), ControlValue::Text(choice))
                if key.as_str() == "sleep_timeout" =>
            {
                let warn = current_warn
                    .ok_or("cannot write sleep timeout before low battery warning is read")?;
                let sleep = PowerOffSetting::from_choice(&choice)
                    .ok_or_else(|| format!("invalid sleep timeout: {choice}"))?;
                let pkt = encode_mouse_energy(sleep, warn)?;
                send_and_ack(col, &pkt, 3, self.query_budget).map_err(String::from)?;
                send_and_ack(col, &encode_mouse_save(), 3, self.query_budget)
                    .map_err(String::from)?;
                self.paired.get_mut(&pid).unwrap().sleep_timeout = Some(sleep);
                Ok(())
            }
            (ControlId::Setting(key), ControlValue::Int(warn))
                if key.as_str() == "low_battery_warning" =>
            {
                let sleep = current_sleep
                    .ok_or("cannot write low battery warning before sleep timeout is read")?;
                let w = u8::try_from(warn).map_err(|_| "invalid low battery warning".to_owned())?;
                let pkt = encode_mouse_energy(sleep, w)?;
                send_and_ack(col, &pkt, 3, self.query_budget).map_err(String::from)?;
                send_and_ack(col, &encode_mouse_save(), 3, self.query_budget)
                    .map_err(String::from)?;
                self.paired.get_mut(&pid).unwrap().low_battery_warning = Some(w);
                Ok(())
            }
            (ControlId::RgbDevice, ControlValue::Text(spec)) => {
                let mut parts = spec.split(',');
                let mode_str = parts.next().ok_or("missing mode")?;
                let hex = parts.next().ok_or("missing hex color")?;
                let br: u8 = parts
                    .next()
                    .ok_or("missing brightness")?
                    .parse()
                    .map_err(|_| "invalid brightness")?;
                let mode = protocol::MouseLightingMode::from_name(mode_str)
                    .ok_or_else(|| format!("unsupported mouse mode: {mode_str}"))?;
                if hex.len() != 6 {
                    return Err("color must be 6 hex digits".into());
                }
                let r = u8::from_str_radix(&hex[0..2], 16).map_err(|_| "invalid red hex")?;
                let g = u8::from_str_radix(&hex[2..4], 16).map_err(|_| "invalid green hex")?;
                let b = u8::from_str_radix(&hex[4..6], 16).map_err(|_| "invalid blue hex")?;
                let setting = MouseLighting {
                    mode,
                    brightness: br,
                    color: [r, g, b],
                };
                let pkt = encode_mouse_lighting(setting)?;
                send_and_ack(col, &pkt, 3, self.query_budget).map_err(String::from)?;
                send_and_ack(col, &encode_mouse_save(), 3, self.query_budget)
                    .map_err(String::from)?;
                self.paired.get_mut(&pid).unwrap().lighting = Some(setting);
                Ok(())
            }
            _ => Err("unsupported mouse control".into()),
        }
    }
}

impl<B: HidEnumerator + 'static> DeviceDriver for RogOmniDriver<B> {
    fn id(&self) -> DeviceId {
        DeviceId::Id(self.stable_id.clone())
    }

    fn stable_id(&self) -> StableId {
        self.stable_id.clone()
    }

    fn is_stable(&self) -> bool {
        self.is_stable
    }

    fn declared_capabilities(&self) -> &'static [CapabilityKind] {
        SPEC_COL1_PAIRS.capabilities
    }

    fn name(&self) -> String {
        "ROG Omni Receiver".into()
    }

    fn model(&self) -> Option<String> {
        Some("0B05:1ACE".into())
    }

    fn clear_error(&self) -> bool {
        self.last_ok
    }

    fn start(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + self.job_budget;
        self.try_reopen_missing(Instant::now(), false, Some(deadline));
        self.refresh_pairs(deadline)?;
        self.poll_due_devices(true, deadline)?;
        if let Some(err) = self.missing_paired_handle_error() {
            self.last_ok = false;
            return Err(err);
        }
        Ok(())
    }

    fn controls(&self) -> Vec<Control> {
        Vec::new()
    }

    fn snapshot_caps(&self) -> CapabilitySnapshot {
        let batteries = self
            .paired
            .values()
            .map(|st| {
                let status = if st.unpaired {
                    BatteryStatus::Disconnected
                } else {
                    match (st.connection, st.battery_pct) {
                        (ConnectionState::Online, Some(_)) => BatteryStatus::Ok,
                        (ConnectionState::Online, None) => BatteryStatus::Unreadable,
                        (ConnectionState::Sleeping, _) => BatteryStatus::Sleeping,
                        (ConnectionState::Disconnected, _) => BatteryStatus::Disconnected,
                    }
                };
                BatteryDevice {
                    id: self.stable_id.child(&st.child_key()).to_string(),
                    name: st.model.display_name().to_owned(),
                    kind: if st.model.is_keyboard() {
                        BatteryKind::Keyboard
                    } else {
                        BatteryKind::Mouse
                    },
                    connection: ConnectionKind::Wireless24,
                    status,
                    percent: st.battery_pct,
                    charging: st.charging,
                    read_at_s: st.read_at_s,
                    low_threshold_pct: 20,
                }
            })
            .collect();
        CapabilitySnapshot {
            batteries,
            ..Default::default()
        }
    }

    fn children(&self) -> Vec<LogicalDevice> {
        self.paired
            .values()
            .filter(|st| !st.unpaired)
            .map(|st| self.build_child(st))
            .collect()
    }

    fn wake(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut next = self.pair_retry.remaining(now);
        if self.col_pairs.is_none() {
            next = next.min(self.col1_reopen.remaining(now));
        }
        if self.col_kb.is_none() && self.col2_info.is_some() {
            next = next.min(self.col2_reopen.remaining(now));
        }
        if self.col_mouse.is_none() && self.col3_info.is_some() {
            next = next.min(self.col3_reopen.remaining(now));
        }
        for st in self.paired.values().filter(|s| !s.unpaired) {
            next = next.min(st.battery_retry.remaining(now));
            if st.model.is_mouse()
                && st.connection == ConnectionState::Online
                && !st.settings_loaded
            {
                next = next.min(st.settings_retry.remaining(now));
            }
        }
        Some(next.max(Duration::from_millis(50)))
    }

    fn tick(&mut self) -> Result<(), String> {
        let now = Instant::now();
        let deadline = now + self.job_budget;
        self.try_reopen_missing(now, false, Some(deadline));
        if self.pair_retry.is_due(now) {
            self.refresh_pairs(deadline)?;
        }
        self.poll_due_devices(false, deadline)?;
        if let Some(err) = self.missing_paired_handle_error() {
            self.last_ok = false;
            return Err(err);
        }
        self.last_ok = self.pairs_ok;
        Ok(())
    }

    fn set(&mut self, _control: ControlId, _value: ControlValue) -> Result<(), String> {
        Err("ROG Omni Receiver is read-only in this build (write commands disabled)".into())
    }

    fn set_target(
        &mut self,
        target: &DeviceId,
        control: ControlId,
        value: ControlValue,
    ) -> Result<(), String> {
        if !self.writes_enabled {
            return Err(
                "ROG Omni driver is read-only in this build (write commands disabled)".into(),
            );
        }
        #[cfg(test)]
        {
            let DeviceId::Id(child_id) = target else {
                return Err("unknown target device".into());
            };
            let pid = self
                .paired
                .values()
                .find(|st| !st.unpaired && &self.stable_id.child(&st.child_key()) == child_id)
                .map(|st| st.pid)
                .ok_or_else(|| format!("unknown target device {target:?}"))?;
            self.apply_child_write(pid, control, value)
        }
        #[cfg(not(test))]
        {
            let _ = (target, control, value);
            Err("ROG Omni driver is read-only in this build (write commands disabled)".into())
        }
    }

    fn reapply(&mut self) -> Result<(), String> {
        // After system resume: replace stale handles (respecting job deadline between opens),
        // refresh pair list, and re-read battery + settings once (#4).
        let now = Instant::now();
        let deadline = now + self.job_budget;
        self.reopen_all_handles(now, deadline);
        self.refresh_pairs(deadline)?;
        self.poll_due_devices(true, deadline)?;
        if let Some(err) = self.missing_paired_handle_error() {
            self.last_ok = false;
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::specs::*;
    use super::*;
    use crate::modules::devices::Devices;
    use crate::modules::hid::HidCommandRule;
    use crate::modules::hid::fake::{FakeHid, FakeHidState};
    use crate::modules::registry::Registry;
    use crate::modules::tests::wait;
    use std::sync::{Arc, Mutex};
    use sysvane_wire::{Command, DeviceStatus, PROTOCOL};

    // Clearly synthetic test identifiers (same lengths as real Windows HID strings).
    const PATH_COL1: &str = r"\\?\hid#vid_0b05&pid_1ace&mi_02&col01#7&00000000&0&0000#{g}";
    const PATH_COL2: &str = r"\\?\hid#vid_0b05&pid_1ace&mi_02&col02#7&00000000&0&0001#{g}";
    const PATH_COL3: &str = r"\\?\hid#vid_0b05&pid_1ace&mi_02&col03#7&00000000&0&0002#{g}";
    const TEST_RETRY_STEPS: &[Duration] = &[
        Duration::from_millis(80),
        Duration::from_millis(160),
        Duration::from_millis(320),
    ];

    const TEST_WRITE_RULES_COL2: &[HidCommandRule] = &[
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x02, 0x12, 0x01],
            min_len: 3,
            max_len: 3,
            read_query: true,
            source: "test fixture: kb power",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x02, 0x51, 0x38],
            min_len: 6,
            max_len: 6,
            read_query: false,
            source: "test fixture: kb sleep write",
        },
    ];

    const TEST_WRITE_RULES_COL3: &[HidCommandRule] = &[
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x12, 0x07],
            min_len: 3,
            max_len: 3,
            read_query: true,
            source: "test fixture: mouse power",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x12, 0x00],
            min_len: 3,
            max_len: 3,
            read_query: true,
            source: "test fixture: mouse profile",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x7D, 0x20, 0x02],
            min_len: 4,
            max_len: 4,
            read_query: true,
            source: "test fixture: mouse booster",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x12, 0x04, 0x00],
            min_len: 4,
            max_len: 4,
            read_query: true,
            source: "test fixture: mouse polling rate",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x12, 0x04, 0x02],
            min_len: 4,
            max_len: 4,
            read_query: true,
            source: "test fixture: mouse dpi",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x12, 0x03, 0x00],
            min_len: 4,
            max_len: 4,
            read_query: true,
            source: "test fixture: mouse lighting",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x51, 0x31],
            min_len: 6,
            max_len: 10,
            read_query: false,
            source: "test fixture: mouse dpi/polling write",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x51, 0x37],
            min_len: 8,
            max_len: 8,
            read_query: false,
            source: "test fixture: mouse energy write",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x51, 0x28],
            min_len: 13,
            max_len: 13,
            read_query: false,
            source: "test fixture: mouse lighting write",
        },
        HidCommandRule {
            kind: HidReportKind::Output,
            prefix: &[0x03, 0x50, 0x03],
            min_len: 3,
            max_len: 3,
            read_query: false,
            source: "test fixture: mouse save",
        },
    ];

    const TEST_WRITE_SPEC_COL2: DeviceSpec = DeviceSpec {
        allowlist: crate::modules::hid::HidAllowlist::new(TEST_WRITE_RULES_COL2),
        ..SPEC_COL2_KEYBOARD
    };
    const TEST_WRITE_SPEC_COL3: DeviceSpec = DeviceSpec {
        allowlist: crate::modules::hid::HidAllowlist::new(TEST_WRITE_RULES_COL3),
        ..SPEC_COL3_MOUSE
    };

    fn sample_collections() -> Vec<HidDeviceInfo> {
        let base = HidDeviceInfo {
            path: PATH_COL1.into(),
            vid: RECEIVER_VID,
            pid: RECEIVER_PID,
            version: 0x0708,
            usage_page: COL_PAIRS_USAGE_PAGE,
            usage: COL_USAGE,
            interface: Some(2),
            input_report_len: 64,
            output_report_len: 64,
            feature_report_len: 0,
            manufacturer: Some("ASUSTeK (fake)".into()),
            product: Some("ROG OMNI RECEIVER (fake)".into()),
            serial: Some("OMNIFAKESER0".into()),
            container_id: Some("00000000-0000-4000-8000-000000000001".into()),
        };
        vec![
            base.clone(),
            HidDeviceInfo {
                path: PATH_COL2.into(),
                usage_page: COL_KEYBOARD_USAGE_PAGE,
                ..base.clone()
            },
            HidDeviceInfo {
                path: PATH_COL3.into(),
                usage_page: COL_MOUSE_USAGE_PAGE,
                ..base
            },
        ]
    }

    fn make_driver(
        bus: FakeHid,
        cols: &[HidDeviceInfo],
        writes_enabled: bool,
        drain_stale: bool,
    ) -> RogOmniDriver<FakeHid> {
        let (s2, s3) = if writes_enabled {
            (TEST_WRITE_SPEC_COL2, TEST_WRITE_SPEC_COL3)
        } else {
            (SPEC_COL2_KEYBOARD, SPEC_COL3_MOUSE)
        };
        RogOmniDriver {
            col_pairs: bus.open(&cols[0], &SPEC_COL1_PAIRS).ok(),
            col_kb: cols.get(1).and_then(|c| bus.open(c, &s2).ok()),
            col_mouse: cols.get(2).and_then(|c| bus.open(c, &s3).ok()),
            bus,
            stable_id: cols[0].stable_id(),
            is_stable: true,
            col1_info: cols[0].clone(),
            col2_info: cols.get(1).cloned(),
            col3_info: cols.get(2).cloned(),
            spec_col1: SPEC_COL1_PAIRS,
            spec_col2: s2,
            spec_col3: s3,
            col1_reopen: RetryBackoff::new(TEST_RETRY_STEPS),
            col2_reopen: RetryBackoff::new(TEST_RETRY_STEPS),
            col3_reopen: RetryBackoff::new(TEST_RETRY_STEPS),
            writes_enabled,
            paired: BTreeMap::new(),
            last_unknown_pids: Vec::new(),
            empty_pair_confirmations: 0,
            pair_retry: RetryBackoff::new(TEST_RETRY_STEPS),
            pair_interval: PAIR_POLL_INTERVAL,
            online_battery_interval: BATTERY_POLL_ONLINE,
            sleep_battery_interval: BATTERY_POLL_SLEEPING,
            retry_steps: TEST_RETRY_STEPS,
            query_budget: QUERY_BUDGET,
            job_budget: JOB_BUDGET,
            drain_stale,
            pairs_ok: false,
            last_ok: false,
            clock: Box::new(|| 1_766_700_000),
        }
    }

    fn frame(head: &[u8]) -> Vec<u8> {
        let mut f = vec![0u8; 64];
        f[..head.len()].copy_from_slice(head);
        f
    }

    fn pair_frame(pids: &[u16]) -> Vec<u8> {
        let mut f = frame(&[0x01, 0xA0, 0x00, 0x00, 0x00]);
        for (i, pid) in pids.iter().enumerate() {
            let [lo, hi] = pid.to_le_bytes();
            f[5 + i * 4] = lo;
            f[5 + i * 4 + 1] = hi;
        }
        f
    }

    fn kb_power_frame(pct: u8, charging: bool, sleep: u8) -> Vec<u8> {
        let mut f = frame(&[0x02, 0x12, 0x01]);
        f[6] = pct;
        f[7] = sleep;
        f[9] = u8::from(charging);
        f
    }

    fn mouse_power_frame(pct: u8, charging: bool, sleep: u8, warn: u8) -> Vec<u8> {
        let mut f = frame(&[0x03, 0x12, 0x07]);
        f[5] = pct;
        f[6] = sleep;
        f[7] = warn;
        f[10] = u8::from(charging);
        f
    }

    fn push_mouse_settings(
        s: &Arc<Mutex<FakeHidState>>,
        booster: bool,
        active_profile: u8,
        rate_byte: u8,
        dpis: [i64; 4],
        include_lighting: bool,
    ) {
        let mut g = s.lock().unwrap();
        let mut b = frame(&[0x03, 0x7D, 0x20, 0x02]);
        b[5] = u8::from(booster);
        g.reads.push_back(Ok(b));

        let mut prof = frame(&[0x03, 0x12, 0x00, 0x00]);
        prof[12] = active_profile;
        g.reads.push_back(Ok(prof));

        let mut pr = frame(&[0x03, 0x12, 0x04, 0x00]);
        pr[13] = rate_byte;
        g.reads.push_back(Ok(pr));

        let mut d = frame(&[0x03, 0x12, 0x04, 0x02]);
        for (i, v) in dpis.iter().enumerate() {
            let raw = ((v - 50) / 50) as u16;
            let [lo, hi] = raw.to_le_bytes();
            d[5 + i * 4] = lo;
            d[5 + i * 4 + 1] = hi;
        }
        g.reads.push_back(Ok(d));

        if include_lighting {
            let mut rgb = frame(&[0x03, 0x12, 0x03, 0x00]);
            rgb[5] = 0x00;
            rgb[6] = 65;
            rgb[7] = 0x3E;
            rgb[8] = 0xCF;
            rgb[9] = 0x8E;
            g.reads.push_back(Ok(rgb));
        }
    }

    #[test]
    fn per_collection_specs_enforce_exact_lengths_and_refuse_cross_collection_and_writes() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        for c in &cols {
            bus.add(c.clone());
        }
        // Wrong usage page refused right inside bus.open() (#14).
        assert!(matches!(
            bus.open(&cols[1], &SPEC_COL1_PAIRS),
            Err(HidError::Refused(_))
        ));
        assert!(matches!(
            bus.open(&cols[0], &SPEC_COL3_MOUSE),
            Err(HidError::Refused(_))
        ));

        // Cross-collection report IDs refused at allowlist layer.
        assert!(
            SPEC_COL1_PAIRS
                .allowlist
                .check(HidReportKind::Output, &[0x02, 0x12, 0x01], true)
                .is_err()
        );
        assert!(
            SPEC_COL2_KEYBOARD
                .allowlist
                .check(HidReportKind::Output, &[0x03, 0x12, 0x07], true)
                .is_err()
        );
        assert!(
            SPEC_COL3_MOUSE
                .allowlist
                .check(HidReportKind::Output, &[0x01, 0xA0, 0x00, 0x00], true)
                .is_err()
        );

        // Trailing bytes rejected (#7: max_len == prefix.len()).
        assert!(
            SPEC_COL1_PAIRS
                .allowlist
                .check(HidReportKind::Output, &[0x01, 0xA0, 0x00, 0x00, 0xFF], true)
                .is_err()
        );
        assert!(
            SPEC_COL2_KEYBOARD
                .allowlist
                .check(HidReportKind::Output, &[0x02, 0x12, 0x01, 0x00], true)
                .is_err()
        );
        assert!(
            SPEC_COL3_MOUSE
                .allowlist
                .check(HidReportKind::Output, &[0x03, 0x12, 0x07, 0x00], true)
                .is_err()
        );

        // Every write and forbidden opcode rejected.
        for (spec, pkt) in [
            (
                &SPEC_COL2_KEYBOARD,
                &[0x02, 0x51, 0x38, 0x00, 0x00, 0x03][..],
            ),
            (&SPEC_COL2_KEYBOARD, &[0x02, 0x50, 0x55][..]),
            (&SPEC_COL3_MOUSE, &[0x03, 0x51, 0x31, 0x00, 0x00, 31, 0][..]),
            (
                &SPEC_COL3_MOUSE,
                &[0x03, 0x51, 0x37, 0x00, 0x00, 3, 0, 20][..],
            ),
            (&SPEC_COL3_MOUSE, &[0x03, 0x51, 0x28, 0x00, 0x00, 0, 50][..]),
            (&SPEC_COL3_MOUSE, &[0x03, 0x50, 0x03][..]),
            (&SPEC_COL1_PAIRS, &[0x01, 0xA1, 0x00, 0x00][..]),
        ] {
            assert!(
                spec.allowlist
                    .check(HidReportKind::Output, pkt, false)
                    .is_err()
            );
            assert!(
                spec.allowlist
                    .check(HidReportKind::Output, pkt, true)
                    .is_err()
            );
        }
        for spec in SPECS {
            assert!(matches!(
                spec.match_rule,
                crate::modules::registry::MatchRule::Hid {
                    usage_page: Some(_),
                    usage: Some(0x0001),
                    interface: Some(2),
                    ..
                }
            ));
        }
    }

    #[test]
    fn driver_entry_spawns_host_and_handles_missing_optional_collections() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        // Only col01 present -> col02/col03 missing (logged, no 50 ms spin!).
        bus.add(cols[0].clone());
        let mut reg = Registry::new();
        reg.register(driver_entry(bus.clone()));
        let devices = Devices::with_registry(false, |_| Ok(()), vec![], Vec::new, Arc::new(reg));
        assert!(devices.submit_hid_snapshot(vec![cols[0].clone()]));
        wait("receiver spawned via driver_entry", || {
            devices.snapshot().len() == 2
        });
        devices.shutdown();
    }

    #[test]
    fn regression_1_no_tight_50ms_retry_loop_on_error_or_missing_collection() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        // Queue a write failure on col01.
        s1.lock().unwrap().fail_write = Some(HidError::Io("transient".into()));
        let mut driver = make_driver(bus, &cols, false, false);
        assert!(driver.start().is_err());
        // Wake MUST respect retry backoff (80 ms), NOT spin at 50 ms.
        let wait_dur = driver.wake().unwrap();
        assert!(
            wait_dur >= Duration::from_millis(60),
            "expected backoff >= 60ms, got {wait_dur:?}"
        );
        // Even with col02/col03 missing, a paired device schedules retry backoff instead of 50 ms.
        driver.col_kb = None;
        driver.paired.insert(
            PID_AZOTH,
            PairedState::new(PID_AZOTH, SupportedModel::Azoth, TEST_RETRY_STEPS),
        );
        driver.poll_keyboard(PID_AZOTH, Instant::now() + JOB_BUDGET);
        assert!(
            driver.paired[&PID_AZOTH]
                .battery_retry
                .remaining(Instant::now())
                >= Duration::from_millis(60)
        );
    }

    #[test]
    fn regression_2_transient_error_clears_back_to_ok_via_clear_error() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        bus.add(cols[1].clone());
        bus.add(cols[2].clone());
        s1.lock().unwrap().fail_write = Some(HidError::PermissionDenied);

        let mut driver = make_driver(bus.clone(), &cols, false, false);
        assert!(driver.start().is_err());
        assert!(!driver.clear_error());

        // Recovery on next due poll restores col_pairs & clear_error() == true.
        driver.col1_reopen.reset_due();
        driver.pair_retry.reset_due();
        s1.lock().unwrap().reads.push_back(Ok(pair_frame(&[])));
        assert!(driver.tick().is_ok());
        assert!(driver.clear_error());
    }

    #[test]
    fn regression_3_booster_timeout_never_guesses_false_and_retries_settings() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let s3 = bus.add(cols[2].clone());
        let mut driver = make_driver(bus, &cols, false, false);

        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_KERIS_II_ACE_A])));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(72, false, 3, 20)));
        // Booster times out (no reply queued), profile = 2, polling rate = 0x53 (4000 Hz Booster).
        let mut g = s3.lock().unwrap();
        g.reads.push_back(Err(HidError::Timeout));
        let mut prof = frame(&[0x03, 0x12, 0x00, 0x00]);
        prof[12] = 2;
        g.reads.push_back(Ok(prof));
        let mut pr = frame(&[0x03, 0x12, 0x04, 0x00]);
        pr[13] = 0x53;
        g.reads.push_back(Ok(pr));
        drop(g);

        driver.start().unwrap();
        let st = &driver.paired[&PID_KERIS_II_ACE_A];
        assert_eq!(st.booster, None, "must NOT guess false on timeout");
        assert_eq!(
            st.polling_rate, None,
            "must NOT misdecode 0x53 as 1000 Hz when Booster is unknown"
        );
        assert!(!st.settings_loaded, "incomplete settings MUST retry later");

        // Retry succeeds with Booster = true -> ONLY missing fields are queried (profile already known).
        driver
            .paired
            .get_mut(&PID_KERIS_II_ACE_A)
            .unwrap()
            .settings_retry
            .reset_due();
        {
            let mut g = s3.lock().unwrap();
            let mut b = frame(&[0x03, 0x7D, 0x20, 0x02]);
            b[5] = 1;
            g.reads.push_back(Ok(b));
            let mut pr = frame(&[0x03, 0x12, 0x04, 0x00]);
            pr[13] = 0x53;
            g.reads.push_back(Ok(pr));
            let mut d = frame(&[0x03, 0x12, 0x04, 0x02]);
            for (i, v) in [400i64, 800, 1600, 3200].iter().enumerate() {
                let raw = ((v - 50) / 50) as u16;
                let [lo, hi] = raw.to_le_bytes();
                d[5 + i * 4] = lo;
                d[5 + i * 4 + 1] = hi;
            }
            g.reads.push_back(Ok(d));
        }
        driver.tick().unwrap();
        let st = &driver.paired[&PID_KERIS_II_ACE_A];
        assert_eq!(st.booster, Some(true));
        assert_eq!(st.polling_rate, Some(PollingRate::Hz4000));
        assert!(st.settings_loaded);
        // Active DPI profile 2 displays 800 DPI (NOT hardcoded profile 1 = 400 DPI) (#9).
        let child = driver.build_child(st);
        assert!(child.controls.contains(&Control {
            id: ControlId::Setting(SettingKey::new("dpi")),
            value: ControlValue::Int(800),
        }));
        assert!(
            child.rgb_devices.is_empty(),
            "read-only build must not emit clickable rgb_devices"
        );
    }

    #[test]
    fn regression_8_timeout_consistency_and_never_flips_sleeping_to_online() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        bus.add(cols[1].clone());
        bus.add(cols[2].clone());
        let mut driver = make_driver(bus, &cols, false, false);

        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH, PID_KERIS_II_ACE_A])));
        // Both KB and mouse time out on first read.
        driver.start().unwrap();
        let kb = &driver.paired[&PID_AZOTH];
        let mouse = &driver.paired[&PID_KERIS_II_ACE_A];
        assert_eq!(kb.connection, mouse.connection);
        assert_eq!(kb.connection, ConnectionState::Online);
        assert_eq!(kb.battery_pct, None);
        assert_eq!(mouse.battery_pct, None);

        // Azoth enters Sleeping (FF AA), then times out -> MUST stay Sleeping!
        let st = driver.paired.get_mut(&PID_AZOTH).unwrap();
        st.connection = ConnectionState::Sleeping;
        st.battery_pct = Some(88);
        st.read_at_s = Some(1_766_700_000);
        st.consecutive_timeouts = 0;
        st.battery_retry.reset_due();
        driver.poll_keyboard(PID_AZOTH, Instant::now() + JOB_BUDGET);
        let kb = &driver.paired[&PID_AZOTH];
        assert_eq!(kb.connection, ConnectionState::Sleeping);
        assert_eq!(kb.battery_pct, Some(88));

        // Online mouse timing out 3 consecutive times degrades to Unreadable (battery_pct = None).
        let mst = driver.paired.get_mut(&PID_KERIS_II_ACE_A).unwrap();
        mst.connection = ConnectionState::Online;
        mst.battery_pct = Some(55);
        mst.read_at_s = Some(1_766_700_000);
        mst.consecutive_timeouts = 0;
        for _ in 0..MAX_CONSECUTIVE_TIMEOUTS {
            driver.poll_mouse(PID_KERIS_II_ACE_A, true, Instant::now() + JOB_BUDGET);
        }
        assert_eq!(driver.paired[&PID_KERIS_II_ACE_A].battery_pct, None);
    }

    #[test]
    fn regression_5_drain_stale_and_empty_frame_stop_early() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let mut col = bus.open(&cols[0], &SPEC_COL1_PAIRS).unwrap();

        // Non-timeout error during drain_stale=true propagates cleanly.
        s1.lock()
            .unwrap()
            .reads
            .push_back(Err(HidError::Disconnected));
        assert_eq!(
            query_matching(&mut col, &pairs_request(), 2, QUERY_BUDGET, true),
            Err(HidError::Disconnected)
        );

        // Empty frame [0x03, 0, 0, 0] stops reply loop immediately instead of reading 6 times.
        let s3 = bus.add(cols[2].clone());
        let mut mcol = bus.open(&cols[2], &SPEC_COL3_MOUSE).unwrap();
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(frame(&[0x03, 0x00, 0x00, 0x00])));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(50, false, 3, 20)));
        assert_eq!(
            query_matching(&mut mcol, &mouse_power_request(), 3, QUERY_BUDGET, false),
            Ok(None)
        );
        // Second queued frame was NOT consumed because empty frame stopped early.
        assert_eq!(s3.lock().unwrap().reads.len(), 1);
    }

    #[test]
    fn hosts_both_devices_handles_slot_swap_reopen_and_unpair_resets_state() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let s2 = bus.add(cols[1].clone());
        let s3 = bus.add(cols[2].clone());
        let mut driver = make_driver(bus, &cols, false, false);

        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH, PID_KERIS_II_ACE_A])));
        s2.lock()
            .unwrap()
            .reads
            .push_back(Ok(kb_power_frame(90, false, 2)));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(45, false, 1, 10)));
        push_mouse_settings(&s3, false, 1, 0x03, [400, 800, 1600, 3200], false);
        driver.start().unwrap();
        assert_eq!(
            driver.paired[&PID_KERIS_II_ACE_A].dpi_profiles,
            Some(vec![400, 800, 1600, 3200])
        );

        // Unpair requires 2 consecutive replies without mouse PID (single empty reply keeps it — #5).
        driver.pair_retry.reset_due();
        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH])));
        driver.tick().unwrap();
        let mst = &driver.paired[&PID_KERIS_II_ACE_A];
        assert!(mst.unpaired);
        assert_eq!(mst.dpi_profiles, None);
        assert_eq!(mst.polling_rate, None);
        assert_eq!(mst.booster, None);
        assert_eq!(mst.lighting, None);

        // reapply() reopens all 3 handles cleanly.
        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH, PID_KERIS_II_ACE_A])));
        s2.lock()
            .unwrap()
            .reads
            .push_back(Ok(kb_power_frame(88, false, 2)));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(44, false, 1, 10)));
        push_mouse_settings(&s3, false, 1, 0x03, [800, 1600, 3200, 6400], false);
        driver.reapply().unwrap();
        assert!(driver.col_pairs.is_some());
        assert!(driver.col_kb.is_some());
        assert!(driver.col_mouse.is_some());
        assert_eq!(
            driver.paired[&PID_KERIS_II_ACE_A].dpi_profiles,
            Some(vec![800, 1600, 3200, 6400])
        );
    }

    #[test]
    fn write_paths_require_baseline_reads_and_work_on_fake_device_only() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let s2 = bus.add(cols[1].clone());
        let s3 = bus.add(cols[2].clone());
        let mut driver = make_driver(bus, &cols, true, false);

        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH, PID_KERIS_II_ACE_A])));
        s2.lock()
            .unwrap()
            .reads
            .push_back(Ok(kb_power_frame(60, false, 3)));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(50, false, 3, 20)));
        push_mouse_settings(&s3, true, 2, 0x03, [400, 800, 1600, 3200], true);
        driver.start().unwrap();

        let kb_id = DeviceId::Id(driver.stable_id.child("pid-1a85"));
        let mouse_id = DeviceId::Id(driver.stable_id.child("pid-1b1a"));

        // DPI write MUST refuse when DPI colors haven't been read yet (#10).
        assert!(
            driver
                .set_target(
                    &mouse_id,
                    ControlId::Setting(SettingKey::new("dpi")),
                    ControlValue::Int(3200),
                )
                .is_err()
        );
        // Once baseline DPI colors are present, DPI write preserves active profile & color.
        driver
            .paired
            .get_mut(&PID_KERIS_II_ACE_A)
            .unwrap()
            .dpi_colors = Some(vec![
            [0xFF, 0x00, 0x00],
            [0x00, 0xFF, 0x00],
            [0x00, 0x00, 0xFF],
            [0xFF, 0xFF, 0x00],
        ]);
        driver
            .set_target(
                &mouse_id,
                ControlId::Setting(SettingKey::new("dpi")),
                ControlValue::Int(3200),
            )
            .unwrap();
        assert_eq!(
            driver.paired[&PID_KERIS_II_ACE_A].dpi_profiles,
            Some(vec![400, 3200, 1600, 3200])
        );
        driver
            .set_target(
                &mouse_id,
                ControlId::Setting(SettingKey::new("polling_rate")),
                ControlValue::Text("4000".into()),
            )
            .unwrap();
        driver
            .set_target(
                &mouse_id,
                ControlId::Setting(SettingKey::new("sleep_timeout")),
                ControlValue::Text("10".into()),
            )
            .unwrap();
        driver
            .set_target(
                &mouse_id,
                ControlId::RgbDevice,
                ControlValue::Text("static,112233,70".into()),
            )
            .unwrap();
        driver
            .set_target(
                &kb_id,
                ControlId::Setting(SettingKey::new("sleep_timeout")),
                ControlValue::Text("never".into()),
            )
            .unwrap();

        let mw = s3.lock().unwrap().writes.clone();
        assert!(
            mw.iter()
                .any(|w| w[..10] == [0x03, 0x51, 0x31, 0x01, 0x00, 63, 0, 0x00, 0xFF, 0x00])
        );
        assert!(mw.iter().any(|w| w[..13]
            == [
                0x03, 0x51, 0x28, 0x00, 0x00, 0x00, 70, 0x11, 0x22, 0x33, 0x00, 0x00, 0x00
            ]));
        assert!(mw.iter().any(|w| w[..3] == [0x03, 0x50, 0x03]));
        let kw = s2.lock().unwrap().writes.clone();
        assert!(
            kw.iter()
                .any(|w| w[..6] == [0x02, 0x51, 0x38, 0x00, 0x00, 0xFF])
        );

        // Full Devices pipeline rejects write on production read-only build.
        let ro_bus = FakeHid::default();
        for c in &cols {
            ro_bus.add(c.clone());
        }
        let mut reg = Registry::new();
        reg.register(driver_entry(ro_bus));
        let devices = Devices::with_registry(false, |_| Ok(()), vec![], Vec::new, Arc::new(reg));
        assert!(devices.submit_hid_snapshot(cols.clone()));
        wait("ro receiver started", || devices.snapshot().len() >= 2);
        assert!(devices.submit(Command {
            protocol: PROTOCOL,
            device: DeviceId::Id(cols[0].stable_id()),
            control: ControlId::Brightness,
            value: ControlValue::Int(50),
        }));
        wait("ro command rejected", || {
            devices
                .snapshot()
                .iter()
                .find(|d| d.id == DeviceId::Id(cols[0].stable_id()))
                .is_some_and(|d| d.status == DeviceStatus::Failed)
        });
        devices.shutdown();
    }

    #[test]
    fn read_matching_reply_skips_stale_packets_and_respects_deadline() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(frame(&[0x01, 0xEE, 0x01])));
        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(frame(&[0x02, 0x12, 0x01])));
        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH, PID_KERIS_II_ACE_A])));
        let mut col = bus.open(&cols[0], &SPEC_COL1_PAIRS).unwrap();
        let mut buf = [0u8; 64];
        let reply = read_matching_reply(
            &mut col,
            &pairs_request(),
            2,
            &mut buf,
            Instant::now() + QUERY_BUDGET,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            decode_pairs(&reply),
            Some(vec![PID_AZOTH, PID_KERIS_II_ACE_A])
        );

        // Already-expired deadline returns None immediately without reading.
        let expired = Instant::now() - Duration::from_millis(1);
        assert_eq!(
            read_matching_reply(&mut col, &pairs_request(), 2, &mut buf, expired),
            Ok(None)
        );
    }

    #[test]
    fn regression_5_defers_mouse_settings_when_job_budget_is_tight() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let s3 = bus.add(cols[2].clone());
        let mut driver = make_driver(bus, &cols, false, false);
        driver.job_budget = Duration::from_millis(200); // < SETTINGS_MIN_BUDGET (600 ms)

        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_KERIS_II_ACE_A])));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(66, false, 3, 20)));
        push_mouse_settings(&s3, true, 1, 0x53, [400, 800, 1600, 3200], false);

        driver.start().unwrap();
        let st = &driver.paired[&PID_KERIS_II_ACE_A];
        assert_eq!(st.battery_pct, Some(66));
        assert!(
            !st.settings_loaded,
            "mouse static settings must be deferred under tight job budget"
        );
        // Only the 1 battery query should have been sent during start().
        assert_eq!(s3.lock().unwrap().writes.len(), 1);
        assert!(
            st.settings_retry.remaining(Instant::now()) <= Duration::from_millis(150),
            "deferred settings should run on the next tick shortly after start()"
        );
    }

    #[test]
    fn round3_reg1_missing_kb_handle_surfaces_error_and_degrades_battery_after_3() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let s2 = bus.add(cols[1].clone());
        let s3 = bus.add(cols[2].clone());
        let mut driver = make_driver(bus.clone(), &cols, false, false);

        // Initial read succeeds for both KB (82%) and mouse (54%).
        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH, PID_KERIS_II_ACE_A])));
        s2.lock()
            .unwrap()
            .reads
            .push_back(Ok(kb_power_frame(82, false, 3)));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(54, false, 3, 20)));
        push_mouse_settings(&s3, false, 1, 0x03, [400, 800, 1600, 3200], false);
        driver.start().unwrap();
        assert!(driver.clear_error());

        // col01 timeout/malformed MUST keep last_ok = false (#1b).
        driver.pair_retry.reset_due();
        assert!(driver.tick().is_err());
        assert!(!driver.clear_error());

        // col02 removed / locked: missing handle surfaces error, mouse still reads, KB drops to Unreadable after 3!
        bus.remove(PATH_COL2);
        driver.col_kb = None;
        driver.pair_retry.reset_due();
        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH, PID_KERIS_II_ACE_A])));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(53, false, 3, 20)));
        driver
            .paired
            .get_mut(&PID_KERIS_II_ACE_A)
            .unwrap()
            .battery_retry
            .reset_due();
        for _ in 0..MAX_CONSECUTIVE_TIMEOUTS {
            driver
                .paired
                .get_mut(&PID_AZOTH)
                .unwrap()
                .battery_retry
                .reset_due();
            assert!(driver.tick().is_err());
            assert!(!driver.clear_error());
        }
        assert_eq!(driver.paired[&PID_AZOTH].battery_pct, None);
        assert_eq!(driver.paired[&PID_KERIS_II_ACE_A].battery_pct, Some(53));
    }

    #[test]
    fn round3_reg2_settings_retry_only_missing_caps_at_3_and_skips_rgb_read_only() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let s3 = bus.add(cols[2].clone());
        let mut driver = make_driver(bus, &cols, false, false);

        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_KERIS_II_ACE_A])));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(70, false, 3, 20)));
        // Booster fails (timeout); profile, rate (1000 Hz, high nibble 0), and DPI succeed.
        {
            let mut g = s3.lock().unwrap();
            g.reads.push_back(Err(HidError::Timeout));
            let mut prof = frame(&[0x03, 0x12, 0x00, 0x00]);
            prof[12] = 1;
            g.reads.push_back(Ok(prof));
            let mut pr = frame(&[0x03, 0x12, 0x04, 0x00]);
            pr[13] = 0x03;
            g.reads.push_back(Ok(pr));
            let mut d = frame(&[0x03, 0x12, 0x04, 0x02]);
            for (i, v) in [400i64, 800, 1600, 3200].iter().enumerate() {
                let raw = ((v - 50) / 50) as u16;
                let [lo, hi] = raw.to_le_bytes();
                d[5 + i * 4] = lo;
                d[5 + i * 4 + 1] = hi;
            }
            g.reads.push_back(Ok(d));
        }
        driver.start().unwrap();
        // Read-only mode MUST NEVER send 03 12 03 00.
        assert!(
            s3.lock()
                .unwrap()
                .writes
                .iter()
                .all(|w| w[..3] != [0x03, 0x12, 0x03])
        );
        assert_eq!(driver.paired[&PID_KERIS_II_ACE_A].settings_attempts, 1);

        // Next 2 retries ONLY send Booster (03 7D 20 02), NOT profile/rate/DPI again, then stop!
        let before = s3.lock().unwrap().writes.len();
        for _ in 0..2 {
            driver
                .paired
                .get_mut(&PID_KERIS_II_ACE_A)
                .unwrap()
                .settings_retry
                .reset_due();
            driver.tick().unwrap();
        }
        let added = s3.lock().unwrap().writes[before..].to_vec();
        assert_eq!(added.len(), 2);
        assert!(added.iter().all(|w| w[..4] == [0x03, 0x7D, 0x20, 0x02]));
        assert!(driver.paired[&PID_KERIS_II_ACE_A].settings_loaded);

        // 4th tick MUST send nothing for settings.
        let before4 = s3.lock().unwrap().writes.len();
        driver.tick().unwrap();
        assert_eq!(s3.lock().unwrap().writes.len(), before4);

        // Production COL3_READ_ONLY_RULES MUST NOT contain 03 12 03 00.
        assert!(
            COL3_READ_ONLY_RULES
                .iter()
                .all(|r| r.prefix != [0x03, 0x12, 0x03, 0x00])
        );
    }

    #[test]
    fn round3_reg4_reapply_respects_deadline_between_opens() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        for c in &cols {
            bus.add(c.clone());
        }
        let mut driver = make_driver(bus, &cols, false, false);
        assert!(driver.col_pairs.is_some());
        let expired = Instant::now() - Duration::from_millis(1);
        driver.reopen_all_handles(Instant::now(), expired);
        // Expired deadline defers reopening to the next tick() instead of blocking synchronously.
        assert!(driver.col_pairs.is_none());
        assert!(driver.col_kb.is_none());
        assert!(driver.col_mouse.is_none());

        driver.try_reopen_missing(Instant::now(), false, Some(Instant::now() + JOB_BUDGET));
        assert!(driver.col_pairs.is_some());
        assert!(driver.col_kb.is_some());
        assert!(driver.col_mouse.is_some());
    }

    #[test]
    fn round3_reg5_empty_pair_list_requires_two_consecutive_reads_before_unpair() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let s2 = bus.add(cols[1].clone());
        let s3 = bus.add(cols[2].clone());
        let mut driver = make_driver(bus, &cols, false, false);

        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH, PID_KERIS_II_ACE_A])));
        s2.lock()
            .unwrap()
            .reads
            .push_back(Ok(kb_power_frame(80, false, 3)));
        s3.lock()
            .unwrap()
            .reads
            .push_back(Ok(mouse_power_frame(60, false, 3, 20)));
        push_mouse_settings(&s3, false, 1, 0x03, [400, 800, 1600, 3200], false);
        driver.start().unwrap();

        // First empty pair list (e.g. rogue Armoury Crate frame 01 A0 xx yy) MUST keep devices!
        driver.pair_retry.reset_due();
        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(frame(&[0x01, 0xA0, 0x05, 0x01])));
        driver.tick().unwrap();
        assert!(!driver.paired[&PID_AZOTH].unpaired);
        assert!(!driver.paired[&PID_KERIS_II_ACE_A].unpaired);

        // Second consecutive empty pair list confirms and unpairs both cleanly.
        driver.pair_retry.reset_due();
        s1.lock().unwrap().reads.push_back(Ok(pair_frame(&[])));
        driver.tick().unwrap();
        assert!(driver.paired[&PID_AZOTH].unpaired);
        assert!(driver.paired[&PID_KERIS_II_ACE_A].unpaired);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "reads real ROG Omni Receiver (0B05:1ACE) only when SYSVANE_HW_READ=1"]
    fn hw_probe_read_only() {
        if std::env::var("SYSVANE_HW_READ").as_deref() != Ok("1") {
            eprintln!("skipped: set SYSVANE_HW_READ=1 to run");
            return;
        }
        let step = std::env::var("SYSVANE_HW_STEP").unwrap_or_else(|_| "0".into());
        if step != "0" && step != "1" {
            panic!("invalid SYSVANE_HW_STEP={step:?} (expected \"0\" or \"1\")");
        }

        let bus = crate::modules::hid::WinHid;
        let found = bus
            .list_filtered(&[(RECEIVER_VID, RECEIVER_PID)])
            .expect("list_filtered failed");

        let find_one = |spec: &DeviceSpec, col: u8, page: u16| -> Option<HidDeviceInfo> {
            found
                .iter()
                .find(|c| spec.match_rule.matches_hid(c) && is_vendor_collection(c, col, page))
                .cloned()
        };
        let col1 = find_one(&SPEC_COL1_PAIRS, 1, COL_PAIRS_USAGE_PAGE);
        let col2 = find_one(&SPEC_COL2_KEYBOARD, 2, COL_KEYBOARD_USAGE_PAGE);
        let col3 = find_one(&SPEC_COL3_MOUSE, 3, COL_MOUSE_USAGE_PAGE);

        let mut matched_count = 0usize;
        for (label, item) in [("col01", &col1), ("col02", &col2), ("col03", &col3)] {
            if let Some(c) = item {
                matched_count += 1;
                // Intentionally omit serial, ContainerId, and device path from stdout.
                println!(
                    "{label}: interface={:?} usage_page=0x{:04X} usage=0x{:04X} in_len={} out_len={} feat_len={}",
                    c.interface,
                    c.usage_page,
                    c.usage,
                    c.input_report_len,
                    c.output_report_len,
                    c.feature_report_len
                );
            } else {
                println!("{label}: missing");
            }
        }
        assert_eq!(
            matched_count, 3,
            "expected exactly 3 matching MI_02 collections"
        );

        if step == "0" {
            println!("step=0 complete (0 bytes sent)");
            return;
        }

        fn fmt_hex_16(bytes: &[u8], mask_pair_extra: bool) -> String {
            bytes
                .iter()
                .take(16)
                .enumerate()
                .map(|(i, b)| {
                    // Mask undocumented slot bytes [2..=3] of each 4-byte pair slot starting at [5].
                    if mask_pair_extra && i >= 5 && ((i - 5) % 4 >= 2) {
                        "**".to_owned()
                    } else {
                        format!("{b:02X}")
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        }

        // 1. Pair list (col01) — sent ONCE.
        let mut h1 = open_logged(&bus, col1.as_ref().unwrap(), &SPEC_COL1_PAIRS, "col01")
            .expect("open col01 failed");
        let pair_req = pairs_request();
        let pids = match query_matching(&mut h1, &pair_req, 2, QUERY_BUDGET, true) {
            Ok(Some(raw)) => {
                println!(
                    "pairs raw[..16]=[{}] decoded={:?}",
                    fmt_hex_16(&raw, true),
                    decode_pairs(&raw)
                );
                decode_pairs(&raw).unwrap_or_default()
            }
            Ok(None) => {
                println!("pairs: timeout/empty");
                Vec::new()
            }
            Err(e) => {
                println!("pairs: error={e}");
                Vec::new()
            }
        };

        // 2. Keyboard power (col02) — ONLY if Azoth is paired; sent ONCE.
        if pids.contains(&PID_AZOTH) {
            match open_logged(&bus, col2.as_ref().unwrap(), &SPEC_COL2_KEYBOARD, "col02") {
                Ok(mut h2) => {
                    match query_matching(&mut h2, &keyboard_power_request(), 3, QUERY_BUDGET, true)
                    {
                        Ok(Some(raw)) => println!(
                            "kb_power raw[..16]=[{}] decoded={:?}",
                            fmt_hex_16(&raw, false),
                            decode_keyboard_power(&raw)
                        ),
                        Ok(None) => println!("kb_power: timeout/empty"),
                        Err(e) => println!("kb_power: error={e}"),
                    }
                }
                Err(e) => println!("col02 open error={e}"),
            }
        } else {
            println!("kb_power: skipped (Azoth 0x1A85 not in pair list)");
        }

        // 3. Mouse queries (col03) — ONLY if Keris II Ace is paired; each allowlisted command ONCE.
        if pids.contains(&PID_KERIS_II_ACE_A) || pids.contains(&PID_KERIS_II_ACE_B) {
            match open_logged(&bus, col3.as_ref().unwrap(), &SPEC_COL3_MOUSE, "col03") {
                Ok(mut h3) => {
                    let power = match query_matching(
                        &mut h3,
                        &mouse_power_request(),
                        3,
                        QUERY_BUDGET,
                        true,
                    ) {
                        Ok(Some(raw)) => {
                            let d = decode_mouse_power(&raw);
                            println!(
                                "mouse_power raw[..16]=[{}] decoded={d:?}",
                                fmt_hex_16(&raw, false)
                            );
                            d
                        }
                        Ok(None) => {
                            println!("mouse_power: timeout/empty");
                            None
                        }
                        Err(e) => {
                            println!("mouse_power: error={e}");
                            None
                        }
                    };
                    if !matches!(power, Some(PowerAnswer::Online { .. })) {
                        println!("mouse_settings: skipped (mouse not online: {power:?})");
                        return;
                    }
                    match query_matching(&mut h3, &mouse_profile_request(), 3, QUERY_BUDGET, true) {
                        Ok(Some(raw)) => println!(
                            "mouse_profile raw[..16]=[{}] decoded={:?}",
                            fmt_hex_16(&raw, false),
                            decode_mouse_active_dpi_profile(&raw)
                        ),
                        Ok(None) => println!("mouse_profile: timeout/empty"),
                        Err(e) => println!("mouse_profile: error={e}"),
                    }
                    let booster = match query_matching(
                        &mut h3,
                        &mouse_booster_request(),
                        2,
                        QUERY_BUDGET,
                        true,
                    ) {
                        Ok(Some(raw)) => {
                            let d = decode_mouse_booster(&raw);
                            println!(
                                "mouse_booster raw[..16]=[{}] decoded={d:?}",
                                fmt_hex_16(&raw, false)
                            );
                            d
                        }
                        Ok(None) => {
                            println!("mouse_booster: timeout/empty");
                            None
                        }
                        Err(e) => {
                            println!("mouse_booster: error={e}");
                            None
                        }
                    };
                    match query_matching(
                        &mut h3,
                        &mouse_polling_rate_request(),
                        4,
                        QUERY_BUDGET,
                        true,
                    ) {
                        Ok(Some(raw)) => println!(
                            "mouse_polling raw[..16]=[{}] decoded={:?}",
                            fmt_hex_16(&raw, false),
                            decode_mouse_polling_rate(&raw, booster)
                        ),
                        Ok(None) => println!("mouse_polling: timeout/empty"),
                        Err(e) => println!("mouse_polling: error={e}"),
                    }
                    match query_matching(&mut h3, &mouse_dpi_request(), 4, QUERY_BUDGET, true) {
                        Ok(Some(raw)) => println!(
                            "mouse_dpi raw[..16]=[{}] decoded={:?}",
                            fmt_hex_16(&raw, false),
                            decode_mouse_dpi_profiles(&raw)
                        ),
                        Ok(None) => println!("mouse_dpi: timeout/empty"),
                        Err(e) => println!("mouse_dpi: error={e}"),
                    }
                }
                Err(e) => println!("col03 open error={e}"),
            }
        } else {
            println!("mouse_queries: skipped (Keris II Ace not in pair list)");
        }
    }

    #[test]
    fn round4_reg1_reopen_kb_before_pair_retry_clears_error_immediately() {
        let bus = FakeHid::default();
        let cols = sample_collections();
        let s1 = bus.add(cols[0].clone());
        let s2 = bus.add(cols[1].clone());
        let mut driver = make_driver(bus.clone(), &cols, false, false);

        s1.lock()
            .unwrap()
            .reads
            .push_back(Ok(pair_frame(&[PID_AZOTH])));
        s2.lock()
            .unwrap()
            .reads
            .push_back(Ok(kb_power_frame(80, false, 3)));
        driver.start().unwrap();
        assert!(driver.pairs_ok);
        assert!(driver.clear_error());

        // col02 temporarily disappears -> tick() fails and latches last_ok = false.
        bus.remove(PATH_COL2);
        driver.col_kb = None;
        driver.col2_reopen.reset_due();
        assert!(driver.tick().is_err());
        assert!(!driver.clear_error());

        // col02 comes back BEFORE pair_retry (60 s) is due -> error clears immediately on this tick!
        let s2b = bus.add(cols[1].clone());
        s2b.lock()
            .unwrap()
            .reads
            .push_back(Ok(kb_power_frame(79, false, 3)));
        driver.col2_reopen.reset_due();
        assert!(!driver.pair_retry.is_due(Instant::now()));
        assert!(driver.tick().is_ok());
        assert!(driver.col_kb.is_some());
        assert!(driver.clear_error());
    }
}
