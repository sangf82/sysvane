//! The same exe plays several roles. This is the one place that names the flags that pick them.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// Short-lived child that reads the NVIDIA GPU, so NVML's memory never lands in the core.
    GpuWorker,
    /// Child that reads the AMD CPU temperature through PawnIO. Elevated because its parent is.
    TempWorker,
    /// Child that reads the ASUS fans through the BIOS, which can hang.
    FanWorker,
    /// Elevated one-shot run by the installer: registers the scheduled task that starts the core.
    RegisterTask,
    UnregisterTask,
    /// Read-only one-shot: prints each display's GPU scaling, then exits. Never writes to a driver.
    ProbeScaling,
}

impl Mode {
    const ALL: [Mode; 6] = [
        Mode::GpuWorker,
        Mode::TempWorker,
        Mode::FanWorker,
        Mode::RegisterTask,
        Mode::UnregisterTask,
        Mode::ProbeScaling,
    ];

    pub fn flag(self) -> &'static str {
        match self {
            Mode::GpuWorker => "--gpu-worker",
            Mode::TempWorker => "--temp-worker",
            Mode::FanWorker => "--fan-worker",
            Mode::RegisterTask => "--register-task",
            Mode::UnregisterTask => "--unregister-task",
            Mode::ProbeScaling => "--probe-scaling",
        }
    }

    /// The mode a command-line argument asks for. Anything else runs the core.
    pub fn parse(arg: &str) -> Option<Mode> {
        Self::ALL.into_iter().find(|m| m.flag() == arg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_parses_back_to_its_mode() {
        for mode in Mode::ALL {
            assert_eq!(Mode::parse(mode.flag()), Some(mode));
        }
    }
}
