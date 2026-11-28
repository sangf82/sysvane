//! Read-only probe of GPU scaling: which GPU drives a display, what Windows (CCD) says its scaling is, and
//! what the vendor driver says. It only reads. It never calls SetDisplayConfig, NvAPI_DISP_SetDisplayConfig
//! or any ADLX setter. The vendor DLLs are loaded at run time and only here, so run it on an explicit
//! command (`--probe-scaling`), never from the sensor loop: it keeps the core's RAM unchanged.
//! Every failure is a value (`Native::Unsupported` / `Native::Unavailable`), never a panic. NVAPI and ADLX
//! structs carry a version that includes their size: the driver refuses a layout it does not know.
//! Ids and layouts: NVIDIA/nvapi `nvapi.h`, `nvapi_interface.h`; ADLX SDK `ISystem.h`, `IDisplays.h`,
//! `IDisplaySettings.h`. See docs/devices/monitor/gpu-scaling.md.

use libloading::Library;
use std::ffi::{CString, c_void};
use windows_sys::Win32::Devices::Display::{
    DISPLAYCONFIG_ADAPTER_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other(u16),
}

impl Vendor {
    /// From the PCI vendor id: 0x10DE NVIDIA, 0x1002 AMD (also 0x1022 for AMD APUs), 0x8086 Intel.
    pub fn from_pci(id: u16) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            other => Self::Other(other),
        }
    }

    fn name(self) -> String {
        match self {
            Self::Nvidia => "NVIDIA".to_owned(),
            Self::Amd => "AMD".to_owned(),
            Self::Intel => "Intel".to_owned(),
            Self::Other(id) => format!("PCI {id:04X}"),
        }
    }
}

/// `VEN_10DE` in an adapter device path such as `\\?\PCI#VEN_10DE&DEV_2C05&SUBSYS_...`.
pub fn vendor_from_adapter_path(path: &str) -> Option<Vendor> {
    let upper = path.to_ascii_uppercase();
    let at = upper.find("VEN_")? + 4;
    let hex = upper.get(at..at + 4)?;
    u16::from_str_radix(hex, 16).ok().map(Vendor::from_pci)
}

/// What the vendor driver reports for one display.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Native {
    /// `NV_SCALING` as the driver returned it.
    Nvidia(u32),
    Amd {
        supported: bool,
        enabled: bool,
    },
    /// No vendor API is tried for this GPU, or the driver says the feature is not there.
    Unsupported,
    Unavailable(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ScalingProbe {
    /// GDI name, `\\.\DISPLAY2`.
    pub display: String,
    pub monitor: String,
    pub vendor: Option<Vendor>,
    /// `DISPLAYCONFIG_SCALING` of the active path.
    pub ccd: u32,
    pub native: Native,
}

pub fn ccd_text(v: u32) -> String {
    match v {
        1 => "identity".to_owned(),
        2 => "centered".to_owned(),
        3 => "stretched".to_owned(),
        4 => "aspect ratio, centered max".to_owned(),
        5 => "custom".to_owned(),
        128 => "preferred".to_owned(),
        n => format!("unknown {n}"),
    }
}

/// `NV_SCALING` names from nvapi.h. 1 is labelled "monitor scaling" by the header's legacy alias, but the
/// header's own comment is "Balanced - Full Screen"; the match with the Control Panel is not confirmed.
pub fn nv_text(v: u32) -> String {
    match v {
        0 => "default (no change)".to_owned(),
        1 => "monitor scaling".to_owned(),
        2 => "GPU scaling, full screen".to_owned(),
        3 => "GPU scaling, centered".to_owned(),
        5 => "GPU scaling, aspect ratio".to_owned(),
        6 => "balanced, aspect ratio".to_owned(),
        7 => "balanced, centered".to_owned(),
        8 => "GPU scaling, integer".to_owned(),
        255 => "customized".to_owned(),
        n => format!("unknown {n}"),
    }
}

impl ScalingProbe {
    /// The read-only status line, such as "NVIDIA: monitor scaling" or "unavailable: nvapi64.dll not found".
    pub fn text(&self) -> String {
        let vendor = self.vendor.map_or_else(|| "GPU".to_owned(), Vendor::name);
        match &self.native {
            Native::Nvidia(v) => format!("{vendor}: {}", nv_text(*v)),
            Native::Amd {
                supported: false, ..
            } => format!("{vendor}: GPU scaling not supported"),
            Native::Amd { enabled, .. } => {
                format!(
                    "{vendor}: GPU scaling {}",
                    if *enabled { "on" } else { "off" }
                )
            }
            Native::Unsupported => format!("{vendor}: no vendor scaling control"),
            Native::Unavailable(why) => format!("unavailable: {why}"),
        }
    }

    pub fn line(&self) -> String {
        format!(
            "{} [{}]: Windows scaling {}; {}",
            self.display,
            self.monitor,
            ccd_text(self.ccd),
            self.text()
        )
    }
}

/// `(name, Some((supported, enabled)))` per display ADLX lists.
type AdlxDisplays = Vec<(String, Option<(bool, bool)>)>;

/// One active Windows display path, as CCD lists it.
struct Path {
    gdi: String,
    monitor: String,
    adapter: Option<String>,
    scaling: u32,
}

fn utf16(s: &[u16]) -> String {
    let len = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..len])
}

fn header(
    kind: i32,
    size: usize,
    adapter: windows_sys::Win32::Foundation::LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size as u32,
        adapterId: adapter,
        id,
    }
}

/// Active paths from QueryDisplayConfig. Read only.
fn paths() -> Result<Vec<Path>, String> {
    let mut found: Option<Vec<DISPLAYCONFIG_PATH_INFO>> = None;
    // The topology can change between the size call and the query; try a few times.
    for _ in 0..3 {
        let (mut np, mut nm) = (0u32, 0u32);
        // SAFETY: valid out pointers.
        let r = unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) };
        if r != ERROR_SUCCESS {
            return Err(format!("GetDisplayConfigBufferSizes failed ({r})"));
        }
        // SAFETY: these CCD structs are plain data; all-zero is valid.
        let mut list: Vec<DISPLAYCONFIG_PATH_INFO> =
            vec![unsafe { std::mem::zeroed() }; np as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> =
            vec![unsafe { std::mem::zeroed() }; nm as usize];
        // SAFETY: the buffers hold `np` and `nm` entries.
        let r = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut np,
                list.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if r == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if r != ERROR_SUCCESS {
            return Err(format!("QueryDisplayConfig failed ({r})"));
        }
        list.truncate(np as usize);
        found = Some(list);
        break;
    }
    let list = found.ok_or("the display layout kept changing")?;
    Ok(list
        .iter()
        .map(|p| {
            // SAFETY: each struct is plain data, its header says which one it is, and the size is its own.
            let mut src: DISPLAYCONFIG_SOURCE_DEVICE_NAME = unsafe { std::mem::zeroed() };
            src.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size_of_val(&src),
                p.sourceInfo.adapterId,
                p.sourceInfo.id,
            );
            let mut tgt: DISPLAYCONFIG_TARGET_DEVICE_NAME = unsafe { std::mem::zeroed() };
            tgt.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size_of_val(&tgt),
                p.targetInfo.adapterId,
                p.targetInfo.id,
            );
            let mut ad: DISPLAYCONFIG_ADAPTER_NAME = unsafe { std::mem::zeroed() };
            ad.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
                size_of_val(&ad),
                p.targetInfo.adapterId,
                0,
            );
            // SAFETY: each header points at a struct of exactly `header.size` bytes.
            let ok = |h: *mut DISPLAYCONFIG_DEVICE_INFO_HEADER| unsafe {
                DisplayConfigGetDeviceInfo(h) == ERROR_SUCCESS as i32
            };
            let gdi = if ok(&mut src.header) {
                utf16(&src.viewGdiDeviceName)
            } else {
                String::new()
            };
            let monitor = if ok(&mut tgt.header) {
                utf16(&tgt.monitorFriendlyDeviceName)
            } else {
                String::new()
            };
            let adapter = ok(&mut ad.header).then(|| utf16(&ad.adapterDevicePath));
            Path {
                gdi,
                monitor,
                adapter,
                scaling: p.targetInfo.scaling as u32,
            }
        })
        .collect())
}

/// Full path in System32, so a DLL planted in the working directory is never loaded.
fn system_dll(name: &str) -> Result<String, String> {
    let mut buf = [0u16; 260];
    // SAFETY: the buffer length is passed.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Err("cannot find the Windows system folder".to_owned());
    }
    Ok(format!(r"{}\{name}", String::from_utf16_lossy(&buf[..n])))
}

fn load(name: &str) -> Result<Library, String> {
    let path = system_dll(name)?;
    if !std::path::Path::new(&path).exists() {
        return Err(format!("{name} not found"));
    }
    // SAFETY: a signed vendor driver DLL from System32; its initialisers are the driver's own.
    unsafe { Library::new(&path) }.map_err(|e| format!("{name} did not load: {e}"))
}

// ---------------------------------------------------------------- NVIDIA

mod nv {
    use super::*;

    // nvapi_interface.h ids.
    const INITIALIZE: u32 = 0x0150_e828;
    const UNLOAD: u32 = 0xd22b_dd7e;
    const GET_DISPLAY_ID_BY_NAME: u32 = 0xae45_7190;
    const GET_DISPLAY_CONFIG: u32 = 0x11ab_ccf8;

    const OK: i32 = 0;
    /// Sanity caps on what a driver may report, so a bad count cannot make a huge allocation.
    const MAX_PATHS: u32 = 64;
    const MAX_TARGETS: u32 = 16;

    /// `NV_DISPLAYCONFIG_PATH_ADVANCED_TARGET_INFO_V1`, 128 bytes (pack 8): the 32 bytes before `timing`,
    /// then `NV_TIMING` (96 bytes), which is not read here.
    #[repr(C)]
    struct Advanced {
        version: u32,
        rotation: u32,
        scaling: u32,
        refresh_rate_1k: u32,
        flags: u32,
        connector: u32,
        tv_format: u32,
        timing_override: u32,
        timing: [u32; 24],
    }

    /// `NV_DISPLAYCONFIG_PATH_TARGET_INFO_V2`, 24 bytes.
    #[repr(C)]
    struct Target {
        display_id: u32,
        details: *mut Advanced,
        target_id: u32,
    }

    /// `NV_DISPLAYCONFIG_PATH_INFO_V2`, 48 bytes.
    #[repr(C)]
    struct PathInfo {
        version: u32,
        source_id: u32,
        target_count: u32,
        targets: *mut Target,
        source_mode: *mut c_void,
        flags: u32,
        os_adapter: *mut c_void,
    }

    const _: () = assert!(size_of::<Advanced>() == 128);
    const _: () = assert!(size_of::<Target>() == 24);
    const _: () = assert!(size_of::<PathInfo>() == 48);

    // MAKE_NVAPI_VERSION(type, ver) = sizeof(type) | (ver << 16)
    const ADVANCED_VER: u32 = 128 | (1 << 16);
    const PATH_VER: u32 = 48 | (2 << 16);

    type Query = unsafe extern "C" fn(u32) -> *mut c_void;
    type Init = unsafe extern "C" fn() -> i32;
    type ByName = unsafe extern "C" fn(*const u8, *mut u32) -> i32;
    type GetConfig = unsafe extern "C" fn(*mut u32, *mut PathInfo) -> i32;

    /// NVAPI hands out function pointers by id; null means this driver lacks the function.
    unsafe fn entry<F: Copy>(query: Query, id: u32, what: &str) -> Result<F, String> {
        // SAFETY: caller passes the function type the id belongs to.
        let p = unsafe { query(id) };
        if p.is_null() {
            return Err(format!("this NVIDIA driver has no {what}"));
        }
        // SAFETY: a non-null NVAPI entry is a function with the signature `F`.
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, F>(&p) })
    }

    /// The `NV_SCALING` the driver reports for the display with this GDI name.
    pub fn scaling(lib: &Library, gdi: &str) -> Result<u32, String> {
        // SAFETY: nvapi_QueryInterface(u32) -> pointer is its documented shape.
        let query: Query = *unsafe { lib.get::<Query>(b"nvapi_QueryInterface\0") }
            .map_err(|e| format!("nvapi_QueryInterface missing: {e}"))?;
        // SAFETY: each id is paired with its signature from nvapi.h.
        let (init, by_name, get_config) = unsafe {
            (
                entry::<Init>(query, INITIALIZE, "NvAPI_Initialize")?,
                entry::<ByName>(
                    query,
                    GET_DISPLAY_ID_BY_NAME,
                    "NvAPI_DISP_GetDisplayIdByDisplayName",
                )?,
                entry::<GetConfig>(query, GET_DISPLAY_CONFIG, "NvAPI_DISP_GetDisplayConfig")?,
            )
        };
        // SAFETY: NvAPI_Initialize takes nothing; it loads the driver interface and changes no display state.
        let r = unsafe { init() };
        if r != OK {
            return Err(format!("NvAPI_Initialize failed ({r})"));
        }
        let result = read(by_name, get_config, gdi);
        // SAFETY: NvAPI_Unload takes nothing; ignore its status, there is nothing to do about it.
        if let Ok(unload) = unsafe { entry::<Init>(query, UNLOAD, "NvAPI_Unload") } {
            unsafe { unload() };
        }
        result
    }

    fn read(by_name: ByName, get_config: GetConfig, gdi: &str) -> Result<u32, String> {
        let name = CString::new(gdi).map_err(|_| "display name has a NUL".to_owned())?;
        let mut id = 0u32;
        // SAFETY: `name` is NUL-terminated; `id` is a valid out pointer.
        let r = unsafe { by_name(name.as_ptr().cast(), &mut id) };
        if r != OK {
            return Err(format!("NVAPI does not know {gdi} ({r})"));
        }
        // Pass 1: how many paths.
        let mut count = 0u32;
        // SAFETY: a null array with count 0 is the documented way to ask for the count.
        let r = unsafe { get_config(&mut count, std::ptr::null_mut()) };
        if r != OK || count == 0 || count > MAX_PATHS {
            return Err(format!(
                "NvAPI_DISP_GetDisplayConfig count: status {r}, {count} paths"
            ));
        }
        // Pass 2: the target count of each path.
        let mut paths: Vec<PathInfo> = (0..count)
            .map(|_| PathInfo {
                version: PATH_VER,
                source_id: 0,
                target_count: 0,
                targets: std::ptr::null_mut(),
                source_mode: std::ptr::null_mut(),
                flags: 0,
                os_adapter: std::ptr::null_mut(),
            })
            .collect();
        // SAFETY: `paths` holds `count` initialised entries with the version set.
        let r = unsafe { get_config(&mut count, paths.as_mut_ptr()) };
        if r != OK {
            return Err(format!("NvAPI_DISP_GetDisplayConfig paths: status {r}"));
        }
        let count = (count as usize).min(paths.len());
        if paths[..count].iter().any(|p| p.target_count > MAX_TARGETS) {
            return Err("NVAPI reports too many targets on one path".to_owned());
        }
        // Pass 3: room for the targets and their advanced details.
        let mut targets: Vec<Vec<Target>> = Vec::new();
        let mut details: Vec<Vec<Advanced>> = Vec::new();
        for p in &mut paths[..count] {
            let n = p.target_count as usize;
            let mut d: Vec<Advanced> = (0..n)
                .map(|_| Advanced {
                    version: ADVANCED_VER,
                    rotation: 0,
                    scaling: 0,
                    refresh_rate_1k: 0,
                    flags: 0,
                    connector: 0,
                    tv_format: 0,
                    timing_override: 0,
                    timing: [0; 24],
                })
                .collect();
            let mut t: Vec<Target> = d
                .iter_mut()
                .map(|a| Target {
                    display_id: 0,
                    details: a,
                    target_id: 0,
                })
                .collect();
            p.targets = t.as_mut_ptr();
            // Moving a Vec does not move its heap buffer, so the pointers above stay valid.
            targets.push(t);
            details.push(d);
        }
        let mut count32 = count as u32;
        // SAFETY: every path points at `target_count` targets, each pointing at a versioned detail block.
        let r = unsafe { get_config(&mut count32, paths.as_mut_ptr()) };
        if r != OK {
            return Err(format!("NvAPI_DISP_GetDisplayConfig targets: status {r}"));
        }
        targets
            .iter()
            .zip(&details)
            .flat_map(|(t, d)| t.iter().zip(d))
            .find(|(t, _)| t.display_id == id)
            .map(|(_, d)| d.scaling)
            .ok_or_else(|| format!("NVAPI has no active path for {gdi}"))
    }
}

// ---------------------------------------------------------------- AMD

mod amd {
    use super::*;

    type Result_ = i32;
    const ADLX_OK: Result_ = 0;
    const ADLX_ALREADY_INITIALIZED: Result_ = 2;
    /// ADLX_MAKE_FULL_VER(2, 0, 0, 125): the SDK's own ADLX_FULL_VERSION (ADLXVersion.h).
    const FULL_VERSION: u64 = (2 << 48) | 125;

    type Init = unsafe extern "C" fn(u64, *mut *mut c_void) -> Result_;
    type Terminate = unsafe extern "C" fn() -> Result_;
    type Slot = unsafe extern "system" fn();

    // Every ADLX object starts with a pointer to its vtable; slot numbers come from the C vtable structs
    // in the SDK headers. A wrong number would call the wrong method, so each constant notes the methods
    /// that come before it in the header.
    // Slot = index in the C vtable struct. IADLXInterface members come first: Acquire 0, Release 1, QueryInterface 2.
    // The scaling interface has a writer after the last slot used; its slot is deliberately not named here.
    /// IADLXSystemVtbl (ISystem.h) has no IADLXInterface base: GetHybridGraphicsType 0, GetGPUs 1, QueryInterface 2, GetDisplaysServices 3.
    const SYSTEM_GET_DISPLAYS_SERVICES: usize = 3;
    /// IADLXInterface (ADLXDefines.h) members of every other vtable: Release.
    const RELEASE: usize = 1;
    /// IADLXDisplayServicesVtbl (IDisplays.h): ..., GetNumberOfDisplays 3, GetDisplays 4.
    const SERVICES_GET_DISPLAYS: usize = 4;
    /// IADLXDisplayServicesVtbl (IDisplays.h): Get3DLUT 5, GetGamut 6, GetGamma 7, GetDisplayChangedHandling 8, GetFreeSync 9, GetVirtualSuperResolution 10, GetGPUScaling 11.
    const SERVICES_GET_GPU_SCALING: usize = 11;
    /// IADLXDisplayListVtbl (IDisplays.h): Size 3 (first IADLXList member).
    const LIST_SIZE: usize = 3;
    /// IADLXDisplayListVtbl (IDisplays.h): Size 3, Empty 4, Begin 5, End 6, At 7, Clear 8, Remove_Back 9, Add_Back 10, At_DisplayList 11.
    const LIST_AT_DISPLAY: usize = 11;
    /// IADLXDisplayVtbl (IDisplays.h): ManufacturerID 3, DisplayType 4, ConnectorType 5, Name 6.
    const DISPLAY_NAME: usize = 6;
    /// IADLXGPUScalingVtbl (IDisplaySettings.h): IsSupported 3.
    const SCALING_IS_SUPPORTED: usize = 3;
    /// IADLXGPUScalingVtbl (IDisplaySettings.h): IsEnabled 4. The next slot (5) writes and is never called.
    const SCALING_IS_ENABLED: usize = 4;

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn is_enabled_is_not_the_slot_after_it() {
            // IADLXGPUScalingVtbl: IsSupported 3, IsEnabled 4, then the writer at 5.
            assert_ne!(SCALING_IS_ENABLED, SCALING_IS_SUPPORTED);
            assert_eq!(SCALING_IS_ENABLED, 4);
            assert!(
                [SCALING_IS_SUPPORTED, SCALING_IS_ENABLED]
                    .iter()
                    .all(|&s| s < 5)
            );
        }

        #[test]
        fn the_source_never_names_the_setter() {
            let setter = ["Set", "Enabled"].concat();
            assert!(!include_str!("scaling.rs").contains(&setter));
        }
    }

    /// A COM-style ADLX object. The slot call is only as safe as the header says.
    #[derive(Clone, Copy)]
    struct Obj(*mut c_void);

    impl Obj {
        /// # Safety
        /// `F` must be the signature of method `slot` of this interface.
        unsafe fn method<F: Copy>(self, slot: usize) -> Result<F, String> {
            if self.0.is_null() {
                return Err("ADLX returned a null object".to_owned());
            }
            // SAFETY: an ADLX object begins with its vtable pointer; slots are fn pointers.
            let vtbl = unsafe { *(self.0 as *const *const Slot) };
            if vtbl.is_null() {
                return Err("ADLX object has no vtable".to_owned());
            }
            // SAFETY: `slot` is inside the vtable of this interface.
            let f = unsafe { *vtbl.add(slot) };
            // SAFETY: the caller states the real signature.
            Ok(unsafe { std::mem::transmute_copy::<Slot, F>(&f) })
        }

        fn release(self) {
            type F = unsafe extern "system" fn(*mut c_void) -> i32;
            // SAFETY: Release is slot 1 of every IADLXInterface and takes only `this`.
            if let Ok(f) = unsafe { self.method::<F>(RELEASE) } {
                unsafe { f(self.0) };
            }
        }
    }

    /// Releases the object when dropped, also on an early error.
    struct Held(Obj);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    pub struct Session {
        lib: Library,
        system: Obj,
    }

    impl Session {
        pub fn open() -> Result<Self, String> {
            let lib = load("amdadlx64.dll")?;
            // SAFETY: the documented ADLXInitialize / ADLXTerminate signatures (ADLX.h).
            let init: Init = *unsafe { lib.get::<Init>(b"ADLXInitialize\0") }
                .map_err(|e| format!("ADLXInitialize missing: {e}"))?;
            let mut system: *mut c_void = std::ptr::null_mut();
            // SAFETY: valid out pointer; the version is the SDK's own.
            let r = unsafe { init(FULL_VERSION, &mut system) };
            if r != ADLX_OK && r != ADLX_ALREADY_INITIALIZED {
                return Err(format!("ADLXInitialize failed ({r})"));
            }
            Ok(Self {
                lib,
                system: Obj(system),
            })
        }

        /// `(display name, GPU scaling supported, enabled)` for every display ADLX lists.
        pub fn displays(&self) -> Result<AdlxDisplays, String> {
            type GetServices = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Result_;
            type GetList = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Result_;
            type Size = unsafe extern "system" fn(*mut c_void) -> u32;
            type At = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Result_;
            type Name =
                unsafe extern "system" fn(*mut c_void, *mut *const std::ffi::c_char) -> Result_;
            type Scaling =
                unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> Result_;
            type Flag = unsafe extern "system" fn(*mut c_void, *mut u8) -> Result_;
            // Lists stay far below this; a bad Size cannot make a long loop.
            const MAX_DISPLAYS: u32 = 64;

            // SAFETY: each type is the signature of the slot named beside its constant.
            unsafe {
                let mut services = std::ptr::null_mut();
                let r = self
                    .system
                    .method::<GetServices>(SYSTEM_GET_DISPLAYS_SERVICES)?(
                    self.system.0,
                    &mut services,
                );
                if r != ADLX_OK {
                    return Err(format!("GetDisplaysServices failed ({r})"));
                }
                let services = Held(Obj(services));
                let mut list = std::ptr::null_mut();
                let r =
                    services.0.method::<GetList>(SERVICES_GET_DISPLAYS)?(services.0.0, &mut list);
                if r != ADLX_OK {
                    return Err(format!("GetDisplays failed ({r})"));
                }
                let list = Held(Obj(list));
                let size = list.0.method::<Size>(LIST_SIZE)?(list.0.0).min(MAX_DISPLAYS);
                let mut out = Vec::new();
                for i in 0..size {
                    let mut display = std::ptr::null_mut();
                    if list.0.method::<At>(LIST_AT_DISPLAY)?(list.0.0, i, &mut display) != ADLX_OK {
                        continue;
                    }
                    let display = Held(Obj(display));
                    let mut name: *const std::ffi::c_char = std::ptr::null();
                    let name = if display.0.method::<Name>(DISPLAY_NAME)?(display.0.0, &mut name)
                        == ADLX_OK
                        && !name.is_null()
                    {
                        std::ffi::CStr::from_ptr(name)
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        String::new()
                    };
                    let mut sc = std::ptr::null_mut();
                    let state = if services.0.method::<Scaling>(SERVICES_GET_GPU_SCALING)?(
                        services.0.0,
                        display.0.0,
                        &mut sc,
                    ) == ADLX_OK
                    {
                        let sc = Held(Obj(sc));
                        let (mut supported, mut enabled) = (0u8, 0u8);
                        let ok = sc.0.method::<Flag>(SCALING_IS_SUPPORTED)?(sc.0.0, &mut supported)
                            == ADLX_OK;
                        let on = supported != 0
                            && sc.0.method::<Flag>(SCALING_IS_ENABLED)?(sc.0.0, &mut enabled)
                                == ADLX_OK;
                        ok.then_some((supported != 0, on && enabled != 0))
                    } else {
                        None
                    };
                    out.push((name, state));
                }
                Ok(out)
            }
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: ADLXTerminate takes nothing; called once, after every object was released.
            if let Ok(term) = unsafe { self.lib.get::<Terminate>(b"ADLXTerminate\0") } {
                unsafe { term() };
            }
        }
    }
}

// ---------------------------------------------------------------- probe

/// Probes every active display. Loads a vendor DLL only when a display is on that vendor's GPU.
pub fn probe_all() -> Vec<ScalingProbe> {
    let paths = match paths() {
        Ok(p) => p,
        Err(e) => {
            return vec![ScalingProbe {
                display: String::new(),
                monitor: String::new(),
                vendor: None,
                ccd: 0,
                native: Native::Unavailable(e),
            }];
        }
    };
    let mut nvapi: Option<Result<Library, String>> = None;
    let mut adlx: Option<Result<amd::Session, String>> = None;
    let mut adlx_displays: Option<Result<AdlxDisplays, String>> = None;
    paths
        .into_iter()
        .map(|p| {
            let vendor = p.adapter.as_deref().and_then(vendor_from_adapter_path);
            let native = match vendor {
                Some(Vendor::Nvidia) => match nvapi.get_or_insert_with(|| load("nvapi64.dll")) {
                    Ok(lib) => {
                        nv::scaling(lib, &p.gdi).map_or_else(Native::Unavailable, Native::Nvidia)
                    }
                    Err(e) => Native::Unavailable(e.clone()),
                },
                Some(Vendor::Amd) => {
                    if adlx.is_none() {
                        adlx = Some(amd::Session::open());
                    }
                    match adlx.as_ref() {
                        Some(Ok(session)) => {
                            let all = adlx_displays.get_or_insert_with(|| session.displays());
                            match all {
                                Ok(all) => amd_native(all, &p.monitor),
                                Err(e) => Native::Unavailable(e.clone()),
                            }
                        }
                        Some(Err(e)) => Native::Unavailable(e.clone()),
                        None => Native::Unavailable("ADLX did not start".to_owned()),
                    }
                }
                Some(_) => Native::Unsupported,
                None => Native::Unavailable("cannot tell which GPU drives this display".to_owned()),
            };
            ScalingProbe {
                display: p.gdi,
                monitor: p.monitor,
                vendor,
                ccd: p.scaling,
                native,
            }
        })
        .collect()
}

/// Matches an ADLX display to the CCD monitor by name (ADLX has no GDI name or LUID). Unmatched: the
/// message lists the names ADLX reported, so the owner can see why.
fn amd_native(all: &[(String, Option<(bool, bool)>)], monitor: &str) -> Native {
    let hit = all
        .iter()
        .find(|(n, _)| !monitor.is_empty() && n.eq_ignore_ascii_case(monitor));
    match hit {
        Some((_, Some((supported, enabled)))) => Native::Amd {
            supported: *supported,
            enabled: *enabled,
        },
        Some((_, None)) => Native::Unsupported,
        None => {
            let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
            Native::Unavailable(format!(
                "ADLX lists no display named {monitor:?} (it lists {names:?})"
            ))
        }
    }
}

/// The text the `--probe-scaling` command prints.
pub fn report() -> String {
    let probes = probe_all();
    if probes.is_empty() {
        return "no active displays".to_owned();
    }
    probes
        .iter()
        .map(ScalingProbe::line)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pci_vendor_ids_map_to_vendors() {
        assert_eq!(Vendor::from_pci(0x10DE), Vendor::Nvidia);
        assert_eq!(Vendor::from_pci(0x1002), Vendor::Amd);
        assert_eq!(Vendor::from_pci(0x8086), Vendor::Intel);
        assert_eq!(Vendor::from_pci(0x1234), Vendor::Other(0x1234));
    }

    #[test]
    fn the_vendor_is_read_from_an_adapter_path() {
        let nv = r"\\?\PCI#VEN_10DE&DEV_2C05&SUBSYS_00001043&REV_A1#4&2b#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}";
        assert_eq!(vendor_from_adapter_path(nv), Some(Vendor::Nvidia));
        assert_eq!(
            vendor_from_adapter_path(&nv.to_lowercase()),
            Some(Vendor::Nvidia)
        );
        assert_eq!(vendor_from_adapter_path(r"\\?\ROOT#BASIC"), None);
        assert_eq!(vendor_from_adapter_path("VEN_ZZ"), None);
        assert_eq!(vendor_from_adapter_path("VEN_10"), None);
    }

    #[test]
    fn scaling_values_become_text() {
        assert_eq!(ccd_text(3), "stretched");
        assert_eq!(ccd_text(99), "unknown 99");
        assert_eq!(nv_text(1), "monitor scaling");
        assert_eq!(nv_text(4), "unknown 4");
    }

    fn probe(vendor: Option<Vendor>, native: Native) -> ScalingProbe {
        ScalingProbe {
            display: r"\\.\DISPLAY1".to_owned(),
            monitor: "Fake".to_owned(),
            vendor,
            ccd: 3,
            native,
        }
    }

    #[test]
    fn the_status_line_names_vendor_and_state() {
        let t = |v, n| probe(v, n).text();
        assert_eq!(
            t(Some(Vendor::Nvidia), Native::Nvidia(1)),
            "NVIDIA: monitor scaling"
        );
        assert_eq!(
            t(
                Some(Vendor::Amd),
                Native::Amd {
                    supported: true,
                    enabled: false
                }
            ),
            "AMD: GPU scaling off"
        );
        assert_eq!(
            t(
                Some(Vendor::Amd),
                Native::Amd {
                    supported: false,
                    enabled: false
                }
            ),
            "AMD: GPU scaling not supported"
        );
        assert_eq!(
            t(Some(Vendor::Intel), Native::Unsupported),
            "Intel: no vendor scaling control"
        );
        assert_eq!(
            t(
                None,
                Native::Unavailable("nvapi64.dll not found".to_owned())
            ),
            "unavailable: nvapi64.dll not found"
        );
    }

    #[test]
    fn an_amd_display_is_matched_by_name_or_explained() {
        let all = vec![("Fake".to_owned(), Some((true, true)))];
        assert_eq!(
            amd_native(&all, "fake"),
            Native::Amd {
                supported: true,
                enabled: true
            }
        );
        assert!(matches!(amd_native(&all, "Other"), Native::Unavailable(_)));
        assert!(matches!(amd_native(&all, ""), Native::Unavailable(_)));
        assert_eq!(
            amd_native(&[("Fake".to_owned(), None)], "Fake"),
            Native::Unsupported
        );
    }
}
