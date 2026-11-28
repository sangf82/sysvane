//! Fan safety rules that no setting, file or caller can bypass. Pure logic: the caller passes `now`, so no
//! rule reads the clock or touches hardware. Emergency steps are not rate-limited (see `curve.rs`).

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// What a header is for. Closed: an unknown kind fails the whole config file, it is never mapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanKind {
    Pump,
    CpuFan,
    ChassisFan,
}

// TODO(owner): confirm before Phase 3
pub const PUMP_FLOOR_PCT: u8 = 60;
// TODO(owner): confirm before Phase 3
pub const CPU_FAN_FLOOR_PCT: u8 = 20;
// TODO(owner): confirm before Phase 3
pub const CRITICAL_TEMP_C: f32 = 85.0;
// TODO(owner): confirm before Phase 3
pub const CRITICAL_RELEASE_C: f32 = 75.0;
// TODO(owner): confirm before Phase 3
pub const CRITICAL_HOLD: Duration = Duration::from_secs(10);
// TODO(owner): confirm before Phase 3
pub const STALE_TIMEOUT: Duration = Duration::from_secs(5);
// TODO(owner): confirm before Phase 3
pub const STALE_RECOVER: Duration = Duration::from_secs(10);

pub const fn floor_pct(kind: FanKind) -> u8 {
    match kind {
        FanKind::Pump => PUMP_FLOOR_PCT,
        FanKind::CpuFan => CPU_FAN_FLOOR_PCT,
        FanKind::ChassisFan => 0,
    }
}

/// A duty already inside the safe range for its kind. Only `clamp_duty` builds one (and `FULL`), so a
/// backend cannot be handed a raw, unclamped value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SafeDuty(u8);

impl SafeDuty {
    pub const FULL: SafeDuty = SafeDuty(100);

    pub fn pct(self) -> u8 {
        self.0
    }
}

/// Clamps a requested duty into `floor..=100`. Any integer is accepted, so hostile input becomes a legal value.
pub fn clamp_duty(kind: FanKind, duty: i64) -> SafeDuty {
    SafeDuty(duty.clamp(i64::from(floor_pct(kind)), 100) as u8)
}

/// What the fans must do this tick, from the temperature history alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thermal {
    /// Settled readings: the curve applies.
    Normal,
    /// No settled readings yet (start-up, or a gap before settling): take no control. Owned headers stay put.
    Hold,
    /// At or above the critical temperature: every managed fan to 100%, at once.
    Critical,
    /// Readings lost for longer than the timeout: 100%, then BIOS auto.
    Stale,
}

/// Temperature history for the override and the failsafe. Starts unsettled: no control until settled.
#[derive(Debug, Default)]
pub struct Guard {
    last_valid: Option<Instant>,
    /// Valid readings have run for `STALE_RECOVER` since start, or since the last stale period.
    settled: bool,
    /// Start of the current run of valid readings, while not yet settled.
    run_start: Option<Instant>,
    /// A settled period ended with readings lost; cleared only when settled again.
    stale: bool,
    critical: bool,
    /// Start of the current run below `CRITICAL_RELEASE_C` while critical.
    cool_since: Option<Instant>,
}

impl Guard {
    /// Feeds one reading (`None` = missing or failed) taken at `now`, and returns what the fans must do.
    pub fn observe(&mut self, temp: Option<f32>, now: Instant) -> Thermal {
        match temp.filter(|t| t.is_finite()) {
            Some(t) => {
                self.last_valid = Some(now);
                self.track_critical(t, now);
                let start = *self.run_start.get_or_insert(now);
                if now.duration_since(start) >= STALE_RECOVER {
                    self.settled = true;
                    self.stale = false;
                }
            }
            None => self.run_start = None,
        }
        if self.settled
            && self
                .last_valid
                .is_some_and(|last| now.duration_since(last) > STALE_TIMEOUT)
        {
            self.settled = false;
            self.stale = true;
            self.run_start = None;
        }
        if self.stale {
            Thermal::Stale
        } else if self.critical {
            Thermal::Critical
        } else if self.settled {
            Thermal::Normal
        } else {
            Thermal::Hold
        }
    }

    fn track_critical(&mut self, t: f32, now: Instant) {
        if t >= CRITICAL_TEMP_C {
            self.critical = true;
            self.cool_since = None;
        } else if self.critical && t < CRITICAL_RELEASE_C {
            let since = *self.cool_since.get_or_insert(now);
            if now.duration_since(since) >= CRITICAL_HOLD {
                self.critical = false;
                self.cool_since = None;
            }
        } else {
            self.cool_since = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, secs: u64) -> Instant {
        t0 + Duration::from_secs(secs)
    }

    /// Valid 40 C readings every second from `t0` to `t0 + 10 s`: settled from the last one on.
    fn settle(g: &mut Guard, t0: Instant) {
        for s in 0..=10 {
            assert_eq!(
                g.observe(Some(40.0), at(t0, s)),
                if s < 10 {
                    Thermal::Hold
                } else {
                    Thermal::Normal
                }
            );
        }
    }

    #[test]
    fn hostile_duties_clamp_to_the_floor_and_the_ceiling() {
        for hostile in [0, -1, -1000, i64::MIN, i64::MAX] {
            let pump = clamp_duty(FanKind::Pump, hostile).pct();
            let cpu = clamp_duty(FanKind::CpuFan, hostile).pct();
            assert!(
                (PUMP_FLOOR_PCT..=100).contains(&pump),
                "pump {pump} for {hostile}"
            );
            assert!(
                (CPU_FAN_FLOOR_PCT..=100).contains(&cpu),
                "cpu {cpu} for {hostile}"
            );
        }
        assert_eq!(clamp_duty(FanKind::Pump, 0).pct(), 60);
        assert_eq!(clamp_duty(FanKind::CpuFan, 0).pct(), 20);
        assert_eq!(clamp_duty(FanKind::Pump, 59).pct(), 60);
        assert_eq!(clamp_duty(FanKind::Pump, 101).pct(), 100);
        assert_eq!(clamp_duty(FanKind::ChassisFan, -5).pct(), 0);
        assert_eq!(clamp_duty(FanKind::ChassisFan, 150).pct(), 100);
        assert_eq!(SafeDuty::FULL.pct(), 100);
    }

    #[test]
    fn no_control_until_settled_and_none_at_start_stays_hold() {
        let t0 = Instant::now();
        let mut g = Guard::default();
        for s in 0..=60 {
            assert_eq!(g.observe(None, at(t0, s)), Thermal::Hold);
        }
        let mut g = Guard::default();
        for s in 0..9 {
            assert_eq!(
                g.observe(Some(40.0), at(t0, s)),
                Thermal::Hold,
                "{s} s is not settled"
            );
        }
    }

    #[test]
    fn settled_readings_give_normal() {
        let t0 = Instant::now();
        let mut g = Guard::default();
        settle(&mut g, t0);
        assert_eq!(g.observe(Some(50.0), at(t0, 11)), Thermal::Normal);
    }

    #[test]
    fn critical_from_start_up_is_not_held_back() {
        let t0 = Instant::now();
        let mut g = Guard::default();
        assert_eq!(g.observe(Some(90.0), t0), Thermal::Critical);
    }

    #[test]
    fn critical_at_85_holds_until_below_75_for_10_seconds() {
        let t0 = Instant::now();
        let mut g = Guard::default();
        settle(&mut g, t0);
        assert_eq!(
            g.observe(Some(84.9), at(t0, 11)),
            Thermal::Normal,
            "below 85 is not critical"
        );
        assert_eq!(
            g.observe(Some(85.0), at(t0, 12)),
            Thermal::Critical,
            "85 exactly is critical"
        );
        assert_eq!(g.observe(Some(74.9), at(t0, 13)), Thermal::Critical);
        assert_eq!(
            g.observe(Some(74.9), at(t0, 22)),
            Thermal::Critical,
            "9 s below 75 is not enough"
        );
        assert_eq!(
            g.observe(Some(74.9), at(t0, 23)),
            Thermal::Normal,
            "10 s below 75 releases"
        );
    }

    #[test]
    fn a_reading_between_75_and_85_restarts_the_cool_timer() {
        let t0 = Instant::now();
        let mut g = Guard::default();
        settle(&mut g, t0);
        g.observe(Some(90.0), at(t0, 11));
        g.observe(Some(74.0), at(t0, 12));
        assert_eq!(g.observe(Some(80.0), at(t0, 15)), Thermal::Critical);
        g.observe(Some(74.0), at(t0, 16));
        assert_eq!(
            g.observe(Some(74.0), at(t0, 25)),
            Thermal::Critical,
            "timer restarted at 16 s"
        );
        assert_eq!(g.observe(Some(74.0), at(t0, 26)), Thermal::Normal);
    }

    #[test]
    fn stale_after_more_than_5_seconds_without_a_reading() {
        let t0 = Instant::now();
        let mut g = Guard::default();
        settle(&mut g, t0);
        for s in 11..=15 {
            assert_eq!(
                g.observe(None, at(t0, s)),
                Thermal::Normal,
                "{s} s: 5 s since the last reading is not stale"
            );
        }
        assert_eq!(g.observe(None, at(t0, 16)), Thermal::Stale);
    }

    #[test]
    fn stale_recovers_only_after_10_seconds_of_valid_readings() {
        let t0 = Instant::now();
        let mut g = Guard::default();
        settle(&mut g, t0);
        g.observe(None, at(t0, 16));
        assert_eq!(g.observe(Some(40.0), at(t0, 17)), Thermal::Stale);
        assert_eq!(
            g.observe(Some(40.0), at(t0, 26)),
            Thermal::Stale,
            "9 s of readings"
        );
        assert_eq!(
            g.observe(Some(40.0), at(t0, 27)),
            Thermal::Normal,
            "10 s of readings"
        );
    }

    #[test]
    fn a_gap_during_recovery_restarts_the_10_second_count() {
        let t0 = Instant::now();
        let mut g = Guard::default();
        settle(&mut g, t0);
        g.observe(None, at(t0, 16));
        g.observe(Some(40.0), at(t0, 17));
        assert_eq!(g.observe(None, at(t0, 20)), Thermal::Stale);
        g.observe(Some(40.0), at(t0, 21));
        assert_eq!(
            g.observe(Some(40.0), at(t0, 30)),
            Thermal::Stale,
            "the count began at 21 s"
        );
        assert_eq!(g.observe(Some(40.0), at(t0, 31)), Thermal::Normal);
    }
}
