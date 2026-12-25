//! A validated fan curve and the ramp that follows it in normal operation. Emergency steps never go through
//! `Follower`; the engine writes them directly.

use super::safety::{FanKind, floor_pct};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const MIN_POINTS: usize = 2;
pub const MAX_POINTS: usize = 8;
/// A temperature move smaller than this keeps the held target, so a noisy sensor cannot hunt.
// TODO(owner): confirm before Phase 3
pub const HYSTERESIS_C: f32 = 2.0;
/// Normal curve transitions only: at most this many points of duty per second, up or down.
// TODO(owner): confirm before Phase 3
pub const RATE_PCT_PER_S: u128 = 10;

/// One `(temp_c, duty)` pair as written in `fan.toml`. Duty is signed so that a hostile value reaches
/// validation and is refused there, instead of failing the parse.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurvePoint {
    pub temp_c: f32,
    pub duty: i64,
}

/// A curve that passed `Curve::new`. Its only constructor validates, so every `Curve` is legal.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    points: Vec<(f32, u8)>,
}

impl Curve {
    pub fn new(kind: FanKind, points: &[CurvePoint]) -> Result<Self, String> {
        if !(MIN_POINTS..=MAX_POINTS).contains(&points.len()) {
            return Err(format!(
                "a curve needs {MIN_POINTS} to {MAX_POINTS} points, got {}",
                points.len()
            ));
        }
        let floor = i64::from(floor_pct(kind));
        for p in points {
            if !(20.0..=100.0).contains(&p.temp_c) {
                return Err(format!("temperature {} is outside 20 to 100 C", p.temp_c));
            }
            if !(floor..=100).contains(&p.duty) {
                return Err(format!("duty {} is outside {floor} to 100 %", p.duty));
            }
        }
        for pair in points.windows(2) {
            if pair[1].temp_c <= pair[0].temp_c {
                return Err("curve temperatures must strictly increase".to_owned());
            }
            if pair[1].duty < pair[0].duty {
                return Err("curve duty must not fall as temperature rises".to_owned());
            }
        }
        // Range-checked above, so the cast cannot truncate.
        Ok(Self {
            points: points.iter().map(|p| (p.temp_c, p.duty as u8)).collect(),
        })
    }

    /// Straight line between the two points around `temp`; flat beyond the ends. A non-finite `temp`
    /// (NaN, infinity) gives full speed: the safe answer when the reading cannot be trusted.
    pub fn duty_at(&self, temp: f32) -> u8 {
        if !temp.is_finite() {
            return 100;
        }
        let (first, last) = (self.points[0], self.points[self.points.len() - 1]);
        if temp <= first.0 {
            return first.1;
        }
        if temp >= last.0 {
            return last.1;
        }
        let i = self.points.partition_point(|p| p.0 <= temp);
        let ((t0, d0), (t1, d1)) = (self.points[i - 1], self.points[i]);
        let f = (temp - t0) / (t1 - t0);
        (f32::from(d0) + (f32::from(d1) - f32::from(d0)) * f).round() as u8
    }
}

/// Validates wire `FanCurvePoint` entries using the exact same rules as `Curve::new`.
pub fn validate_wire_curve(
    kind: FanKind,
    points: &[sysvane_wire::FanCurvePoint],
) -> Result<Curve, String> {
    let raw: Vec<CurvePoint> = points
        .iter()
        .map(|p| CurvePoint {
            temp_c: p.temp_c,
            duty: i64::from(p.duty_pct),
        })
        .collect();
    Curve::new(kind, &raw)
}

/// Follows a curve for one header: holds its target until the temperature moves by `HYSTERESIS_C`, then
/// ramps toward that target at `RATE_PCT_PER_S`, in both directions.
#[derive(Clone, Copy, Debug)]
pub struct Follower {
    held_temp: Option<f32>,
    target: u8,
    duty: u8,
}

impl Default for Follower {
    /// Starts at full speed, so the first ramp comes down from 100% and never jumps to the curve.
    fn default() -> Self {
        Self {
            held_temp: None,
            target: 100,
            duty: 100,
        }
    }
}

impl Follower {
    /// One normal step. `dt` is the time since the last step; a zero `dt` moves nothing.
    pub fn step(&mut self, curve: &Curve, temp: f32, dt: Duration) -> u8 {
        // A non-finite reading never reaches `held_temp`: a NaN there would block every later retarget.
        if !temp.is_finite() {
            self.target = 100;
        } else if self
            .held_temp
            .is_none_or(|held| (temp - held).abs() >= HYSTERESIS_C)
        {
            self.held_temp = Some(temp);
            self.target = curve.duty_at(temp);
        }
        let max_step = (RATE_PCT_PER_S * dt.as_millis() / 1000).min(100) as u8;
        self.duty = if self.duty < self.target {
            self.duty + (self.target - self.duty).min(max_step)
        } else {
            self.duty - (self.duty - self.target).min(max_step)
        };
        self.duty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEC: Duration = Duration::from_secs(1);

    fn pts(list: &[(f32, i64)]) -> Vec<CurvePoint> {
        list.iter()
            .map(|&(temp_c, duty)| CurvePoint { temp_c, duty })
            .collect()
    }

    fn ok(kind: FanKind, list: &[(f32, i64)]) -> Curve {
        Curve::new(kind, &pts(list)).expect("valid curve")
    }

    #[test]
    fn rejects_every_invalid_shape() {
        type Case<'a> = (FanKind, &'a [(f32, i64)], &'a str);
        let cases: &[Case<'_>] = &[
            (FanKind::ChassisFan, &[], "empty"),
            (FanKind::ChassisFan, &[(30.0, 50)], "one point"),
            (FanKind::ChassisFan, &[(20.0, 0); 9], "nine points"),
            (FanKind::ChassisFan, &[(50.0, 30), (40.0, 60)], "unsorted"),
            (
                FanKind::ChassisFan,
                &[(40.0, 30), (40.0, 60)],
                "duplicate temperature",
            ),
            (FanKind::ChassisFan, &[(30.0, 60), (50.0, 40)], "duty falls"),
            (
                FanKind::ChassisFan,
                &[(f32::NAN, 30), (50.0, 60)],
                "NaN temperature",
            ),
            (
                FanKind::ChassisFan,
                &[(f32::INFINITY, 30), (50.0, 60)],
                "infinite temperature",
            ),
            (FanKind::ChassisFan, &[(19.9, 30), (50.0, 60)], "below 20 C"),
            (
                FanKind::ChassisFan,
                &[(30.0, 30), (100.1, 60)],
                "above 100 C",
            ),
            (
                FanKind::Pump,
                &[(30.0, 59), (50.0, 80)],
                "pump duty below floor",
            ),
            (
                FanKind::CpuFan,
                &[(30.0, 19), (50.0, 80)],
                "cpu duty below floor",
            ),
            (
                FanKind::ChassisFan,
                &[(30.0, -1), (50.0, 80)],
                "negative duty",
            ),
            (
                FanKind::ChassisFan,
                &[(30.0, 30), (50.0, 101)],
                "duty above 100",
            ),
        ];
        for &(kind, list, why) in cases {
            assert!(Curve::new(kind, &pts(list)).is_err(), "accepted: {why}");
        }
    }

    #[test]
    fn accepts_a_curve_at_the_limits() {
        ok(FanKind::Pump, &[(20.0, 60), (100.0, 100)]);
        ok(
            FanKind::CpuFan,
            &[(20.0, 20), (30.0, 20), (40.0, 35), (100.0, 100)],
        );
        ok(
            FanKind::ChassisFan,
            &[
                (20.0, 0),
                (21.0, 0),
                (22.0, 0),
                (23.0, 0),
                (24.0, 0),
                (25.0, 0),
                (26.0, 0),
                (100.0, 100),
            ],
        );
    }

    #[test]
    fn interpolates_and_stays_flat_beyond_the_ends() {
        let c = ok(FanKind::ChassisFan, &[(20.0, 20), (100.0, 100)]);
        assert_eq!(c.duty_at(0.0), 20);
        assert_eq!(c.duty_at(50.0), 50);
        assert_eq!(c.duty_at(60.0), 60);
        assert_eq!(c.duty_at(200.0), 100);
    }

    #[test]
    fn hysteresis_holds_the_target_for_a_move_under_2_c() {
        let c = ok(FanKind::ChassisFan, &[(20.0, 20), (100.0, 100)]);
        let mut f = Follower::default();
        assert_eq!(f.step(&c, 50.0, Duration::from_secs(10)), 50);
        // 1.9 C of movement: the target stays at the duty for 50 C.
        assert_eq!(f.step(&c, 51.9, Duration::from_secs(10)), 50);
        // 2.0 C: the target moves to the duty for 52 C.
        assert_eq!(f.step(&c, 52.0, Duration::from_secs(10)), 52);
    }

    #[test]
    fn ramp_is_limited_to_10_points_per_second_both_ways() {
        let c = ok(FanKind::ChassisFan, &[(20.0, 30), (100.0, 30)]);
        let mut f = Follower::default();
        assert_eq!(f.step(&c, 40.0, SEC), 90, "down by 10 in 1 s");
        assert_eq!(
            f.step(&c, 40.0, Duration::ZERO),
            90,
            "zero time moves nothing"
        );
        for _ in 0..6 {
            f.step(&c, 40.0, SEC);
        }
        assert_eq!(f.step(&c, 40.0, SEC), 30, "reaches the target and stops");
        let up = ok(FanKind::ChassisFan, &[(20.0, 80), (100.0, 80)]);
        // 20 C of movement retargets to 80%; the ramp goes up by 10 in 1 s.
        assert_eq!(f.step(&up, 60.0, SEC), 40, "up by 10 in 1 s");
    }

    #[test]
    fn wire_curve_uses_same_validation_rules() {
        use sysvane_wire::FanCurvePoint;
        let ok_pts = [
            FanCurvePoint {
                temp_c: 30.0,
                duty_pct: 60,
            },
            FanCurvePoint {
                temp_c: 80.0,
                duty_pct: 100,
            },
        ];
        assert!(validate_wire_curve(FanKind::Pump, &ok_pts).is_ok());

        let below_pump_floor = [
            FanCurvePoint {
                temp_c: 30.0,
                duty_pct: 59,
            },
            FanCurvePoint {
                temp_c: 80.0,
                duty_pct: 100,
            },
        ];
        assert!(validate_wire_curve(FanKind::Pump, &below_pump_floor).is_err());

        let over_100 = [
            FanCurvePoint {
                temp_c: 30.0,
                duty_pct: 30,
            },
            FanCurvePoint {
                temp_c: 80.0,
                duty_pct: 101,
            },
        ];
        assert!(validate_wire_curve(FanKind::ChassisFan, &over_100).is_err());
    }
}
