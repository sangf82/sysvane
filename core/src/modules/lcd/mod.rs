//! Thermalright Levita Vision LCD (USB 87AD:70DB). The module keeps the newest frame and re-sends it every
//! `RESEND` from its own host thread; whoever renders writes into the `Frames` slot and never waits for
//! the device. A transfer that sticks is the watchdog's to report (`not answering`).
//!
//! shortcut: a stuck transfer is not killed. The WinUSB write has a pipe timeout well under the watchdog
//! deadline, so it returns on its own; the host only reports it and `Host::stop` leaves the thread behind.
//! Upgrade to a supervised child process if a write is ever seen to ignore the timeout.
//!
//! Device change: the host offers only the resume event (`Devices::resume` -> `reapply`). No device-change
//! event was added; a failed send drops the connection and `tick` reconnects about once a second, which
//! covers removal and arrival. Nothing is sent before `connect` has succeeded (protocol.md).

pub mod display;
pub mod frame;
#[cfg(test)]
mod jpegcheck;
pub mod render;
#[cfg(windows)]
pub mod theme;
#[cfg(windows)]
pub mod usb;

use crate::modules::DeviceDriver;
use crate::modules::device::{CapabilityKind, StableId};
use frame::{Guarded, Transport};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysvane_wire::{Control, ControlId, ControlValue, DeviceId};

const RESEND: Duration = Duration::from_millis(150);
/// Wait >3 s between reconnects so the 87AD:70DB firmware can time out an interrupted frame and reset to logo.
const RECONNECT: Duration = Duration::from_secs(4);
/// Number of silent reconnect attempts before surfacing a transient error to the UI.
const SILENT_RETRIES: u8 = 3;
/// Under the host watchdog's `DEADLINE`, so a stuck write returns before the module is reported hung.
const SEND_TIMEOUT: Duration = Duration::from_secs(1);

/// The newest frame. The writer swaps an `Arc` under a short lock; the module clones it the same way.
#[derive(Clone, Default)]
pub struct Frames(Arc<Mutex<Option<Arc<Vec<u8>>>>>);

impl Frames {
    /// Builds and checks the frame now, so a bad image is refused here and not at every resend.
    pub fn push(&self, jpeg: &[u8]) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(Arc::new(frame::build(jpeg)?));
        Ok(())
    }

    fn latest(&self) -> Option<Arc<Vec<u8>>> {
        self.0.lock().unwrap().clone()
    }
}

/// The render thread bumps this every loop, even when it pushes no frame. The resend loop stops sending when
/// it is older than `STALL`, so a dead or stuck renderer lets the panel fall back to its logo instead of
/// freezing on old numbers.
#[derive(Clone)]
pub struct Heartbeat(Arc<Mutex<Instant>>);

const STALL: Duration = Duration::from_secs(5);

impl Heartbeat {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    pub fn beat(&self) {
        *self.0.lock().unwrap() = Instant::now();
    }

    fn age(&self) -> Duration {
        self.0.lock().unwrap().elapsed()
    }

    #[cfg(test)]
    fn set(&self, at: Instant) {
        *self.0.lock().unwrap() = at;
    }
}

pub struct Lcd<T: Transport> {
    id: DeviceId,
    link: Guarded<T>,
    frames: Frames,
    connected: bool,
    retry_at: Instant,
    /// Consecutive transient connect failures since the last healthy session; reported after `SILENT_RETRIES`.
    connect_fails: u8,
    /// The device refused the handshake (unknown or stop-rule panel): no more command-0 writes until `reapply`.
    refused: bool,
    /// Off: nothing is opened or sent. The owner turns it on.
    enabled: bool,
    beat: Option<Heartbeat>,
    stalled: bool,
    /// True only on the tick that reconnects or resumes from a renderer stall, so transient errors clear
    /// without wiping unrelated `set()` errors 150 ms later.
    just_recovered: bool,
}

impl<T: Transport> Lcd<T> {
    pub fn new(id: DeviceId, transport: T, frames: Frames) -> Self {
        Self {
            id,
            link: Guarded::new(transport),
            frames,
            connected: false,
            retry_at: Instant::now(),
            connect_fails: 0,
            refused: false,
            enabled: true,
            beat: None,
            stalled: false,
            just_recovered: false,
        }
    }

    /// Sends nothing while `beat` is older than about 5 s.
    pub fn with_heartbeat(mut self, beat: Heartbeat) -> Self {
        self.beat = Some(beat);
        self
    }

    /// Turning it off releases the device at once; turning it on connects at the next tick.
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        self.refused = false;
        self.connect_fails = 0;
        self.just_recovered = false;
        self.retry_at = Instant::now();
        if !on {
            self.connected = false;
            self.link.disconnect();
        }
    }

    fn connect(&mut self) -> Result<(), String> {
        self.retry_at = Instant::now() + RECONNECT;
        self.refused = false;
        self.just_recovered = false;
        if let Err(e) = self.link.connect() {
            if e.starts_with("refused") {
                self.refused = true;
                return Err(e);
            }
            self.connect_fails = self.connect_fails.saturating_add(1);
            if self.connect_fails <= SILENT_RETRIES {
                crate::system::log::info(&format!(
                    "LCD connect attempt {}/{SILENT_RETRIES} failed ({e}); retrying in {} s",
                    self.connect_fails,
                    RECONNECT.as_secs()
                ));
                return Ok(());
            }
            return Err(e);
        }
        self.connected = true;
        self.connect_fails = 0;
        self.just_recovered = true;
        if let Some((pm, sub)) = self.link.panel() {
            crate::system::log::info(&format!("LCD handshake: PM {pm}, SUB {sub}"));
        }
        Ok(())
    }

    fn send_latest(&mut self) -> Result<(), String> {
        if self.beat.as_ref().is_some_and(|b| b.age() > STALL) {
            // Reported once, then quiet: the panel falls back to its logo.
            return if std::mem::replace(&mut self.stalled, true) {
                Ok(())
            } else {
                Err("the renderer stopped; no frames are sent".into())
            };
        }
        if std::mem::replace(&mut self.stalled, false) {
            self.just_recovered = true;
        }
        let Some(f) = self.frames.latest().filter(|_| self.connected) else {
            return Ok(());
        };
        match self.link.send(&f, SEND_TIMEOUT) {
            Ok(()) => Ok(()),
            // A refusal is a bug in the frame, not a lost device; report it at once.
            Err(e) if e.starts_with("refused") => Err(e),
            // Transient USB drop: enter the 3-retry silent reconnect loop before alerting the user.
            Err(e) => {
                crate::system::log::info(&format!(
                    "LCD transfer lost ({e}); reconnecting in {} s",
                    RECONNECT.as_secs()
                ));
                self.connected = false;
                self.connect_fails = 0;
                self.retry_at = Instant::now() + RECONNECT;
                Ok(())
            }
        }
    }
}

impl<T: Transport> DeviceDriver for Lcd<T> {
    fn id(&self) -> DeviceId {
        self.id.clone()
    }

    fn stable_id(&self) -> StableId {
        StableId::new("usb:87ad:70db")
    }

    fn is_stable(&self) -> bool {
        true
    }

    fn declared_capabilities(&self) -> &'static [CapabilityKind] {
        &[CapabilityKind::Lcd]
    }

    fn start(&mut self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        self.connect()
    }

    fn name(&self) -> String {
        self.link
            .panel()
            .map_or_else(String::new, |(pm, sub)| format!("PM {pm}, SUB {sub}"))
    }

    fn model(&self) -> Option<String> {
        Some("Levita Vision".to_owned())
    }

    fn controls(&self) -> Vec<Control> {
        Vec::new()
    }

    fn wake(&self) -> Option<Duration> {
        Some(RESEND)
    }

    fn clear_error(&self) -> bool {
        self.just_recovered && self.connected && !self.stalled && !self.refused
    }

    fn tick(&mut self) -> Result<(), String> {
        self.just_recovered = false;
        if !self.enabled {
            return Ok(());
        }
        if !self.connected {
            if self.refused {
                return Ok(()); // the error that latched stays on show
            }
            if Instant::now() < self.retry_at {
                return Ok(());
            }
            self.connect()?;
        }
        self.send_latest()
    }

    fn set(&mut self, _: ControlId, _: ControlValue) -> Result<(), String> {
        Err("the LCD has no controls yet".to_owned())
    }

    /// After sleep or a device change: open again and send the newest frame at once.
    fn reapply(&mut self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        self.connected = false;
        self.connect_fails = 0;
        self.connect()?;
        self.send_latest()
    }
}

#[cfg(test)]
mod tests {
    use super::frame::fake::FakeTransport;
    use super::*;
    use crate::modules::Host;
    use crate::modules::tests::wait;
    use std::sync::atomic::Ordering;

    const JPEG: [u8; 6] = [0xff, 0xd8, 1, 2, 0xff, 0xd9];

    fn lcd(t: &FakeTransport, frames: &Frames) -> Lcd<FakeTransport> {
        Lcd::new(DeviceId::Fake, t.clone(), frames.clone())
    }

    fn count(t: &FakeTransport) -> usize {
        t.sent.lock().unwrap().len()
    }

    #[test]
    fn the_last_frame_is_resent_on_a_clock() {
        let (t, frames) = (FakeTransport::default(), Frames::default());
        frames.push(&JPEG).unwrap();
        let h = Host::spawn(lcd(&t, &frames));
        wait("several resends", || count(&t) >= 3);
        assert!(
            t.sent
                .lock()
                .unwrap()
                .iter()
                .all(|f| f[..] == frames.latest().unwrap()[..])
        );
        h.stop(Duration::from_secs(2));
    }

    #[test]
    fn a_stuck_transfer_never_blocks_the_writer() {
        let (t, frames) = (FakeTransport::default(), Frames::default());
        frames.push(&JPEG).unwrap();
        let h = Host::with_deadline(lcd(&t, &frames), Duration::from_millis(50));
        wait("sending", || count(&t) > 0);
        t.hang.store(true, Ordering::SeqCst);
        wait("watchdog reports the stuck send", || {
            h.device().error.as_deref() == Some("not answering")
        });
        assert!(!h.device().busy, "a tick is not shown as work");
        let start = Instant::now();
        for _ in 0..100 {
            frames.push(&JPEG).unwrap();
        }
        assert!(start.elapsed() < Duration::from_millis(100));
        t.hang.store(false, Ordering::SeqCst);
        h.stop(Duration::from_secs(2));
    }

    #[test]
    fn nothing_is_sent_before_connect_and_it_reconnects_after_a_loss() {
        let (t, frames) = (FakeTransport::default(), Frames::default());
        frames.push(&JPEG).unwrap();
        t.fail.store(true, Ordering::SeqCst);
        let mut m = lcd(&t, &frames);
        // Three silent attempts before surfacing a transient error.
        assert!(m.start().is_ok(), "attempt 1 is silent");
        assert!(m.tick().is_ok(), "waits out the retry delay quietly");
        assert_eq!(count(&t), 0);
        for attempt in 2..=3 {
            m.retry_at = Instant::now();
            assert!(m.tick().is_ok(), "attempt {attempt} is silent");
        }
        m.retry_at = Instant::now();
        assert!(m.tick().is_err(), "4th consecutive failure reports error");
        assert_eq!(count(&t), 0);
        // Recovery clears the retry counter and resumes sending.
        t.fail.store(false, Ordering::SeqCst);
        m.retry_at = Instant::now();
        m.tick().unwrap();
        assert!(m.clear_error());
        assert_eq!(count(&t), 1);
        // Normal ticks while already healthy must not wipe unrelated `set()` errors.
        m.tick().unwrap();
        assert!(!m.clear_error());
        assert_eq!(count(&t), 2);
        // A transient transfer drop enters the silent reconnect loop instead of flashing an error at once.
        t.fail.store(true, Ordering::SeqCst);
        assert!(m.tick().is_ok(), "transient loss starts silent reconnect");
        assert!(!m.connected);
        t.fail.store(false, Ordering::SeqCst);
        m.reapply().unwrap();
        assert_eq!(
            t.hello.load(Ordering::SeqCst),
            2,
            "each connect shakes hands"
        );
        assert_eq!(m.name(), "PM 64, SUB 3");
        assert_eq!(count(&t), 3, "resume reconnects and resends");
    }

    #[test]
    fn a_refused_frame_never_reaches_the_transport_even_after_a_resume() {
        let (t, frames) = (FakeTransport::default(), Frames::default());
        assert!(
            frames.push(&[1, 2, 3, 4]).is_err(),
            "bad JPEG never enters the slot"
        );
        let mut bad = frame::build(&JPEG).unwrap();
        bad[4] = 4; // OTA command type, forced past `push`
        *frames.0.lock().unwrap() = Some(Arc::new(bad));
        let mut m = lcd(&t, &frames);
        m.start().unwrap();
        assert!(m.tick().unwrap_err().contains("OTA"));
        assert!(m.reapply().unwrap_err().contains("OTA"));
        assert!(m.tick().unwrap_err().contains("OTA"));
        assert_eq!(count(&t), 0);
        assert_eq!(t.connects.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_refused_handshake_latches_until_reapply() {
        let (t, frames) = (FakeTransport::default(), Frames::default());
        frames.push(&JPEG).unwrap();
        *t.reply.lock().unwrap() = Some(super::frame::fake::reply(32));
        let mut m = lcd(&t, &frames);
        assert!(m.start().unwrap_err().starts_with("refused"));
        for _ in 0..20 {
            m.retry_at = Instant::now();
            assert!(m.tick().is_ok(), "quiet: the first error stays on show");
        }
        assert_eq!(t.hello.load(Ordering::SeqCst), 1);
        assert_eq!(t.connects.load(Ordering::SeqCst), 1);
        assert_eq!(count(&t), 0);
        *t.reply.lock().unwrap() = None;
        m.reapply().unwrap();
        assert_eq!(t.hello.load(Ordering::SeqCst), 2);
        assert_eq!(count(&t), 1);
    }

    #[test]
    fn a_stalled_renderer_stops_the_resend_and_reports_once() {
        let (t, frames) = (FakeTransport::default(), Frames::default());
        frames.push(&JPEG).unwrap();
        let beat = Heartbeat::new();
        let mut m = lcd(&t, &frames).with_heartbeat(beat.clone());
        m.start().unwrap();
        m.tick().unwrap();
        assert_eq!(count(&t), 1);
        beat.set(Instant::now() - Duration::from_secs(10));
        assert!(m.tick().unwrap_err().contains("renderer stopped"));
        for _ in 0..5 {
            assert!(m.tick().is_ok(), "reported once, then quiet");
        }
        assert_eq!(count(&t), 1, "no frame while the heartbeat is old");
        beat.beat();
        m.tick().unwrap();
        assert!(m.clear_error(), "resuming from a stall clears the error");
        assert_eq!(count(&t), 2, "sending resumes with the renderer");
        m.tick().unwrap();
        assert!(!m.clear_error());
    }
}
