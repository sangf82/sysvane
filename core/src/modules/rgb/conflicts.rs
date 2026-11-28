//! Whether another RGB owner holds the buses right now. Read only: it lists services and reads one registry
//! value, and changes neither. Fail closed: a read that cannot finish counts as a conflict.

use std::ptr::null;
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, GetLastError};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW,
    SC_ENUM_PROCESS_INFO, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_RUNNING,
    SERVICE_WIN32,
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

pub trait Conflicts: Send + 'static {
    /// Why an OpenRGB call must not run now, or None when it may.
    fn blocker(&self) -> Option<String>;
}

pub struct WinConflicts;

impl Conflicts for WinConflicts {
    fn blocker(&self) -> Option<String> {
        match running_services() {
            Err(e) => Some(e),
            Ok(names) => names
                .into_iter()
                .find(|n| owns_bus(n))
                .map(|n| format!("{n} is running"))
                .or_else(|| dynamic_lighting_verdict(ambient_lighting())),
        }
    }
}

fn owns_bus(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    OWNERS.iter().any(|o| o.eq_ignore_ascii_case(name)) || WORDS.iter().any(|w| lower.contains(w))
}

/// Dynamic Lighting on (1) refuses, and so does a value that cannot be read.
fn dynamic_lighting_verdict(read: Result<u32, String>) -> Option<String> {
    match read {
        Ok(0) => None,
        Ok(_) => Some("Windows Dynamic Lighting is on".to_owned()),
        Err(e) => Some(e),
    }
}

fn ambient_lighting() -> Result<u32, String> {
    let key: Vec<u16> = r"Software\Microsoft\Lighting"
        .encode_utf16()
        .chain([0])
        .collect();
    let value: Vec<u16> = "AmbientLightingEnabled".encode_utf16().chain([0]).collect();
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

    /// Reports a fixed verdict: `Some(reason)` refuses.
    pub struct FakeConflicts(pub Option<String>);

    impl Conflicts for FakeConflicts {
        fn blocker(&self) -> Option<String> {
            self.0.clone()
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
    fn dynamic_lighting_refuses_on_one_and_on_any_read_failure() {
        assert_eq!(dynamic_lighting_verdict(Ok(0)), None);
        assert!(dynamic_lighting_verdict(Ok(1)).is_some());
        assert!(dynamic_lighting_verdict(Err("x".into())).is_some());
    }

    #[test]
    fn the_real_service_list_reads_without_error() {
        assert!(running_services().is_ok());
    }
}
