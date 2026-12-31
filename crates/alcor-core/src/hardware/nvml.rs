//! Board power and GPU-core activity from NVML (`nvml.dll`, which the
//! driver installs in System32). WDDM's adapter perf data leaves power empty
//! on NVIDIA cards and only ever gives it as a share of the budget. Loaded from
//! System32 only, never from the application or working directory; without an
//! NVIDIA driver it is simply absent. NVML needs no administrator rights.

use crate::diagnostics::{startup_native, startup_phase};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_IMAGE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery,
    VirtualUnlock,
};
use windows::Win32::System::ProcessStatus::{EnumProcessModules, GetModuleInformation, MODULEINFO};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::{PCSTR, s, w};
mod details;
mod slowdown;
pub(super) use details::Throughput;

type Device = *mut c_void;
type Return = i32;
const SUCCESS: Return = 0;
/// `NVML_ERROR_NOT_SUPPORTED`.
const NOT_SUPPORTED: Return = 3;
/// `NVML_ERROR_GPU_IS_LOST` (TDR, eGPU removal, or driver reset).
const GPU_IS_LOST: Return = 15;

/// `nvmlPciInfo_t` as filled by `nvmlDeviceGetPciInfo_v3`.
#[repr(C)]
#[derive(Default)]
struct PciInfo {
    bus_id_legacy: [u8; 16],
    domain: u32,
    bus: u32,
    device: u32,
    pci_device_id: u32,
    pci_sub_system_id: u32,
    bus_id: [u8; 32],
}

type Query = unsafe extern "C" fn(Device, *mut u32) -> Return;
#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: u32,
    memory: u32,
}
type UtilizationQuery = unsafe extern "C" fn(Device, *mut Utilization) -> Return;

#[repr(C)]
#[derive(Default)]
struct FanSpeedInfo {
    version: u32,
    fan: u32,
    speed: u32,
}
const NVML_FAN_SPEED_INFO_V1: u32 = (size_of::<FanSpeedInfo>() as u32) | (1 << 24);
type FanRpmQuery = unsafe extern "C" fn(Device, *mut FanSpeedInfo) -> Return;

type NvApiQueryFn = unsafe extern "C" fn(u32) -> *mut c_void;
type NvApiInitFn = unsafe extern "C" fn() -> i32;
type NvApiEnumGpusFn = unsafe extern "C" fn(*mut [*mut c_void; 64], *mut u32) -> i32;
type NvApiGpuU32Fn = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;

struct NvApiFan {
    module: HMODULE,
    unload: Option<NvApiInitFn>,
    enum_gpus: NvApiEnumGpusFn,
    get_bus: NvApiGpuU32Fn,
    get_slot: Option<NvApiGpuU32Fn>,
    get_tach: NvApiGpuU32Fn,
    devices: Vec<(u32, Option<u32>, *mut c_void)>,
}

impl Drop for NvApiFan {
    fn drop(&mut self) {
        unsafe {
            if let Some(unload) = self.unload {
                let _ = unload();
            }
            let _ = FreeLibrary(self.module);
        }
    }
}

impl NvApiFan {
    fn load() -> Option<Self> {
        let module = unsafe {
            LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?
        };
        unsafe {
            let Some(qi): Option<NvApiQueryFn> = export(module, s!("nvapi_QueryInterface")) else {
                let _ = FreeLibrary(module);
                return None;
            };
            let resolve = |id: u32| -> *mut c_void { qi(id) };
            let init_ptr = resolve(0x0150_E828); // NvAPI_Initialize
            let unload_ptr = resolve(0xD22B_DD7E); // NvAPI_Unload
            let enum_ptr = resolve(0xE5AC_921F); // NvAPI_EnumPhysicalGPUs
            let bus_ptr = resolve(0x1BE0_B8E5); // NvAPI_GPU_GetBusId
            let slot_ptr = resolve(0x2A0A_350F); // NvAPI_GPU_GetBusSlotId
            let tach_ptr = resolve(0x5F60_8315); // NvAPI_GPU_GetTachReading
            if init_ptr.is_null() || enum_ptr.is_null() || bus_ptr.is_null() || tach_ptr.is_null()
            {
                let _ = FreeLibrary(module);
                return None;
            }
            let init: NvApiInitFn = std::mem::transmute_copy(&init_ptr);
            if init() != 0 {
                let _ = FreeLibrary(module);
                return None;
            }
            let unload: Option<NvApiInitFn> =
                (!unload_ptr.is_null()).then(|| std::mem::transmute_copy(&unload_ptr));
            let enum_gpus: NvApiEnumGpusFn = std::mem::transmute_copy(&enum_ptr);
            let get_bus: NvApiGpuU32Fn = std::mem::transmute_copy(&bus_ptr);
            let get_slot: Option<NvApiGpuU32Fn> =
                (!slot_ptr.is_null()).then(|| std::mem::transmute_copy(&slot_ptr));
            let get_tach: NvApiGpuU32Fn = std::mem::transmute_copy(&tach_ptr);
            let mut fan = Self {
                module,
                unload,
                enum_gpus,
                get_bus,
                get_slot,
                get_tach,
                devices: Vec::new(),
            };
            fan.refresh();
            (!fan.devices.is_empty()).then_some(fan)
        }
    }

    fn refresh(&mut self) {
        self.devices.clear();
        unsafe {
            let mut handles = [std::ptr::null_mut(); 64];
            let mut count = 0u32;
            if (self.enum_gpus)(&mut handles, &mut count) != 0 || count == 0 {
                return;
            }
            for &h in handles.iter().take((count as usize).min(64)) {
                if h.is_null() {
                    continue;
                }
                let mut bus = 0u32;
                if (self.get_bus)(h, &mut bus) == 0 {
                    let slot = self.get_slot.and_then(|f| {
                        let mut s = 0u32;
                        (f(h, &mut s) == 0).then_some(s)
                    });
                    self.devices.push((bus, slot, h));
                }
            }
        }
    }

    fn tach_rpm(&self, bus: u32, device: u32) -> Option<u32> {
        let &(_, _, handle) = self
            .devices
            .iter()
            .find(|&&(b, s, _)| b == bus && s.is_none_or(|slot| slot == device))
            .or_else(|| self.devices.iter().find(|&&(b, _, _)| b == bus))?;
        let mut rpm = 0u32;
        if unsafe { (self.get_tach)(handle, &mut rpm) } == 0 && rpm <= 20_000 {
            Some(rpm)
        } else {
            None
        }
    }
}

type DeviceCount = unsafe extern "C" fn(*mut u32) -> Return;
type DeviceByIndex = unsafe extern "C" fn(u32, *mut Device) -> Return;
type DevicePciInfo = unsafe extern "C" fn(Device, *mut PciInfo) -> Return;

pub(crate) struct Nvml {
    count: DeviceCount,
    by_index: DeviceByIndex,
    pci_info: DevicePciInfo,
    power_usage: Option<Query>,
    power_limit: Option<Query>,
    details: details::Queries,
    utilization: Option<UtilizationQuery>,
    fan_count: Option<Query>,
    fan_rpm: Option<FanRpmQuery>,
    nvapi_fan: Option<NvApiFan>,
    /// PCI bus and device number of each GPU NVML manages.
    devices: Vec<(u32, u32, u32, Device)>,
    gpu_lost: AtomicBool,
}

// NVML is thread-safe and its device handles stay valid for the process.
unsafe impl Send for Nvml {}

/// Looks up an export and casts it to the function type it is documented with.
unsafe fn export<F: Copy>(module: windows::Win32::Foundation::HMODULE, name: PCSTR) -> Option<F> {
    let f = unsafe { GetProcAddress(module, name) }?;
    debug_assert_eq!(size_of::<F>(), size_of_val(&f));
    Some(unsafe { std::mem::transmute_copy(&f) })
}

// Two wake/display transitions faulted at the same address in this NVML
// build (#765). A native access violation never returns an NVML error.
pub(super) fn drivers_supported<'a>(mut versions: impl Iterator<Item = &'a str>) -> bool {
    if versions.any(|v| v.trim() == "32.0.15.6624") {
        crate::diagnostics::warn(
            "gpu.nvml",
            "Windows GPU readings only for driver 32.0.15.6624",
        );
        return false;
    }
    true
}

fn system_library_version() -> Option<String> {
    let mut system = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut system)) } as usize;
    if n == 0 || n >= system.len() {
        return None;
    }
    let mut path = String::from_utf16(&system[..n]).ok()?;
    path.push_str(r"\nvml.dll");
    crate::meta::version_info(&path).file_version
}

fn load_checked<T>(version: Option<&str>, load: impl FnOnce() -> Option<T>) -> Option<T> {
    if version.is_some_and(|v| v.trim() == "8.17.15.6624") {
        crate::diagnostics::warn("gpu.nvml", "skipping incompatible NVML 8.17.15.6624");
        return None;
    }
    load()
}

impl Nvml {
    pub fn load() -> Option<Self> {
        load_checked(
            system_library_version().as_deref(),
            Self::load_system_library,
        )
    }

    fn load_system_library() -> Option<Self> {
        let library = startup_phase("nvml.load-library", || unsafe {
            LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        });
        log::info!(target: "alcor_startup", "phase=nvml.library-result; status=0x{:08X}", library.as_ref().err().map_or(0, |error| error.code().0 as u32));
        let module = library.ok()?;
        unsafe {
            let init: unsafe extern "C" fn() -> Return = export(module, s!("nvmlInit_v2"))?;
            let count: unsafe extern "C" fn(*mut u32) -> Return =
                export(module, s!("nvmlDeviceGetCount_v2"))?;
            let by_index: unsafe extern "C" fn(u32, *mut Device) -> Return =
                export(module, s!("nvmlDeviceGetHandleByIndex_v2"))?;
            let pci_info: unsafe extern "C" fn(Device, *mut PciInfo) -> Return =
                export(module, s!("nvmlDeviceGetPciInfo_v3"))?;
            let power_usage = export(module, s!("nvmlDeviceGetPowerUsage"));
            let power_limit = export(module, s!("nvmlDeviceGetEnforcedPowerLimit"));
            let utilization = export(module, s!("nvmlDeviceGetUtilizationRates"));
            let fan_count = export(module, s!("nvmlDeviceGetNumFans"));
            let fan_rpm: Option<FanRpmQuery> = export(module, s!("nvmlDeviceGetFanSpeedRPM"));
            let nvapi_fan = NvApiFan::load();
            // Initialized for the rest of the process; NVML is never shut down.
            if startup_native("nvml.init", 0, 0, || init()) != SUCCESS {
                return None;
            }
            let devices = enumerate_devices(count, by_index, pci_info)?;
            let released = startup_phase("nvml.release-startup-pages", release_startup_pages);
            log::info!(target: "alcor_startup", "phase=nvml.released-pages; kib={}", released / 1024);
            (!devices.is_empty()).then_some(Self {
                count,
                by_index,
                pci_info,
                power_usage,
                power_limit,
                details: details::Queries::load(module),
                utilization,
                fan_count,
                fan_rpm,
                nvapi_fan,
                devices,
                gpu_lost: AtomicBool::new(false),
            })
        }
    }

    /// Re-enumerates NVML device handles after driver reset / TDR or eGPU change.
    pub fn refresh(&mut self) {
        self.gpu_lost.store(false, Ordering::Relaxed);
        match unsafe { enumerate_devices(self.count, self.by_index, self.pci_info) } {
            Some(devices) => self.devices = devices,
            None => self.devices.clear(),
        }
        if let Some(fan) = &mut self.nvapi_fan {
            fan.refresh();
        } else {
            self.nvapi_fan = NvApiFan::load();
        }
    }

    pub fn take_gpu_lost(&self) -> bool {
        self.gpu_lost.swap(false, Ordering::Relaxed)
    }

    /// Physical fan tachometer speed in RPM (`0` is valid for Zero-RPM mode when supported).
    pub fn fan_rpm(&self, bus: u32, device: u32, function: u32) -> Option<u32> {
        let &(_, _, _, handle) = self
            .devices
            .iter()
            .find(|&&(b, d, f, _)| (b, d, f) == (bus, device, function))?;
        if let Some(query) = self.fan_rpm {
            let mut count = 1u32;
            if let Some(num_fans) = self.fan_count {
                let mut n = 0u32;
                let status = unsafe { num_fans(handle, &mut n) };
                if status == GPU_IS_LOST {
                    self.gpu_lost.store(true, Ordering::Relaxed);
                    return None;
                }
                if status == SUCCESS && n > 0 {
                    count = n.min(8);
                }
            }
            let mut best: Option<u32> = None;
            for idx in 0..count {
                let mut info = FanSpeedInfo {
                    version: NVML_FAN_SPEED_INFO_V1,
                    fan: idx,
                    speed: 0,
                };
                let status = unsafe { query(handle, &mut info) };
                if status == GPU_IS_LOST {
                    self.gpu_lost.store(true, Ordering::Relaxed);
                    return None;
                }
                if status == SUCCESS && info.speed <= 20_000 {
                    best = Some(best.map_or(info.speed, |cur| cur.max(info.speed)));
                }
            }
            if best.is_some() {
                return best;
            }
        }
        self.nvapi_fan
            .as_ref()
            .and_then(|nvapi| nvapi.tach_rpm(bus, device))
    }

    pub(super) fn probe_once() -> Option<usize> {
        let nvml = Self::load()?;
        for &(bus, device, function, _) in &nvml.devices {
            nvml.power(bus, device, function);
            nvml.utilization(bus, device, function);
        }
        Some(nvml.devices.len())
    }

    /// Driver GPU-core activity, including CUDA workloads missing from WDDM nodes.
    /// Zero is valid; unsupported or invalid readings remain absent.
    pub fn utilization(&self, bus: u32, device: u32, function: u32) -> Option<f32> {
        let query = self.utilization?;
        let &(_, _, _, handle) = self
            .devices
            .iter()
            .find(|&&(b, d, f, _)| (b, d, f) == (bus, device, function))?;
        let mut value = Utilization::default();
        let status = startup_native(
            "nvml.utilization",
            pci_key(bus, device, function),
            0,
            || unsafe { query(handle, &mut value) },
        );
        if status == GPU_IS_LOST {
            self.gpu_lost.store(true, Ordering::Relaxed);
            return None;
        }
        (status == SUCCESS && value.gpu <= 100).then_some(value.gpu as f32)
    }

    /// Whether the board has fans of its own: without any, NVML counts none or
    /// calls the query unsupported. None when the driver does not answer.
    pub fn has_fan(&self, bus: u32, device: u32, function: u32) -> Option<bool> {
        let query = self.fan_count?;
        let &(_, _, _, handle) = self
            .devices
            .iter()
            .find(|&&(b, d, f, _)| (b, d, f) == (bus, device, function))?;
        let mut fans = 0;
        let status = startup_native(
            "nvml.fan-count",
            pci_key(bus, device, function),
            0,
            || unsafe { query(handle, &mut fans) },
        );
        match status {
            SUCCESS => Some(fans > 0),
            NOT_SUPPORTED => Some(false),
            GPU_IS_LOST => {
                self.gpu_lost.store(true, Ordering::Relaxed);
                None
            }
            _ => None,
        }
    }

    /// Board power draw and the limit the driver enforces, in watts.
    pub fn power(&self, bus: u32, device: u32, function: u32) -> (Option<f32>, Option<f32>) {
        let Some(&(_, _, _, handle)) = self
            .devices
            .iter()
            .find(|&&(b, d, f, _)| (b, d, f) == (bus, device, function))
        else {
            return (None, None);
        };
        let read = |phase: &'static str, query: Query, allow_zero: bool| {
            let mut milliwatts = 0;
            let status = startup_native(phase, pci_key(bus, device, function), 0, || unsafe {
                query(handle, &mut milliwatts)
            });
            if status == GPU_IS_LOST {
                self.gpu_lost.store(true, Ordering::Relaxed);
                return None;
            }
            (status == SUCCESS && (allow_zero || milliwatts > 0) && milliwatts <= 2_000_000)
                .then_some(milliwatts as f32 / 1000.0)
        };
        (
            self.power_usage.and_then(|q| read("nvml.power", q, true)),
            self.power_limit
                .and_then(|q| read("nvml.power-limit", q, false)),
        )
    }
}

unsafe fn enumerate_devices(
    count: DeviceCount,
    by_index: DeviceByIndex,
    pci_info: DevicePciInfo,
) -> Option<Vec<(u32, u32, u32, Device)>> {
    let mut n = 0;
    if startup_native("nvml.device-count", 0, 0, || unsafe { count(&mut n) }) != SUCCESS || n > 64 {
        return None;
    }
    Some(
        (0..n)
            .filter_map(|i| {
                let mut device = std::ptr::null_mut();
                let mut pci = PciInfo::default();
                if startup_native("nvml.device-handle", u64::from(i), 0, || unsafe {
                    by_index(i, &mut device)
                }) != SUCCESS
                    || startup_native("nvml.pci-info", u64::from(i), 0, || unsafe {
                        pci_info(device, &mut pci)
                    }) != SUCCESS
                    || pci.domain != 0
                {
                    return None;
                }
                let end = pci
                    .bus_id
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pci.bus_id.len());
                let id = std::str::from_utf8(&pci.bus_id[..end]).ok()?;
                let function = u32::from_str_radix(id.rsplit_once('.')?.1, 16)
                    .ok()
                    .filter(|v| *v < 8)?;
                Some((pci.bus, pci.device, function, device))
            })
            .collect(),
    )
}

fn release_startup_pages() -> usize {
    let process = unsafe { GetCurrentProcess() };
    let mut modules = [HMODULE::default(); 1024];
    let mut needed = 0;
    if unsafe {
        EnumProcessModules(
            process,
            modules.as_mut_ptr(),
            size_of_val(&modules) as u32,
            &mut needed,
        )
    }
    .is_err()
    {
        return 0;
    }
    let count = (needed as usize / size_of::<HMODULE>()).min(modules.len());
    let mut released = 0;
    for &module in &modules[..count] {
        let mut name = [0u16; 1024];
        let length = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
        let name = String::from_utf16_lossy(&name[..length.min(name.len())]);
        if !name.to_ascii_lowercase().ends_with("\\nvml.dll") {
            continue;
        }
        let mut info = MODULEINFO::default();
        if unsafe {
            GetModuleInformation(process, module, &mut info, size_of::<MODULEINFO>() as u32)
        }
        .is_err()
        {
            continue;
        }
        let start = info.lpBaseOfDll as usize;
        let end = start + info.SizeOfImage as usize;
        let mut at = start;
        while at < end {
            let mut region = MEMORY_BASIC_INFORMATION::default();
            if unsafe { VirtualQuery(Some(at as *const c_void), &mut region, size_of_val(&region)) }
                == 0
            {
                break;
            }
            if region.State == MEM_COMMIT
                && region.Type == MEM_IMAGE
                && (region.Protect == PAGE_READWRITE || region.Protect == PAGE_WRITECOPY)
            {
                let _ = unsafe { VirtualUnlock(region.BaseAddress, region.RegionSize) };
                released += region.RegionSize;
            }
            let next = region.BaseAddress as usize + region.RegionSize;
            if next <= at {
                break;
            }
            at = next;
        }
    }
    released
}

fn pci_key(bus: u32, device: u32, function: u32) -> u64 {
    (u64::from(bus) << 32) | (u64::from(device) << 8) | u64::from(function)
}

#[cfg(test)]
mod tests {
    use super::*;
    unsafe extern "C" fn unavailable(_: Device, _: *mut u32) -> Return {
        3
    }
    unsafe extern "C" fn sample(device: Device, out: *mut Utilization) -> Return {
        let value = device as usize;
        if value == 999 {
            return 3;
        }
        unsafe {
            (*out).gpu = value as u32;
        }
        SUCCESS
    }
    unsafe extern "C" fn fans(device: Device, out: *mut u32) -> Return {
        let value = device as usize;
        if value >= 900 {
            return (value - 900) as Return;
        }
        unsafe { *out = value as u32 };
        SUCCESS
    }
    #[test]
    fn driver_utilization_and_fans_are_optional_bounded_and_matched_by_pci_address() {
        unsafe extern "C" fn zero_count(_: *mut u32) -> Return {
            3
        }
        unsafe extern "C" fn no_device(_: u32, _: *mut Device) -> Return {
            3
        }
        unsafe extern "C" fn no_pci(_: Device, _: *mut PciInfo) -> Return {
            3
        }
        let mut nvml = Nvml {
            count: zero_count,
            by_index: no_device,
            pci_info: no_pci,
            power_usage: None,
            power_limit: Some(unavailable),
            details: Default::default(),
            utilization: Some(sample),
            fan_count: Some(fans),
            fan_rpm: None,
            nvapi_fan: None,
            devices: vec![(1, 0, 0, 100usize as Device)],
            gpu_lost: AtomicBool::new(false),
        };
        assert_eq!(nvml.utilization(1, 0, 0), Some(100.0));
        assert_eq!(nvml.utilization(2, 0, 0), None);
        nvml.devices[0].3 = std::ptr::null_mut();
        assert_eq!(nvml.utilization(1, 0, 0), Some(0.0));
        for value in [101usize, 999] {
            nvml.devices[0].3 = value as Device;
            assert_eq!(nvml.utilization(1, 0, 0), None);
        }
        nvml.utilization = None;
        assert_eq!(nvml.utilization(1, 0, 0), None);

        const UNKNOWN: Return = 999;
        for (fans, has_fan) in [
            (0, Some(false)),
            (2, Some(true)),
            (900 + NOT_SUPPORTED, Some(false)),
            (900 + UNKNOWN, None),
        ] {
            nvml.devices[0].3 = fans as usize as Device;
            assert_eq!(nvml.has_fan(1, 0, 0), has_fan);
            assert!(!nvml.take_gpu_lost());
        }
        nvml.devices[0].3 = (900 + GPU_IS_LOST) as usize as Device;
        assert_eq!(nvml.has_fan(1, 0, 0), None);
        assert!(nvml.take_gpu_lost());
        assert_eq!(nvml.has_fan(2, 0, 0), None);
        nvml.fan_count = None;
        assert_eq!(nvml.has_fan(1, 0, 0), None);
    }
}
