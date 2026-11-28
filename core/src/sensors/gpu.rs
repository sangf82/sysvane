//! GPU readings across NVIDIA (NVML) and AMD (ADLX), read in a worker process (`worker.rs`).
//! ADLX is loaded dynamically from System32 (`amdadlx64.dll`) so there is no link-time SDK
//! dependency and the core stays free of vendor driver DLLs outside this worker.

use libloading::Library;
use nvml_wrapper::{
    Nvml,
    enum_wrappers::device::{Clock, TemperatureSensor},
};
use std::ffi::{CStr, c_char, c_void};
use sysvane_wire::Gpu;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

const MIB: u64 = 1024 * 1024;

fn sort_gpus(gpus: &mut [Gpu]) {
    gpus.sort_by_key(|g| g.integrated);
}

fn read_nvml(nvml: &Nvml) -> Vec<Gpu> {
    let Ok(count) = nvml.device_count() else {
        return Vec::new();
    };
    let driver = nvml.sys_driver_version().ok();
    (0..count)
        .filter_map(|i| {
            let d = nvml.device_by_index(i).ok()?;
            let mem = d.memory_info().ok()?;
            Some(Gpu {
                name: d.name().ok()?,
                vendor: "NVIDIA".to_owned(),
                integrated: false,
                driver: driver.clone(),
                util: d.utilization_rates().map(|u| u.gpu).unwrap_or(0),
                mem_used: mem.used,
                mem_total: mem.total,
                temp_c: d.temperature(TemperatureSensor::Gpu).ok(),
                power_w: d.power_usage().ok().map(|mw| mw as f32 / 1000.0),
                power_limit_w: d.enforced_power_limit().ok().map(|mw| mw as f32 / 1000.0),
                clock_gr_mhz: d.clock_info(Clock::Graphics).ok(),
                clock_mem_mhz: d.clock_info(Clock::Memory).ok(),
                fan_pct: d.fan_speed(0).ok(),
                fan_rpm: None,
                enc_util: d.encoder_utilization().ok().map(|u| u.utilization),
                dec_util: d.decoder_utilization().ok().map(|u| u.utilization),
                pcie_gen: d.current_pcie_link_gen().ok(),
                pcie_width: d.current_pcie_link_width().ok(),
            })
        })
        .collect()
}

fn is_amd_vendor(vendor: &str) -> bool {
    let s = vendor.trim();
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u32::from_str_radix(hex, 16) == Ok(0x1002)
}

fn adlx_pci_gen(bus_type: i32) -> Option<u32> {
    match bus_type {
        3 => Some(1),
        4 => Some(2),
        5 => Some(3),
        6 => Some(4),
        7 => Some(5),
        _ => None,
    }
}

fn mb_to_bytes(mb: i32) -> u64 {
    u64::try_from(mb).unwrap_or(0) * MIB
}

fn clamp_pct(v: f64) -> Option<u32> {
    v.is_finite().then(|| v.round().clamp(0.0, 100.0) as u32)
}

fn valid_temp_c(v: f64) -> Option<u32> {
    (v.is_finite() && v > 0.0 && v <= 150.0).then(|| v.round() as u32)
}

fn valid_power_w(v: f64) -> Option<f32> {
    (v.is_finite() && (0.0..2000.0).contains(&v)).then_some(v as f32)
}

mod adlx {
    use super::*;

    type Result_ = i32;
    const ADLX_OK: Result_ = 0;
    const ADLX_ALREADY_INITIALIZED: Result_ = 2;
    /// ADLX_MAKE_FULL_VER(2, 0, 0, 125).
    const FULL_VERSION: u64 = (2 << 48) | 125;
    const MAX_GPUS: u32 = 16;

    // ADLX_GPU_TYPE (ADLXDefines.h)
    const GPU_TYPE_INTEGRATED: i32 = 1;

    // IADLXInterface (ISystem.h / ADLXDefines.h)
    const RELEASE: usize = 1;
    const QUERY_INTERFACE: usize = 2;

    // IADLXSystemVtbl (ISystem.h): GetHybridGraphicsType 0, GetGPUs 1, QueryInterface 2, ..., GetPerformanceMonitoringServices 9.
    const SYSTEM_GET_GPUS: usize = 1;
    const SYSTEM_GET_PERF_SERVICES: usize = 9;

    // IADLXGPUListVtbl (ISystem.h): Size 3, ..., At_GPUList 11.
    const LIST_SIZE: usize = 3;
    const LIST_AT_GPU: usize = 11;

    // IADLXGPUVtbl (ISystem.h): VendorId 3, ASICFamilyType 4, Type 5, IsExternal 6, Name 7,
    // DriverPath 8, PNPString 9, HasDesktops 10, TotalVRAM 11.
    const GPU_VENDOR_ID: usize = 3;
    const GPU_TYPE: usize = 5;
    const GPU_NAME: usize = 7;
    const GPU_TOTAL_VRAM: usize = 11;

    // IADLXGPU1Vtbl (ISystem1.h): PCIBusType 19, PCIBusLaneWidth 20.
    const GPU1_PCI_BUS_TYPE: usize = 19;
    const GPU1_PCI_LANE_WIDTH: usize = 20;

    // IADLXGPU2Vtbl (ISystem2.h): IsPowerOff 23, ..., AMDSoftwareVersion 31, DriverVersion 32.
    const GPU2_IS_POWER_OFF: usize = 23;
    const GPU2_AMD_SOFTWARE_VERSION: usize = 31;
    const GPU2_DRIVER_VERSION: usize = 32;

    // IADLXPerformanceMonitoringServicesVtbl (IPerformanceMonitoring.h):
    // ..., GetCurrentGPUMetrics 18, ..., GetSupportedGPUMetrics 21.
    const PERF_GET_CURRENT_GPU_METRICS: usize = 18;
    const PERF_GET_SUPPORTED_GPU_METRICS: usize = 21;

    // IADLXGPUMetricsSupportVtbl (IPerformanceMonitoring.h)
    const SUP_USAGE: usize = 3;
    const SUP_CLOCK: usize = 4;
    const SUP_VRAM_CLOCK: usize = 5;
    const SUP_TEMP: usize = 6;
    const SUP_HOTSPOT: usize = 7;
    const SUP_POWER: usize = 8;
    const SUP_BOARD_POWER: usize = 9;
    const SUP_FAN: usize = 10;
    const SUP_VRAM: usize = 11;

    // IADLXGPUMetricsVtbl (IPerformanceMonitoring.h)
    const MET_USAGE: usize = 4;
    const MET_CLOCK: usize = 5;
    const MET_VRAM_CLOCK: usize = 6;
    const MET_TEMP: usize = 7;
    const MET_HOTSPOT: usize = 8;
    const MET_POWER: usize = 9;
    const MET_BOARD_POWER: usize = 10;
    const MET_FAN: usize = 11;
    const MET_VRAM: usize = 12;

    type QueryFullVersion = unsafe extern "C" fn(*mut u64) -> Result_;
    type Init = unsafe extern "C" fn(u64, *mut *mut c_void) -> Result_;
    type Terminate = unsafe extern "C" fn() -> Result_;
    type Slot = unsafe extern "system" fn();

    #[derive(Clone, Copy)]
    struct Obj(*mut c_void);

    impl Obj {
        unsafe fn method<F: Copy>(self, slot: usize) -> Option<F> {
            if self.0.is_null() {
                return None;
            }
            // SAFETY: ADLX objects start with a pointer to their vtable.
            let vtbl = unsafe { *(self.0 as *const *const Slot) };
            if vtbl.is_null() {
                return None;
            }
            // SAFETY: caller selects a valid vtable slot for this interface.
            let f = unsafe { *vtbl.add(slot) };
            // SAFETY: caller pairs slot with its exact C signature.
            Some(unsafe { std::mem::transmute_copy::<Slot, F>(&f) })
        }

        fn release(self) {
            type F = unsafe extern "system" fn(*mut c_void) -> i32;
            // SAFETY: Release is slot 1 of IADLXInterface.
            if let Some(f) = unsafe { self.method::<F>(RELEASE) } {
                unsafe { f(self.0) };
            }
        }

        fn query_interface(self, iid: &[u16]) -> Option<Held> {
            type F =
                unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> Result_;
            // SAFETY: QueryInterface is slot 2 of IADLXInterface; iid is NUL-terminated UTF-16.
            let f = unsafe { self.method::<F>(QUERY_INTERFACE)? };
            let mut out = std::ptr::null_mut();
            let r = unsafe { f(self.0, iid.as_ptr(), &mut out) };
            (r == ADLX_OK && !out.is_null()).then_some(Held(Obj(out)))
        }
    }

    struct Held(Obj);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    #[derive(Clone, Copy, Default)]
    struct MetricsSupport {
        usage: bool,
        clock: bool,
        vram_clock: bool,
        temp: bool,
        hotspot: bool,
        power: bool,
        board_power: bool,
        fan: bool,
        vram: bool,
    }

    struct AdlxGpu {
        raw: Held,
        ext2: Option<Held>,
        name: String,
        integrated: bool,
        driver: Option<String>,
        mem_total: u64,
        pcie_gen: Option<u32>,
        pcie_width: Option<u32>,
        support: std::cell::Cell<Option<MetricsSupport>>,
    }

    struct Terminator(Option<Terminate>);
    impl Drop for Terminator {
        fn drop(&mut self) {
            if let Some(term) = self.0 {
                // SAFETY: called once after all Held ADLX interfaces are released.
                unsafe { term() };
            }
        }
    }

    pub struct Adlx {
        gpus: Vec<AdlxGpu>,
        perf: Held,
        _term: Terminator,
        _lib: Library,
    }

    fn system_dll(name: &str) -> Option<String> {
        let mut buf = [0u16; 260];
        // SAFETY: valid buffer and capacity.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() {
            return None;
        }
        Some(format!(r"{}\{name}", String::from_utf16_lossy(&buf[..n])))
    }

    fn utf16_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn read_cstr(obj: Obj, slot: usize) -> Option<String> {
        type F = unsafe extern "system" fn(*mut c_void, *mut *const c_char) -> Result_;
        let f = unsafe { obj.method::<F>(slot)? };
        let mut ptr: *const c_char = std::ptr::null();
        if unsafe { f(obj.0, &mut ptr) } != ADLX_OK || ptr.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .trim()
            .to_owned();
        (!s.is_empty()).then_some(s)
    }

    unsafe fn read_flag(obj: Obj, slot: usize) -> bool {
        type F = unsafe extern "system" fn(*mut c_void, *mut u8) -> Result_;
        let Some(f) = (unsafe { obj.method::<F>(slot) }) else {
            return false;
        };
        let mut v = 0u8;
        unsafe { f(obj.0, &mut v) == ADLX_OK && v != 0 }
    }

    unsafe fn read_f64(obj: Obj, slot: usize) -> Option<f64> {
        type F = unsafe extern "system" fn(*mut c_void, *mut f64) -> Result_;
        let f = unsafe { obj.method::<F>(slot)? };
        let mut v = 0.0f64;
        (unsafe { f(obj.0, &mut v) } == ADLX_OK).then_some(v)
    }

    unsafe fn read_i32(obj: Obj, slot: usize) -> Option<i32> {
        type F = unsafe extern "system" fn(*mut c_void, *mut i32) -> Result_;
        let f = unsafe { obj.method::<F>(slot)? };
        let mut v = 0i32;
        (unsafe { f(obj.0, &mut v) } == ADLX_OK).then_some(v)
    }

    unsafe fn read_u32(obj: Obj, slot: usize) -> Option<u32> {
        type F = unsafe extern "system" fn(*mut c_void, *mut u32) -> Result_;
        let f = unsafe { obj.method::<F>(slot)? };
        let mut v = 0u32;
        (unsafe { f(obj.0, &mut v) } == ADLX_OK).then_some(v)
    }

    fn query_support(perf: Obj, gpu: Obj) -> Option<MetricsSupport> {
        type GetSup =
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> Result_;
        // SAFETY: GetSupportedGPUMetrics is slot 21 of IADLXPerformanceMonitoringServices.
        unsafe {
            let f = perf.method::<GetSup>(PERF_GET_SUPPORTED_GPU_METRICS)?;
            let mut sup = std::ptr::null_mut();
            if f(perf.0, gpu.0, &mut sup) != ADLX_OK || sup.is_null() {
                return None;
            }
            let sup = Held(Obj(sup));
            Some(MetricsSupport {
                usage: read_flag(sup.0, SUP_USAGE),
                clock: read_flag(sup.0, SUP_CLOCK),
                vram_clock: read_flag(sup.0, SUP_VRAM_CLOCK),
                temp: read_flag(sup.0, SUP_TEMP),
                hotspot: read_flag(sup.0, SUP_HOTSPOT),
                power: read_flag(sup.0, SUP_POWER),
                board_power: read_flag(sup.0, SUP_BOARD_POWER),
                fan: read_flag(sup.0, SUP_FAN),
                vram: read_flag(sup.0, SUP_VRAM),
            })
        }
    }

    impl Adlx {
        pub fn open() -> Option<Self> {
            let path = system_dll("amdadlx64.dll")?;
            if !std::path::Path::new(&path).exists() {
                return None;
            }
            // SAFETY: loading signed vendor DLL from System32.
            let lib = unsafe { Library::new(&path) }.ok()?;
            let init: Init = *unsafe { lib.get::<Init>(b"ADLXInitialize\0") }.ok()?;
            let term: Option<Terminate> = unsafe { lib.get::<Terminate>(b"ADLXTerminate\0") }
                .ok()
                .map(|s| *s);
            let ver = unsafe {
                lib.get::<QueryFullVersion>(b"ADLXQueryFullVersion\0")
                    .ok()
                    .and_then(|q| {
                        let mut v = 0u64;
                        (q(&mut v) == ADLX_OK && v != 0).then_some(v)
                    })
            }
            .unwrap_or(FULL_VERSION);
            let mut sys_ptr = std::ptr::null_mut();
            // SAFETY: valid out pointer and DLL/SDK version.
            let mut r = unsafe { init(ver, &mut sys_ptr) };
            if ((r != ADLX_OK && r != ADLX_ALREADY_INITIALIZED) || sys_ptr.is_null())
                && let Ok(init_incompat) =
                    unsafe { lib.get::<Init>(b"ADLXInitializeWithIncompatibleDriver\0") }
            {
                sys_ptr = std::ptr::null_mut();
                r = unsafe { init_incompat(ver, &mut sys_ptr) };
            }
            if (r != ADLX_OK && r != ADLX_ALREADY_INITIALIZED) || sys_ptr.is_null() {
                return None;
            }
            let _term = Terminator(term);
            let system = Obj(sys_ptr);

            type GetPerf = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Result_;
            type GetGpus = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Result_;
            type Size = unsafe extern "system" fn(*mut c_void) -> u32;
            type At = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Result_;

            let perf = unsafe {
                let mut ptr = std::ptr::null_mut();
                let f = system.method::<GetPerf>(SYSTEM_GET_PERF_SERVICES)?;
                if f(system.0, &mut ptr) != ADLX_OK || ptr.is_null() {
                    return None;
                }
                Held(Obj(ptr))
            };

            let list = unsafe {
                let mut ptr = std::ptr::null_mut();
                let f = system.method::<GetGpus>(SYSTEM_GET_GPUS)?;
                if f(system.0, &mut ptr) != ADLX_OK || ptr.is_null() {
                    return None;
                }
                Held(Obj(ptr))
            };

            let count = unsafe { list.0.method::<Size>(LIST_SIZE)?(list.0.0) }.min(MAX_GPUS);
            let iid_gpu2 = utf16_nul("IADLXGPU2");
            let iid_gpu1 = utf16_nul("IADLXGPU1");
            let mut gpus = Vec::new();

            for i in 0..count {
                let Some(raw) = (unsafe {
                    let mut ptr = std::ptr::null_mut();
                    let f = list.0.method::<At>(LIST_AT_GPU)?;
                    (f(list.0.0, i, &mut ptr) == ADLX_OK && !ptr.is_null())
                        .then_some(Held(Obj(ptr)))
                }) else {
                    continue;
                };
                // Fail closed on non-AMD or unreadable vendor IDs so NVML GPUs are never duplicated.
                let Some(vendor) = (unsafe { read_cstr(raw.0, GPU_VENDOR_ID) }) else {
                    continue;
                };
                if !is_amd_vendor(&vendor) {
                    continue;
                }
                let Some(name) = (unsafe { read_cstr(raw.0, GPU_NAME) }) else {
                    continue;
                };
                let integrated = unsafe { read_i32(raw.0, GPU_TYPE) } == Some(GPU_TYPE_INTEGRATED);
                let mem_total = unsafe { read_u32(raw.0, GPU_TOTAL_VRAM) }
                    .map(|mb| u64::from(mb) * MIB)
                    .unwrap_or(0);

                let ext2 = raw.0.query_interface(&iid_gpu2);
                let ext1 = if ext2.is_none() {
                    raw.0.query_interface(&iid_gpu1)
                } else {
                    None
                };
                let pci_obj = ext2.as_ref().or(ext1.as_ref()).map(|h| h.0);
                let pcie_gen = pci_obj
                    .and_then(|o| unsafe { read_i32(o, GPU1_PCI_BUS_TYPE) }.and_then(adlx_pci_gen));
                let pcie_width = pci_obj
                    .and_then(|o| unsafe { read_u32(o, GPU1_PCI_LANE_WIDTH) })
                    .filter(|&w| w > 0);
                let driver = ext2.as_ref().and_then(|h| unsafe {
                    read_cstr(h.0, GPU2_AMD_SOFTWARE_VERSION)
                        .or_else(|| read_cstr(h.0, GPU2_DRIVER_VERSION))
                });
                let powered_off = ext2
                    .as_ref()
                    .is_some_and(|h| unsafe { read_flag(h.0, GPU2_IS_POWER_OFF) });
                let support = std::cell::Cell::new(if powered_off {
                    None
                } else {
                    query_support(perf.0, raw.0)
                });

                gpus.push(AdlxGpu {
                    raw,
                    ext2,
                    name,
                    integrated,
                    driver,
                    mem_total,
                    pcie_gen,
                    pcie_width,
                    support,
                });
            }

            if gpus.is_empty() {
                return None;
            }
            Some(Self {
                gpus,
                perf,
                _term,
                _lib: lib,
            })
        }

        pub fn read(&self) -> Vec<Gpu> {
            type GetMetrics =
                unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> Result_;
            let Some(get_metrics) = (unsafe {
                self.perf
                    .0
                    .method::<GetMetrics>(PERF_GET_CURRENT_GPU_METRICS)
            }) else {
                return Vec::new();
            };

            self.gpus
                .iter()
                .map(|g| {
                    // Do not wake a powered-off dGPU just to poll sensors.
                    let powered_off = g
                        .ext2
                        .as_ref()
                        .is_some_and(|h| unsafe { read_flag(h.0, GPU2_IS_POWER_OFF) });
                    if powered_off {
                        return Gpu {
                            name: g.name.clone(),
                            vendor: "AMD".to_owned(),
                            integrated: g.integrated,
                            driver: g.driver.clone(),
                            util: 0,
                            mem_used: 0,
                            mem_total: g.mem_total,
                            temp_c: None,
                            power_w: None,
                            power_limit_w: None,
                            clock_gr_mhz: None,
                            clock_mem_mhz: None,
                            fan_pct: None,
                            fan_rpm: None,
                            enc_util: None,
                            dec_util: None,
                            pcie_gen: g.pcie_gen,
                            pcie_width: g.pcie_width,
                        };
                    }

                    let mut met_ptr = std::ptr::null_mut();
                    // SAFETY: GetCurrentGPUMetrics takes IADLXGPU* and IADLXGPUMetrics**.
                    let met = if unsafe { get_metrics(self.perf.0.0, g.raw.0.0, &mut met_ptr) }
                        == ADLX_OK
                        && !met_ptr.is_null()
                    {
                        Some(Held(Obj(met_ptr)))
                    } else {
                        None
                    };

                    let mut util = 0;
                    let mut mem_used = 0;
                    let mut temp_c = None;
                    let mut power_w = None;
                    let mut clock_gr_mhz = None;
                    let mut clock_mem_mhz = None;
                    let mut fan_rpm = None;

                    if let Some(m) = met {
                        if g.support.get().is_none() {
                            g.support.set(query_support(self.perf.0, g.raw.0));
                        }
                        let s = g.support.get();
                        let allow =
                            |check: fn(&MetricsSupport) -> bool| s.is_none_or(|x| check(&x));
                        unsafe {
                            if allow(|x| x.usage) {
                                util = read_f64(m.0, MET_USAGE).and_then(clamp_pct).unwrap_or(0);
                            }
                            if allow(|x| x.vram) {
                                mem_used = read_i32(m.0, MET_VRAM).map(mb_to_bytes).unwrap_or(0);
                            }
                            if allow(|x| x.temp) {
                                temp_c = read_f64(m.0, MET_TEMP).and_then(valid_temp_c);
                            }
                            if temp_c.is_none() && allow(|x| x.hotspot) {
                                temp_c = read_f64(m.0, MET_HOTSPOT).and_then(valid_temp_c);
                            }
                            if allow(|x| x.board_power) {
                                power_w = read_f64(m.0, MET_BOARD_POWER).and_then(valid_power_w);
                            }
                            if power_w.is_none() && allow(|x| x.power) {
                                power_w = read_f64(m.0, MET_POWER).and_then(valid_power_w);
                            }
                            if allow(|x| x.clock) {
                                clock_gr_mhz =
                                    read_i32(m.0, MET_CLOCK).and_then(|v| u32::try_from(v).ok());
                            }
                            if allow(|x| x.vram_clock) {
                                clock_mem_mhz = read_i32(m.0, MET_VRAM_CLOCK)
                                    .and_then(|v| u32::try_from(v).ok());
                            }
                            if allow(|x| x.fan) {
                                fan_rpm =
                                    read_i32(m.0, MET_FAN).and_then(|v| u32::try_from(v).ok());
                            }
                        }
                    }

                    Gpu {
                        name: g.name.clone(),
                        vendor: "AMD".to_owned(),
                        integrated: g.integrated,
                        driver: g.driver.clone(),
                        util,
                        mem_used,
                        mem_total: g.mem_total,
                        temp_c,
                        // An integrated GPU showed 130 W while idle, so its power reading is not trusted (likely package power); left out.
                        power_w: power_w.filter(|_| !g.integrated),
                        power_limit_w: None,
                        clock_gr_mhz,
                        clock_mem_mhz,
                        fan_pct: None,
                        fan_rpm,
                        enc_util: None,
                        dec_util: None,
                        pcie_gen: g.pcie_gen,
                        pcie_width: g.pcie_width,
                    }
                })
                .collect()
        }
    }
}

fn read_all(nvml: Option<&Nvml>, adlx: Option<&adlx::Adlx>) -> Option<Vec<Gpu>> {
    let mut gpus = Vec::new();
    if let Some(nvml) = nvml {
        gpus.extend(read_nvml(nvml));
    }
    if let Some(adlx) = adlx {
        gpus.extend(adlx.read());
    }
    sort_gpus(&mut gpus);
    (!gpus.is_empty()).then_some(gpus)
}

/// Worker entry point: see `worker::run`.
pub fn worker_main() {
    let nvml = Nvml::init().ok();
    let adlx = adlx::Adlx::open();
    crate::system::worker::run(|| read_all(nvml.as_ref(), adlx.as_ref()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_gpu(name: &str, vendor: &str, integrated: bool) -> Gpu {
        Gpu {
            name: name.to_owned(),
            vendor: vendor.to_owned(),
            integrated,
            driver: None,
            util: 0,
            mem_used: 0,
            mem_total: 0,
            temp_c: None,
            power_w: None,
            power_limit_w: None,
            clock_gr_mhz: None,
            clock_mem_mhz: None,
            fan_pct: None,
            fan_rpm: None,
            enc_util: None,
            dec_util: None,
            pcie_gen: None,
            pcie_width: None,
        }
    }

    #[test]
    fn amd_vendor_id_accepts_hex_formats() {
        assert!(is_amd_vendor("1002"));
        assert!(is_amd_vendor("0x1002"));
        assert!(is_amd_vendor(" 0X1002 "));
        assert!(!is_amd_vendor("10DE"));
        assert!(!is_amd_vendor(""));
    }

    #[test]
    fn adlx_conversions_map_units_and_reject_invalid_values() {
        assert_eq!(adlx_pci_gen(3), Some(1));
        assert_eq!(adlx_pci_gen(6), Some(4));
        assert_eq!(adlx_pci_gen(7), Some(5));
        assert_eq!(adlx_pci_gen(0), None);

        assert_eq!(mb_to_bytes(512), 512 * 1024 * 1024);
        assert_eq!(mb_to_bytes(-1), 0);

        assert_eq!(clamp_pct(42.6), Some(43));
        assert_eq!(clamp_pct(150.0), Some(100));
        assert_eq!(clamp_pct(f64::NAN), None);

        assert_eq!(valid_temp_c(54.6), Some(55));
        assert_eq!(valid_temp_c(0.0), None);
        assert_eq!(valid_temp_c(-10.0), None);
        assert_eq!(valid_temp_c(f64::INFINITY), None);

        assert_eq!(valid_power_w(18.5), Some(18.5));
        assert_eq!(valid_power_w(-1.0), None);
    }

    #[test]
    fn discrete_gpus_sort_before_integrated() {
        let mut list = vec![
            fake_gpu("AMD Radeon(TM) Graphics", "AMD", true),
            fake_gpu("NVIDIA GeForce RTX 5070 Ti", "NVIDIA", false),
            fake_gpu("AMD Radeon RX 7900 XT", "AMD", false),
        ];
        sort_gpus(&mut list);
        assert_eq!(
            list.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            vec![
                "NVIDIA GeForce RTX 5070 Ti",
                "AMD Radeon RX 7900 XT",
                "AMD Radeon(TM) Graphics",
            ]
        );
    }
}
