//! The hardware seam. The engine only talks to this trait; the real Super I/O backend arrives in Phase 2B/3.
//! Phase 2A has no real implementation and touches no hardware.

use super::safety::SafeDuty;
#[cfg(test)]
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FanMode {
    /// BIOS Q-Fan (or any firmware curve) owns the header.
    Bios,
    /// Software owns the header.
    Manual,
}

pub trait FanBackend {
    fn read_mode(&mut self, header: u8) -> Result<FanMode, String>;
    fn read_rpm(&mut self, header: u8) -> Result<u32, String>;
    /// Writes a duty already clamped to the header's floor. The type makes an unclamped value impossible.
    fn set_duty_pct(&mut self, header: u8, duty: SafeDuty) -> Result<(), String>;
    /// Hands the header back to BIOS auto.
    fn restore_bios_auto(&mut self, header: u8) -> Result<(), String>;
}

#[cfg(test)]
#[derive(Debug, Default)]
pub struct FakeState {
    pub modes: BTreeMap<u8, FanMode>,
    pub writes: Vec<(u8, u8)>,
    pub restores: Vec<u8>,
    pub fail_read: bool,
    pub fail_write: bool,
}

/// In-memory backend. Clone it to keep a handle on the state after the engine takes the backend.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct FakeFanBackend(pub std::sync::Arc<std::sync::Mutex<FakeState>>);

#[cfg(test)]
impl FanBackend for FakeFanBackend {
    fn read_mode(&mut self, header: u8) -> Result<FanMode, String> {
        let s = self.0.lock().unwrap();
        if s.fail_read {
            return Err("fake read failed".to_owned());
        }
        Ok(s.modes.get(&header).copied().unwrap_or(FanMode::Bios))
    }

    fn read_rpm(&mut self, _header: u8) -> Result<u32, String> {
        Ok(0)
    }

    fn set_duty_pct(&mut self, header: u8, duty: SafeDuty) -> Result<(), String> {
        let mut s = self.0.lock().unwrap();
        if s.fail_write {
            return Err("fake write failed".to_owned());
        }
        s.writes.push((header, duty.pct()));
        Ok(())
    }

    fn restore_bios_auto(&mut self, header: u8) -> Result<(), String> {
        self.0.lock().unwrap().restores.push(header);
        Ok(())
    }
}
