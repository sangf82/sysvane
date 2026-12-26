//! Fan engine (Phase 2A): the safety rules and the curve, driving a `FanBackend`. Pure logic; no hardware.
//! Nothing calls it yet, so the dead-code allow stays until a device module is wired to it.
// shortcut: no caller until Phase 2B; remove this allow when one exists.
#![allow(dead_code)]

pub mod asus;
pub mod backend;
pub mod config;
pub mod curve;
pub mod lpc;
pub mod safety;
pub mod wmi;

use backend::{FanMode, FanWriteBackend, FanWriteToken};
use curve::{Curve, Follower};
use safety::{FanKind, Guard, SafeDuty, Thermal, clamp_duty};
use std::time::{Duration, Instant};

/// Reason reported whenever any fan write command is refused in this read-only milestone.
pub const READ_ONLY_REASON: &str = "read-only: fan writes are disabled in this build";

/// Refuses every fan write command while fan control is read-only.
pub fn reject_write(
    control: sysvane_wire::ControlId,
    _value: &sysvane_wire::ControlValue,
) -> Result<(), String> {
    Err(format!("{READ_ONLY_REASON} ({control:?})"))
}

/// A validated header from `config`. `curve: None` leaves the header to BIOS Q-Fan, and the engine never
/// touches it.
#[derive(Debug)]
pub struct Header {
    pub id: u8,
    pub kind: FanKind,
    pub curve: Option<Curve>,
}

struct Managed {
    id: u8,
    kind: FanKind,
    curve: Curve,
    follower: Follower,
    /// The engine wrote this header and has not handed it back to BIOS since.
    owned: bool,
}

pub struct FanEngine<B: FanWriteBackend> {
    backend: B,
    token: FanWriteToken,
    managed: Vec<Managed>,
    guard: Guard,
    started: bool,
}

impl<B: FanWriteBackend> FanEngine<B> {
    pub fn new(backend: B, headers: Vec<Header>, token: FanWriteToken) -> Self {
        let managed = headers
            .into_iter()
            .filter_map(|h| {
                let curve = h.curve?;
                Some(Managed {
                    id: h.id,
                    kind: h.kind,
                    curve,
                    follower: Follower::default(),
                    owned: false,
                })
            })
            .collect();
        Self {
            backend,
            token,
            managed,
            guard: Guard::default(),
            started: false,
        }
    }

    /// Reads every managed header before anything is written. A header found in manual mode (left by a
    /// crash) goes back to BIOS first. A read error stops start-up with nothing written.
    pub fn start(&mut self) -> Result<(), String> {
        for m in &self.managed {
            if self.backend.read_mode(m.id)? == FanMode::Manual {
                self.backend.restore_bios_auto(&self.token, m.id)?;
            }
        }
        self.started = true;
        Ok(())
    }

    /// One control step. `temp` is the latest reading (`None` when missing) and `dt` the time since the
    /// previous step.
    pub fn tick(&mut self, temp: Option<f32>, now: Instant, dt: Duration) -> Result<(), String> {
        if !self.started {
            return Err("the fan engine has not started".to_owned());
        }
        match self.guard.observe(temp, now) {
            Thermal::Stale => self.failsafe(),
            Thermal::Critical => self.full_speed(),
            Thermal::Hold => Ok(()),
            Thermal::Normal => self.follow(temp, dt),
        }
    }

    /// Stale readings: each owned fan to 100%, then BIOS auto, in the same tick. A header that fails stays
    /// owned and is tried again on the next tick.
    fn failsafe(&mut self) -> Result<(), String> {
        let mut err = None;
        for m in self.managed.iter_mut().filter(|m| m.owned) {
            let set = self.backend.set_duty_pct(&self.token, m.id, SafeDuty::FULL);
            let restore = self.backend.restore_bios_auto(&self.token, m.id);
            match set.and(restore) {
                Ok(()) => m.owned = false,
                Err(e) => {
                    err.get_or_insert(e);
                }
            }
        }
        err.map_or(Ok(()), Err)
    }

    /// Critical temperature: every managed fan to 100% at once, bypassing the ramp limit. The follower
    /// restarts from 100% so the ramp back down begins from full speed.
    fn full_speed(&mut self) -> Result<(), String> {
        let mut err = None;
        for m in &mut self.managed {
            m.follower = Follower::default();
            if let Err(e) = drive(&mut self.backend, &self.token, m, SafeDuty::FULL) {
                err.get_or_insert(e);
            }
        }
        err.map_or(Ok(()), Err)
    }

    /// Normal operation. A header not yet owned is first taken to 100%; its ramp starts on the next tick.
    /// With no usable temperature in this tick (missing, NaN or infinite) the last duty is held.
    fn follow(&mut self, temp: Option<f32>, dt: Duration) -> Result<(), String> {
        let Some(temp) = temp.filter(|t| t.is_finite()) else {
            return Ok(());
        };
        let mut err = None;
        for m in &mut self.managed {
            let result = if m.owned {
                let duty = clamp_duty(m.kind, i64::from(m.follower.step(&m.curve, temp, dt)));
                drive(&mut self.backend, &self.token, m, duty)
            } else {
                drive(&mut self.backend, &self.token, m, SafeDuty::FULL)
            };
            if let Err(e) = result {
                err.get_or_insert(e);
            }
        }
        err.map_or(Ok(()), Err)
    }
}

/// Writes `duty` to a managed header. If the write fails, the header is handed straight back to BIOS auto
/// when that succeeds, so a failing fan is not left under a value the engine can no longer see.
fn drive<B: FanWriteBackend>(
    backend: &mut B,
    token: &FanWriteToken,
    m: &mut Managed,
    duty: SafeDuty,
) -> Result<(), String> {
    m.owned = true;
    backend.set_duty_pct(token, m.id, duty).inspect_err(|_| {
        if backend.restore_bios_auto(token, m.id).is_ok() {
            m.owned = false;
        }
    })
}

impl<B: FanWriteBackend> Drop for FanEngine<B> {
    /// Every managed header back to BIOS auto. Only after a successful `start`: an unprobed chip is never
    /// written to. Errors are dropped: nothing can act on them during shutdown.
    fn drop(&mut self) {
        if !self.started {
            return;
        }
        for m in &self.managed {
            let _ = self.backend.restore_bios_auto(&self.token, m.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::backend::{FakeFanBackend, FakeState};
    use super::curve::CurvePoint;
    use super::*;
    use std::sync::{Arc, Mutex};

    const SEC: Duration = Duration::from_secs(1);

    fn at(t0: Instant, secs: u64) -> Instant {
        t0 + Duration::from_secs(secs)
    }

    fn curve(kind: FanKind, list: &[(f32, i64)]) -> Curve {
        let points: Vec<CurvePoint> = list
            .iter()
            .map(|&(temp_c, duty)| CurvePoint { temp_c, duty })
            .collect();
        Curve::new(kind, &points).expect("valid curve")
    }

    fn header(id: u8, kind: FanKind, list: &[(f32, i64)]) -> Header {
        Header {
            id,
            kind,
            curve: Some(curve(kind, list)),
        }
    }

    fn engine(headers: Vec<Header>) -> (FanEngine<FakeFanBackend>, Arc<Mutex<FakeState>>) {
        let fake = FakeFanBackend::default();
        let state = fake.0.clone();
        (
            FanEngine::new(fake, headers, FanWriteToken::for_test()),
            state,
        )
    }

    fn writes(state: &Arc<Mutex<FakeState>>) -> Vec<(u8, u8)> {
        state.lock().unwrap().writes.clone()
    }

    fn restores(state: &Arc<Mutex<FakeState>>) -> Vec<u8> {
        state.lock().unwrap().restores.clone()
    }

    /// Valid readings at `temp` once a second from `t0` for `secs` seconds, with each tick's result checked.
    fn run(e: &mut FanEngine<FakeFanBackend>, t0: Instant, from: u64, to: u64, temp: Option<f32>) {
        for s in from..=to {
            e.tick(temp, at(t0, s), SEC).unwrap();
        }
    }

    #[test]
    fn pump_and_cpu_fan_never_go_below_their_floor() {
        let (mut e, s) = engine(vec![
            header(1, FanKind::Pump, &[(20.0, 60), (100.0, 100)]),
            header(2, FanKind::CpuFan, &[(20.0, 20), (100.0, 100)]),
        ]);
        e.start().unwrap();
        let t0 = Instant::now();
        // A long cold spell lets the ramp reach the floor; then alternating cold and hot readings.
        for i in 0..=300 {
            let temp = if i < 60 || i % 7 < 3 { 20.0 } else { 95.0 };
            e.tick(Some(temp), at(t0, i), SEC).unwrap();
        }
        let w = writes(&s);
        assert!(
            w.iter()
                .filter(|(h, _)| *h == 1)
                .all(|&(_, d)| (60..=100).contains(&d))
        );
        assert!(
            w.iter()
                .filter(|(h, _)| *h == 2)
                .all(|&(_, d)| (20..=100).contains(&d))
        );
        assert!(
            w.iter().any(|&(h, d)| h == 1 && d == 60),
            "the pump does reach its floor"
        );
    }

    #[test]
    fn no_control_without_a_settled_temperature() {
        let (mut e, s) = engine(vec![header(
            1,
            FanKind::ChassisFan,
            &[(20.0, 30), (100.0, 30)],
        )]);
        e.start().unwrap();
        let t0 = Instant::now();
        run(&mut e, t0, 0, 60, None);
        run(&mut e, t0, 61, 70, Some(40.0));
        assert!(
            writes(&s).is_empty(),
            "nothing written before 10 s of valid readings"
        );
        assert!(restores(&s).is_empty());
    }

    #[test]
    fn critical_jumps_to_full_speed_at_once_and_releases_after_hold() {
        let (mut e, s) = engine(vec![header(
            1,
            FanKind::ChassisFan,
            &[(20.0, 0), (100.0, 30)],
        )]);
        e.start().unwrap();
        let t0 = Instant::now();
        run(&mut e, t0, 0, 30, Some(40.0));
        let before = writes(&s).last().copied().unwrap().1;
        assert!(before < 100, "the curve has brought the fan down: {before}");
        e.tick(Some(90.0), at(t0, 31), SEC).unwrap();
        assert_eq!(
            writes(&s).last(),
            Some(&(1, 100)),
            "100 % on the first critical tick"
        );
        run(&mut e, t0, 32, 41, Some(74.0));
        assert_eq!(
            writes(&s).last(),
            Some(&(1, 100)),
            "still held at 9 s below 75 C"
        );
        e.tick(Some(74.0), at(t0, 42), SEC).unwrap();
        assert_eq!(
            writes(&s).last(),
            Some(&(1, 90)),
            "released: the ramp starts from 100 %"
        );
    }

    #[test]
    fn stale_sensor_sets_full_speed_then_restores_bios_and_stays_quiet() {
        let (mut e, s) = engine(vec![header(
            1,
            FanKind::ChassisFan,
            &[(20.0, 20), (100.0, 60)],
        )]);
        e.start().unwrap();
        let t0 = Instant::now();
        run(&mut e, t0, 0, 20, Some(40.0));
        let count = writes(&s).len();
        run(&mut e, t0, 21, 25, None);
        assert!(
            restores(&s).is_empty(),
            "5 s without a reading is not yet stale"
        );
        e.tick(None, at(t0, 26), SEC).unwrap();
        assert_eq!(writes(&s).last(), Some(&(1, 100)));
        assert_eq!(restores(&s), vec![1]);
        assert_eq!(writes(&s).len(), count + 1);
        run(&mut e, t0, 27, 36, None);
        assert_eq!(writes(&s).len(), count + 1, "quiet after the failsafe");
        assert_eq!(restores(&s), vec![1]);
    }

    #[test]
    fn control_returns_only_after_10_seconds_of_readings() {
        let (mut e, s) = engine(vec![header(
            1,
            FanKind::ChassisFan,
            &[(20.0, 20), (100.0, 60)],
        )]);
        e.start().unwrap();
        let t0 = Instant::now();
        run(&mut e, t0, 0, 20, Some(40.0));
        run(&mut e, t0, 21, 26, None);
        let after_failsafe = writes(&s).len();
        run(&mut e, t0, 27, 36, Some(40.0));
        assert_eq!(
            writes(&s).len(),
            after_failsafe,
            "not before 10 s of readings"
        );
        e.tick(Some(40.0), at(t0, 37), SEC).unwrap();
        assert_eq!(writes(&s).last(), Some(&(1, 100)), "take-over at 100 %");
    }

    #[test]
    fn a_manual_header_found_at_start_goes_back_to_bios_before_any_write() {
        let fake = FakeFanBackend::default();
        let state = fake.0.clone();
        state.lock().unwrap().modes.insert(1, FanMode::Manual);
        let mut e = FanEngine::new(
            fake,
            vec![header(1, FanKind::ChassisFan, &[(20.0, 20), (100.0, 60)])],
            FanWriteToken::for_test(),
        );
        e.start().unwrap();
        assert_eq!(restores(&state), vec![1]);
        assert!(writes(&state).is_empty());
    }

    #[test]
    fn a_read_error_at_start_writes_nothing_and_blocks_ticks() {
        let fake = FakeFanBackend::default();
        let state = fake.0.clone();
        state.lock().unwrap().fail_read = true;
        let mut e = FanEngine::new(
            fake,
            vec![header(1, FanKind::ChassisFan, &[(20.0, 20), (100.0, 60)])],
            FanWriteToken::for_test(),
        );
        assert!(e.start().is_err());
        assert!(
            e.tick(Some(40.0), Instant::now(), SEC).is_err(),
            "not started"
        );
        assert!(writes(&state).is_empty());
    }

    #[test]
    fn a_write_failure_is_reported_and_the_header_is_still_restored_on_drop() {
        let fake = FakeFanBackend::default();
        let state = fake.0.clone();
        let mut e = FanEngine::new(
            fake,
            vec![header(1, FanKind::ChassisFan, &[(20.0, 20), (100.0, 60)])],
            FanWriteToken::for_test(),
        );
        e.start().unwrap();
        let t0 = Instant::now();
        run(&mut e, t0, 0, 10, Some(40.0));
        state.lock().unwrap().fail_write = true;
        assert!(e.tick(Some(40.0), at(t0, 11), SEC).is_err());
        assert_eq!(
            restores(&state),
            vec![1],
            "handed back to BIOS at once, before any Drop"
        );
        drop(e);
        assert_eq!(restores(&state), vec![1, 1], "Drop still runs");
    }

    #[test]
    fn drop_restores_every_curve_header_and_no_bios_header() {
        let fake = FakeFanBackend::default();
        let state = fake.0.clone();
        let mut e = FanEngine::new(
            fake,
            vec![
                header(1, FanKind::Pump, &[(20.0, 60), (100.0, 100)]),
                Header {
                    id: 2,
                    kind: FanKind::ChassisFan,
                    curve: None,
                },
                header(3, FanKind::CpuFan, &[(20.0, 20), (100.0, 100)]),
            ],
            FanWriteToken::for_test(),
        );
        e.start().unwrap();
        drop(e);
        assert_eq!(restores(&state), vec![1, 3]);
        assert!(writes(&state).is_empty());
    }

    #[test]
    fn drop_after_a_failed_start_writes_nothing() {
        let fake = FakeFanBackend::default();
        let state = fake.0.clone();
        state.lock().unwrap().fail_read = true;
        let mut e = FanEngine::new(
            fake,
            vec![header(1, FanKind::ChassisFan, &[(20.0, 20), (100.0, 60)])],
            FanWriteToken::for_test(),
        );
        assert!(e.start().is_err());
        drop(e);
        assert!(
            restores(&state).is_empty(),
            "an unprobed chip is never written to"
        );
        assert!(writes(&state).is_empty());
    }

    #[test]
    fn non_finite_readings_never_panic_and_hold_the_duty() {
        let (mut e, s) = engine(vec![header(
            1,
            FanKind::ChassisFan,
            &[(20.0, 20), (100.0, 100)],
        )]);
        e.start().unwrap();
        let t0 = Instant::now();
        // Settled and taking control at 10 s; then NaN and infinity on the first settled tick (no held target yet).
        run(&mut e, t0, 0, 10, Some(40.0));
        let before = writes(&s).len();
        for (s_, temp) in [(11, f32::NAN), (12, f32::INFINITY), (13, f32::NEG_INFINITY)] {
            assert!(e.tick(Some(temp), at(t0, s_), SEC).is_ok());
        }
        assert_eq!(
            writes(&s).len(),
            before,
            "a bad reading holds the last duty"
        );
        // Mid-curve: a ramp is under way, then NaN arrives.
        run(&mut e, t0, 14, 30, Some(60.0));
        let mid = writes(&s).len();
        assert!(e.tick(Some(f32::NAN), at(t0, 31), SEC).is_ok());
        assert_eq!(writes(&s).len(), mid, "NaN mid-curve writes nothing");
        // The engine still follows real readings afterwards.
        run(&mut e, t0, 32, 40, Some(60.0));
        assert!(writes(&s).len() > mid);
    }

    #[test]
    fn duty_at_and_follower_are_safe_with_nan_on_a_fresh_follower() {
        let c = curve(FanKind::ChassisFan, &[(20.0, 20), (100.0, 100)]);
        assert_eq!(
            c.duty_at(f32::NAN),
            100,
            "NaN gives full speed, never a panic"
        );
        assert_eq!(c.duty_at(f32::INFINITY), 100);
        let mut f = Follower::default();
        assert_eq!(
            f.step(&c, f32::NAN, SEC),
            100,
            "no held target to compare against"
        );
        // A NaN step must not poison the hysteresis: a later real reading still retargets.
        let low = curve(FanKind::ChassisFan, &[(20.0, 20), (100.0, 20)]);
        assert_eq!(f.step(&low, 40.0, Duration::from_secs(10)), 20);
    }

    /// Read-only fake fan module for tests: exposes sample headers and refuses every `set`.
    pub struct FakeReadOnlyFan {
        id: sysvane_wire::DeviceId,
        headers: Vec<sysvane_wire::FanHeader>,
    }

    impl FakeReadOnlyFan {
        pub fn sample(index: u8) -> Self {
            use sysvane_wire::{DeviceId, FanCurvePoint, FanHeader, FanProfile, FanTempSource};
            let denied = Some(READ_ONLY_REASON.to_owned());
            Self {
                id: DeviceId::Fan(index),
                headers: vec![
                    FanHeader {
                        id: 0,
                        name: "CPU_FAN".into(),
                        kind: FanKind::CpuFan,
                        rpm: Some(1120),
                        duty_pct: Some(45),
                        mode: Some(FanMode::Bios),
                        temp_source: FanTempSource::Cpu,
                        min_duty_pct: safety::CPU_FAN_FLOOR_PCT,
                        profile: Some(FanProfile::Standard),
                        curve: vec![
                            FanCurvePoint {
                                temp_c: 30.0,
                                duty_pct: 25,
                            },
                            FanCurvePoint {
                                temp_c: 75.0,
                                duty_pct: 80,
                            },
                            FanCurvePoint {
                                temp_c: 85.0,
                                duty_pct: 100,
                            },
                        ],
                        write_denied_reason: denied.clone(),
                    },
                    FanHeader {
                        id: 1,
                        name: "CHA_FAN1".into(),
                        kind: FanKind::ChassisFan,
                        rpm: Some(820),
                        duty_pct: Some(35),
                        mode: Some(FanMode::Bios),
                        temp_source: FanTempSource::Motherboard,
                        min_duty_pct: 0,
                        profile: Some(FanProfile::Silent),
                        curve: vec![],
                        write_denied_reason: denied.clone(),
                    },
                    FanHeader {
                        id: 4,
                        name: "AIO_PUMP".into(),
                        kind: FanKind::Pump,
                        rpm: Some(2450),
                        duty_pct: Some(80),
                        mode: Some(FanMode::Bios),
                        temp_source: FanTempSource::Cpu,
                        min_duty_pct: safety::PUMP_FLOOR_PCT,
                        profile: Some(FanProfile::FullSpeed),
                        curve: vec![
                            FanCurvePoint {
                                temp_c: 20.0,
                                duty_pct: 60,
                            },
                            FanCurvePoint {
                                temp_c: 80.0,
                                duty_pct: 100,
                            },
                        ],
                        write_denied_reason: denied,
                    },
                ],
            }
        }
    }

    impl crate::modules::DeviceDriver for FakeReadOnlyFan {
        fn id(&self) -> sysvane_wire::DeviceId {
            self.id.clone()
        }
        fn stable_id(&self) -> crate::modules::device::StableId {
            crate::modules::device::StableId::new("fan:fake:0")
        }
        fn is_stable(&self) -> bool {
            false
        }
        fn declared_capabilities(&self) -> &'static [crate::modules::device::CapabilityKind] {
            &[crate::modules::device::CapabilityKind::Fan]
        }
        fn name(&self) -> String {
            "Fake Super I/O".into()
        }
        fn controls(&self) -> Vec<sysvane_wire::Control> {
            Vec::new()
        }
        fn snapshot_caps(&self) -> crate::modules::device::CapabilitySnapshot {
            crate::modules::device::CapabilitySnapshot {
                fans: self.headers.clone(),
                ..Default::default()
            }
        }
        fn set(
            &mut self,
            control: sysvane_wire::ControlId,
            value: sysvane_wire::ControlValue,
        ) -> Result<(), String> {
            reject_write(control, &value)
        }
        fn reapply(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn fake_read_only_fan_reports_sample_headers_and_refuses_every_write() {
        use crate::modules::DeviceDriver;
        use sysvane_wire::{ControlId, ControlValue};
        let mut fan = FakeReadOnlyFan::sample(0);
        let headers = fan.snapshot_caps().fans;
        assert_eq!(headers.len(), 3);
        assert!(
            headers
                .iter()
                .all(|h| h.write_denied_reason.as_deref() == Some(READ_ONLY_REASON))
        );
        for h in &headers {
            assert_eq!(h.min_duty_pct, safety::floor_pct(h.kind));
            if !h.curve.is_empty() {
                assert!(curve::validate_wire_curve(h.kind, &h.curve).is_ok());
            }
        }
        for (ctl, val) in [
            (ControlId::FanSpeed(0), ControlValue::Int(80)),
            (ControlId::FanMode, ControlValue::Text("manual".into())),
            (ControlId::FanCurve, ControlValue::Text("[]".into())),
            (ControlId::Profile, ControlValue::Text("turbo".into())),
            (ControlId::Enable, ControlValue::Bool(true)),
        ] {
            let err = fan.set(ctl, val).unwrap_err();
            assert!(err.contains("read-only"), "{err}");
        }
    }
}
