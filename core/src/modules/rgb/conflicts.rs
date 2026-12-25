//! Whether another RGB owner holds the buses, and the only changes SysVane makes to hold them back: stopping
//! and starting a service that `owns_bus` names, and writing Windows Dynamic Lighting. The allowlist is checked
//! here, in the function that acts, so no caller can skip it. A read that cannot finish is a conflict (fail closed).

use std::ptr::null;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DEPENDENT_SERVICES_RUNNING, ERROR_INVALID_HANDLE,
    ERROR_INVALID_NAME, ERROR_INVALID_SERVICE_CONTROL, ERROR_MORE_DATA,
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL, ERROR_SERVICE_DOES_NOT_EXIST,
    ERROR_SERVICE_NOT_ACTIVE, GetLastError,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_ENUM_PROCESS_INFO, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_CONTROL_STOP,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_STATUS, SERVICE_STOP,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_WIN32, StartServiceW,
};

/// Services that hold an RGB bus while they run (research §1), matched by name, case-insensitive.
const OWNERS: [&str; 4] = [
    "ArmouryCrateService",
    "LightingService",
    "CorsairDeviceControlService",
    "SONiXDDRService",
];
/// Any other running service whose name contains one of these counts too.
const WORDS: [&str; 3] = ["aura", "corsair", "lighting"];
/// How long a stop may take before it is reported as not done.
const STOP_WAIT: Duration = Duration::from_secs(5);
/// The name shown for Windows Dynamic Lighting in `modes()` and in the held list.
pub const DYNAMIC_LIGHTING: &str = "Windows Dynamic Lighting";

/// What the scan found: competing services running now, and the Dynamic Lighting switch.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// Running services that `owns_bus` names, sorted.
    pub services: Vec<String>,
    pub dynamic_lighting: DynamicLightingState,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum DynamicLightingState {
    #[default]
    Off,
    On,
    /// The setting could not be read; the text says why.
    Unknown(String),
}

impl Report {
    /// The names that hold the lights, services first, then Dynamic Lighting when it is on or unreadable.
    pub fn active(&self) -> Vec<String> {
        let mut names = self.services.clone();
        if self.dynamic_lighting != DynamicLightingState::Off {
            names.push(DYNAMIC_LIGHTING.to_owned());
        }
        names
    }
}

/// Distinguishes a stop request Windows definitely did not accept from one that was accepted
/// (or became uncertain after sending `SERVICE_CONTROL_STOP`) and may still complete later (Opus N4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopError {
    NotAccepted(String),
    Uncertain(String),
}

impl StopError {
    pub fn message(&self) -> &str {
        match self {
            Self::NotAccepted(s) | Self::Uncertain(s) => s,
        }
    }
}

pub trait Conflicts: Send + 'static {
    /// The competing owners now. Err when the services cannot be listed.
    fn scan(&self) -> Result<Report, String>;
    /// Stops a service that `owns_bus` names and waits for it to stop. Not running counts as stopped.
    fn stop_service(&self, name: &str) -> Result<(), StopError>;
    /// Starts a service that `owns_bus` names. Already running counts as started.
    fn start_service(&self, name: &str) -> Result<(), String>;
    /// Writes Windows Dynamic Lighting for this user: on or off.
    fn set_dynamic_lighting(&self, enabled: bool) -> Result<(), String>;
}

/// Why an OpenRGB run must not start now, or None when it may.
pub fn blocker_from(report: &Report) -> Option<String> {
    if let Some(name) = report.services.first() {
        return Some(format!("{name} is running"));
    }
    match &report.dynamic_lighting {
        DynamicLightingState::Off => None,
        DynamicLightingState::On => Some(format!("{DYNAMIC_LIGHTING} is on")),
        DynamicLightingState::Unknown(e) => Some(e.clone()),
    }
}

pub struct WinConflicts;

/// Classifies `ControlService` failure codes: ONLY errors guaranteeing Windows refused the stop
/// request before dispatching it are `NotAccepted`; everything else (including 1053
/// `ERROR_SERVICE_REQUEST_TIMEOUT`) is treated as `Uncertain` so `rgb.toml` keeps the name (Opus 2).
fn classify_control_service_err(name: &str, code: u32) -> StopError {
    let msg = format!("cannot stop {name} (error {code})");
    match code {
        ERROR_ACCESS_DENIED
        | ERROR_DEPENDENT_SERVICES_RUNNING
        | ERROR_INVALID_HANDLE
        | ERROR_INVALID_NAME
        | ERROR_INVALID_SERVICE_CONTROL
        | ERROR_SERVICE_CANNOT_ACCEPT_CTRL
        | ERROR_SERVICE_DOES_NOT_EXIST => StopError::NotAccepted(msg),
        _ => StopError::Uncertain(msg),
    }
}

impl Conflicts for WinConflicts {
    fn scan(&self) -> Result<Report, String> {
        let mut services: Vec<String> = running_services()?
            .into_iter()
            .filter(|n| owns_bus(n))
            .collect();
        services.sort();
        services.dedup();
        let dynamic_lighting = match ambient_lighting() {
            Ok(0) => DynamicLightingState::Off,
            Ok(_) => DynamicLightingState::On,
            Err(e) => DynamicLightingState::Unknown(e),
        };
        Ok(Report {
            services,
            dynamic_lighting,
        })
    }

    fn stop_service(&self, name: &str) -> Result<(), StopError> {
        check_owned(name).map_err(StopError::NotAccepted)?;
        with_service(name, SERVICE_STOP | SERVICE_QUERY_STATUS, |svc| {
            // SAFETY: `svc` is open with SERVICE_STOP and SERVICE_QUERY_STATUS for the call; the status is written in full by ControlService or QueryServiceStatus before it is read.
            unsafe {
                let mut status: SERVICE_STATUS = std::mem::zeroed();
                if ControlService(svc, SERVICE_CONTROL_STOP, &mut status) == 0 {
                    let code = GetLastError();
                    return if code == ERROR_SERVICE_NOT_ACTIVE {
                        Ok(())
                    } else {
                        Err(classify_control_service_err(name, code))
                    };
                }
                let deadline = Instant::now() + STOP_WAIT;
                loop {
                    if QueryServiceStatus(svc, &mut status) == 0 {
                        return Err(StopError::Uncertain(format!(
                            "cannot read the state of {name}"
                        )));
                    }
                    if status.dwCurrentState == SERVICE_STOPPED {
                        return Ok(());
                    }
                    if Instant::now() >= deadline {
                        return Err(StopError::Uncertain(format!(
                            "{name} did not stop within 5 s"
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        })
        .map_err(StopError::from_with_service)
    }

    fn start_service(&self, name: &str) -> Result<(), String> {
        check_owned(name)?;
        with_service(name, SERVICE_START | SERVICE_QUERY_STATUS, |svc| {
            // SAFETY: `svc` is open with SERVICE_START and SERVICE_QUERY_STATUS for the call.
            unsafe {
                let mut status: SERVICE_STATUS = std::mem::zeroed();
                if QueryServiceStatus(svc, &mut status) == 0 {
                    return Err(StopError::Uncertain(format!(
                        "cannot read the state of {name}"
                    )));
                }
                // If the service is still stopping (`SERVICE_STOP_PENDING`), wait until `SERVICE_STOPPED`
                // before calling `StartServiceW` (Opus 2 — Microsoft "Starting a Service" guidance).
                if status.dwCurrentState == SERVICE_STOP_PENDING {
                    let deadline = Instant::now() + STOP_WAIT;
                    loop {
                        if Instant::now() >= deadline {
                            return Err(StopError::Uncertain(format!(
                                "{name} is still stopping; keep saved to restart later"
                            )));
                        }
                        std::thread::sleep(Duration::from_millis(100));
                        if QueryServiceStatus(svc, &mut status) == 0 {
                            return Err(StopError::Uncertain(format!(
                                "cannot read the state of {name}"
                            )));
                        }
                        if status.dwCurrentState == SERVICE_STOPPED {
                            break;
                        }
                        if status.dwCurrentState == SERVICE_RUNNING {
                            return Ok(());
                        }
                    }
                }
                if StartServiceW(svc, 0, null()) != 0 {
                    return Ok(());
                }
                let code = GetLastError();
                if code == ERROR_SERVICE_ALREADY_RUNNING {
                    Ok(())
                } else {
                    Err(StopError::NotAccepted(format!(
                        "cannot start {name} (error {code})"
                    )))
                }
            }
        })
        .map_err(|e| StopError::from_with_service(e).message().to_owned())
    }

    fn set_dynamic_lighting(&self, enabled: bool) -> Result<(), String> {
        let key = utf16z(r"Software\Microsoft\Lighting");
        let value = utf16z("AmbientLightingEnabled");
        let data = u32::from(enabled);
        // SAFETY: NUL-terminated names that live for the call; `data` is a u32 and REG_DWORD is 4 bytes.
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_DWORD,
                (&raw const data).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if r == 0 {
            Ok(())
        } else {
            Err(format!("cannot write {DYNAMIC_LIGHTING} (error {r})"))
        }
    }
}

/// Only the services `owns_bus` names may be stopped or started.
fn check_owned(name: &str) -> Result<(), String> {
    if owns_bus(name) {
        Ok(())
    } else {
        Err(format!("{name} is not an RGB service SysVane may change"))
    }
}

fn owns_bus(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    OWNERS.iter().any(|o| o.eq_ignore_ascii_case(name)) || WORDS.iter().any(|w| lower.contains(w))
}

fn ambient_lighting() -> Result<u32, String> {
    let key = utf16z(r"Software\Microsoft\Lighting");
    let value = utf16z("AmbientLightingEnabled");
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: NUL-terminated names; `data` is a u32 and `size` says so.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &mut size,
        )
    };
    if r == 0 {
        Ok(data)
    } else {
        Err("cannot read the Windows Dynamic Lighting setting".to_owned())
    }
}

fn utf16z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

impl StopError {
    fn from_with_service(err: WithServiceErr) -> Self {
        match err {
            WithServiceErr::Open(msg) => Self::NotAccepted(msg),
            WithServiceErr::Inner(se) => se,
        }
    }
}

enum WithServiceErr {
    Open(String),
    Inner(StopError),
}

/// Opens one service with `access` and runs `f` on it; both handles are closed on every path.
/// A service that no longer exists (uninstalled) succeeds as a no-op so revert can clear it.
fn with_service(
    name: &str,
    access: u32,
    f: impl FnOnce(SC_HANDLE) -> Result<(), StopError>,
) -> Result<(), WithServiceErr> {
    let name_w = utf16z(name);
    // SAFETY: handles are checked for null and closed on every path; `name_w` is NUL-terminated and lives for the call.
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return Err(WithServiceErr::Open(
                "cannot open the service manager".to_owned(),
            ));
        }
        let svc = OpenServiceW(scm, name_w.as_ptr(), access);
        let result = if svc.is_null() {
            let code = GetLastError();
            if code == ERROR_SERVICE_DOES_NOT_EXIST {
                Ok(())
            } else {
                Err(WithServiceErr::Open(format!(
                    "cannot open {name} (error {code})"
                )))
            }
        } else {
            let r = f(svc).map_err(WithServiceErr::Inner);
            CloseServiceHandle(svc);
            r
        };
        CloseServiceHandle(scm);
        result
    }
}

/// The names of the running Win32 services. Any failure to list them is an error (fail closed).
fn running_services() -> Result<Vec<String>, String> {
    const ERR: &str = "cannot list the services";
    // SAFETY: the manager handle is closed on every path; the buffer is 8-byte aligned and passed with its
    // size; the names read from it are valid only while the buffer lives, and they are copied out.
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_ENUMERATE_SERVICE);
        if scm.is_null() {
            return Err(ERR.to_owned());
        }
        let mut names = Vec::new();
        let mut resume = 0u32;
        let result = loop {
            let mut buf = vec![0u64; 8192];
            let (mut needed, mut count) = (0u32, 0u32);
            let ok = EnumServicesStatusExW(
                scm,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_ACTIVE,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut needed,
                &mut count,
                &mut resume,
                null(),
            );
            if ok == 0 && GetLastError() != ERROR_MORE_DATA {
                break Err(ERR.to_owned());
            }
            let items = buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>();
            for i in 0..count as usize {
                let s = &*items.add(i);
                if s.ServiceStatusProcess.dwCurrentState == SERVICE_RUNNING {
                    names.push(wide(s.lpServiceName));
                }
            }
            if ok != 0 {
                break Ok(names);
            }
        };
        CloseServiceHandle(scm);
        result
    }
}

/// A NUL-terminated UTF-16 string from the service list.
///
/// # Safety
/// `p` must point at a NUL-terminated UTF-16 string that stays alive for the call.
unsafe fn wide(p: *const u16) -> String {
    let mut n = 0;
    // SAFETY: the caller guarantees the terminator.
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::{Arc, Mutex, MutexGuard};

    /// The in-memory RGB state and a record of every change asked for, plus error injection.
    #[derive(Default)]
    pub struct FakeState {
        pub running_services: Vec<String>,
        pub dynamic_lighting: DynamicLightingState,
        pub stopped_calls: Vec<String>,
        pub started_calls: Vec<String>,
        pub dl_writes: Vec<bool>,
        /// Services whose stop fails definitely (`NotAccepted`) or with uncertain state (`Uncertain`).
        pub fail_stop: Vec<String>,
        pub fail_stop_uncertain: Vec<String>,
        /// Services currently simulated as `SERVICE_STOP_PENDING` (cannot start until cleared — Opus 2).
        pub stop_pending: Vec<String>,
        pub fail_start: Vec<String>,
        pub fail_dl: bool,
        pub fail_scan: bool,
    }

    /// Shared, so a test keeps a handle after the module owns a clone.
    #[derive(Clone, Default)]
    pub struct FakeConflicts(pub Arc<Mutex<FakeState>>);

    impl FakeConflicts {
        pub fn with(running: &[&str], dynamic_lighting: DynamicLightingState) -> Self {
            let fake = Self::default();
            {
                let mut s = fake.state();
                s.running_services = running.iter().map(|n| (*n).to_owned()).collect();
                s.dynamic_lighting = dynamic_lighting;
            }
            fake
        }

        pub fn state(&self) -> MutexGuard<'_, FakeState> {
            self.0.lock().unwrap()
        }
    }

    impl Conflicts for FakeConflicts {
        fn scan(&self) -> Result<Report, String> {
            let s = self.state();
            if s.fail_scan {
                return Err("cannot list the services".to_owned());
            }
            let mut services: Vec<String> = s
                .running_services
                .iter()
                .filter(|n| owns_bus(n.as_str()))
                .cloned()
                .collect();
            services.sort();
            services.dedup();
            Ok(Report {
                services,
                dynamic_lighting: s.dynamic_lighting.clone(),
            })
        }

        fn stop_service(&self, name: &str) -> Result<(), StopError> {
            check_owned(name).map_err(StopError::NotAccepted)?;
            let mut s = self.state();
            s.stopped_calls.push(name.to_owned());
            if s.fail_stop_uncertain.iter().any(|n| n == name) {
                // Simulate Windows accepting stop and entering STOP_PENDING (finishing after 5 s).
                if !s.stop_pending.iter().any(|n| n == name) {
                    s.stop_pending.push(name.to_owned());
                }
                return Err(StopError::Uncertain(format!(
                    "{name} did not stop within 5 s (fake)"
                )));
            }
            if s.fail_stop.iter().any(|n| n == name) {
                return Err(StopError::NotAccepted(format!("cannot stop {name} (fake)")));
            }
            s.running_services.retain(|n| n != name);
            Ok(())
        }

        fn start_service(&self, name: &str) -> Result<(), String> {
            check_owned(name)?;
            let mut s = self.state();
            s.started_calls.push(name.to_owned());
            if s.stop_pending.iter().any(|n| n == name) {
                return Err(format!(
                    "{name} is still stopping; keep saved to restart later"
                ));
            }
            if s.fail_start.iter().any(|n| n == name) {
                return Err(format!("cannot start {name} (fake)"));
            }
            if !s.running_services.iter().any(|n| n == name) {
                s.running_services.push(name.to_owned());
            }
            Ok(())
        }

        fn set_dynamic_lighting(&self, enabled: bool) -> Result<(), String> {
            let mut s = self.state();
            s.dl_writes.push(enabled);
            if s.fail_dl {
                return Err(format!("cannot write {DYNAMIC_LIGHTING} (fake)"));
            }
            s.dynamic_lighting = if enabled {
                DynamicLightingState::On
            } else {
                DynamicLightingState::Off
            };
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_services_and_words_block() {
        for name in [
            "ArmouryCrateService",
            "lightingservice",
            "SONiXDDRService",
            "CorsairDeviceControlService",
            "AsusAuraSvc",
            "CorsairHelper",
        ] {
            assert!(owns_bus(name), "{name}");
        }
        for name in ["Dhcp", "ROG Live Service", "AsusCertService", "Themes"] {
            assert!(!owns_bus(name), "{name}");
        }
    }

    #[test]
    fn blocker_from_refuses_on_an_owner_dynamic_lighting_on_and_unreadable() {
        let report = |services: &[&str], dl: DynamicLightingState| Report {
            services: services.iter().map(|s| (*s).to_owned()).collect(),
            dynamic_lighting: dl,
        };
        assert_eq!(blocker_from(&report(&[], DynamicLightingState::Off)), None);
        assert!(
            blocker_from(&report(&[], DynamicLightingState::On))
                .unwrap()
                .contains("Dynamic Lighting")
        );
        assert!(blocker_from(&report(&[], DynamicLightingState::Unknown("x".into()))).is_some());
        let why = blocker_from(&report(&["LightingService"], DynamicLightingState::Off)).unwrap();
        assert!(why.contains("LightingService"), "{why}");
    }

    #[test]
    fn active_lists_services_then_dynamic_lighting_when_it_holds() {
        let report = Report {
            services: vec!["AsusAuraSvc".into()],
            dynamic_lighting: DynamicLightingState::On,
        };
        assert_eq!(report.active(), ["AsusAuraSvc", DYNAMIC_LIGHTING]);
        let off = Report {
            services: vec![],
            dynamic_lighting: DynamicLightingState::Off,
        };
        assert!(off.active().is_empty());
    }

    #[test]
    fn names_outside_the_allowlist_are_refused_before_any_service_call() {
        // The real backend checks the name first; only the check runs here, never the service manager.
        assert!(check_owned("Dhcp").is_err());
        assert!(check_owned("LightingService").is_ok());
        let fake = fake::FakeConflicts::default();
        assert!(fake.stop_service("Dhcp").is_err());
        assert!(fake.start_service("Dhcp").is_err());
        assert!(fake.state().stopped_calls.is_empty());
        assert!(fake.state().started_calls.is_empty());
    }

    #[test]
    fn control_service_error_1053_is_classified_as_uncertain() {
        assert!(matches!(
            classify_control_service_err("LightingService", 1053),
            StopError::Uncertain(_)
        ));
        assert!(matches!(
            classify_control_service_err("LightingService", ERROR_ACCESS_DENIED),
            StopError::NotAccepted(_)
        ));
        assert!(matches!(
            classify_control_service_err("LightingService", 9999),
            StopError::Uncertain(_)
        ));
    }

    #[test]
    fn the_real_service_list_reads_without_error() {
        assert!(running_services().is_ok());
    }
}
