//! The hardware seam. The engine only talks to this trait; the real Super I/O backend arrives in Phase 2B/3.
//! Phase 2A has no real implementation and touches no hardware.

use super::safety::SafeDuty;
#[cfg(test)]
use std::collections::BTreeMap;
pub use sysvane_wire::FanMode;

/// Zero-sized capability token required for any fan write.
/// No public constructor exists in this read-only build (D-8), making fan writes a compile error
/// outside unit tests.
pub struct FanWriteToken(());

impl FanWriteToken {
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self(())
    }
}

/// Read-only fan telemetry seam (safe under D-8).
pub trait FanReadBackend {
    fn read_mode(&mut self, header: u8) -> Result<FanMode, String>;
    fn read_rpm(&mut self, header: u8) -> Result<u32, String>;
}

/// Write-capable fan seam. Every mutating method requires a `FanWriteToken`, which cannot be
/// constructed in production builds while D-8 is active.
pub trait FanWriteBackend: FanReadBackend {
    /// Writes a duty already clamped to the header's floor.
    fn set_duty_pct(
        &mut self,
        _token: &FanWriteToken,
        header: u8,
        duty: SafeDuty,
    ) -> Result<(), String>;
    /// Hands the header back to BIOS auto.
    fn restore_bios_auto(&mut self, _token: &FanWriteToken, header: u8) -> Result<(), String>;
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
impl FanReadBackend for FakeFanBackend {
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
}

#[cfg(test)]
impl FanWriteBackend for FakeFanBackend {
    fn set_duty_pct(
        &mut self,
        _token: &FanWriteToken,
        header: u8,
        duty: SafeDuty,
    ) -> Result<(), String> {
        let mut s = self.0.lock().unwrap();
        if s.fail_write {
            return Err("fake write failed".to_owned());
        }
        s.writes.push((header, duty.pct()));
        Ok(())
    }

    fn restore_bios_auto(&mut self, _token: &FanWriteToken, header: u8) -> Result<(), String> {
        self.0.lock().unwrap().restores.push(header);
        Ok(())
    }
}
