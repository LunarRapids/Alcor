//! Alcor 3-tier CPU topology detection, EcoQoS thread scheduling, and fullscreen/power awareness.
//! - Tier 1 (LP-E Island, e.g. Core Ultra X7 358H): soft SetThreadSelectedCpuSets to LP-E + EcoQoS + BelowNormal.
//! - Tier 2 (Hybrid E-Cores, e.g. Core Ultra 5 250K Plus): soft SetThreadSelectedCpuSets to E-cores + EcoQoS + BelowNormal.
//! - Tier 3 (Homogeneous / AMD Desktop / X3D): NEVER pin CpuSets; EcoQoS + BelowNormal only.

use std::collections::HashSet;
use std::mem::size_of;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuVendor {
    Intel,
    Amd,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulingTier {
    LpEIsland,
    ECores,
    Homogeneous,
}

#[derive(Debug, Clone)]
pub struct CpuTopology {
    pub vendor: CpuVendor,
    pub tier: SchedulingTier,
    pub logical_count: usize,
    pub preferred_cpu_set_ids: Vec<u32>,
}

static TOPOLOGY: OnceLock<CpuTopology> = OnceLock::new();
static DISPLAY_ON: AtomicBool = AtomicBool::new(true);
/// True physical OS AC/DC line state from `GetSystemPowerStatus` / `GUID_ACDC_POWER_SOURCE`.
static PHYSICAL_ON_AC_POWER: AtomicBool = AtomicBool::new(true);
/// Whether the machine reports a system battery (`BatteryFlag` neither 128 nor 255).
static HAS_SYSTEM_BATTERY: AtomicBool = AtomicBool::new(false);
/// Effective power policy mode: 0 = Auto (follow physical AC/DC), 1 = AlwaysAc, 2 = AlwaysDc.
static POWER_POLICY_MODE: AtomicU8 = AtomicU8::new(0);
/// Fine-grained DC battery-saving switches (effective only when `!is_on_ac_power()`).
static DC_HW_POWER_SAVE: AtomicBool = AtomicBool::new(true);
static DC_SLEEP_FPS_MONITOR: AtomicBool = AtomicBool::new(true);
static DC_BALANCED_ANIMATIONS: AtomicBool = AtomicBool::new(true);
static GAMEBAR_ACTIVE: AtomicBool = AtomicBool::new(false);
static TASKBAR_MONITOR_ACTIVE: AtomicBool = AtomicBool::new(false);
static BACKGROUND_TELEMETRY_FLAGS: AtomicU8 = AtomicU8::new(0);
static MAIN_WINDOW_VISIBLE: AtomicBool = AtomicBool::new(false);
static FLYOUT_OPEN: AtomicBool = AtomicBool::new(false);
static MONITOR_HW_MASK: AtomicU8 = AtomicU8::new(HW_ALL);
static TRAY_LIVE_READINGS: AtomicBool = AtomicBool::new(true);

/// Bitflags for background telemetry consumers that still require sampling
/// while the main window is hidden in the tray.
pub const BG_FAULT_TRACE: u8 = 1 << 0;
pub const BG_STUTTER_TRACE: u8 = 1 << 1;
pub const BG_TELEMETRY_SHM: u8 = 1 << 2;
pub const BG_DRAIN_ALERT: u8 = 1 << 3;
pub const BG_HW_ALERT: u8 = 1 << 4;

pub const POWER_POLICY_AUTO: u8 = 0;
pub const POWER_POLICY_ALWAYS_AC: u8 = 1;
pub const POWER_POLICY_ALWAYS_DC: u8 = 2;

/// Bitflags describing which hardware telemetry subsystems are needed when the
/// main window is hidden in the tray. Unneeded subsystems are skipped to reduce
/// kernel transitions, IOCTLs, NVML/D3DKMT wakeups, and privileged-service IPC.
pub const HW_CPU_COUNTERS: u8 = 1 << 0;
pub const HW_KERNEL_SENSORS: u8 = 1 << 1;
pub const HW_DISKS: u8 = 1 << 2;
pub const HW_NICS: u8 = 1 << 3;
pub const HW_GPUS: u8 = 1 << 4;
pub const HW_BATTERIES: u8 = 1 << 5;
pub const HW_NPUS: u8 = 1 << 6;
pub const HW_ALL: u8 = 0x7F;

pub fn set_monitor_hardware_mask(mask: u8) {
    MONITOR_HW_MASK.store(mask & HW_ALL, Ordering::Release);
}

pub fn monitor_hardware_mask() -> u8 {
    MONITOR_HW_MASK.load(Ordering::Acquire)
}

pub fn set_tray_live_readings(live: bool) {
    TRAY_LIVE_READINGS.store(live, Ordering::Release);
}

pub fn tray_live_readings() -> bool {
    TRAY_LIVE_READINGS.load(Ordering::Acquire)
}

pub fn set_flyout_open(open: bool) {
    FLYOUT_OPEN.store(open, Ordering::Release);
}

pub fn is_flyout_open() -> bool {
    FLYOUT_OPEN.load(Ordering::Acquire)
}

pub fn set_main_window_visible(visible: bool) {
    MAIN_WINDOW_VISIBLE.store(visible, Ordering::Release);
}

pub fn is_main_window_visible() -> bool {
    MAIN_WINDOW_VISIBLE.load(Ordering::Acquire)
}

pub fn set_display_on(on: bool) {
    DISPLAY_ON.store(on, Ordering::Release);
}

pub fn is_display_on() -> bool {
    DISPLAY_ON.load(Ordering::Acquire)
}

/// Updates the physical OS AC/DC line status (does not override `PowerPolicyMode`).
pub fn set_on_ac_power(ac: bool) {
    PHYSICAL_ON_AC_POWER.store(ac, Ordering::Release);
}

/// True physical OS AC/DC line state regardless of user override.
pub fn is_physical_ac_power() -> bool {
    PHYSICAL_ON_AC_POWER.load(Ordering::Acquire)
}

/// Whether this machine has a system battery (laptop / UPS vs desktop).
pub fn has_system_battery() -> bool {
    HAS_SYSTEM_BATTERY.load(Ordering::Acquire)
}

pub fn set_has_system_battery(has: bool) {
    HAS_SYSTEM_BATTERY.store(has, Ordering::Release);
}

pub fn set_power_policy_mode(mode: u8) {
    POWER_POLICY_MODE.store(mode.min(POWER_POLICY_ALWAYS_DC), Ordering::Release);
}

pub fn power_policy_mode() -> u8 {
    POWER_POLICY_MODE.load(Ordering::Acquire)
}

pub fn set_dc_policy_flags(
    hw_power_save: bool,
    sleep_fps_monitor: bool,
    balanced_animations: bool,
) {
    DC_HW_POWER_SAVE.store(hw_power_save, Ordering::Release);
    DC_SLEEP_FPS_MONITOR.store(sleep_fps_monitor, Ordering::Release);
    DC_BALANCED_ANIMATIONS.store(balanced_animations, Ordering::Release);
}

/// Effective power state respecting `PowerPolicyMode`:
/// - `AlwaysAc` -> always `true` (full-power AC policy)
/// - `AlwaysDc` -> always `false` (battery-saving DC policy)
/// - `Auto` -> physical OS AC/DC state (`true` on AC or desktop without battery)
pub fn is_on_ac_power() -> bool {
    match POWER_POLICY_MODE.load(Ordering::Acquire) {
        POWER_POLICY_ALWAYS_AC => true,
        POWER_POLICY_ALWAYS_DC => false,
        _ => PHYSICAL_ON_AC_POWER.load(Ordering::Acquire),
    }
}

/// True when battery hardware-collection throttling & sleeping-dGPU protection should apply.
pub fn dc_hardware_power_save_active() -> bool {
    !is_on_ac_power() && DC_HW_POWER_SAVE.load(Ordering::Acquire)
}

/// True when battery FPS-monitor sleep (pausing idle ETW & managed RTSS) should apply.
pub fn dc_sleep_fps_monitor_active() -> bool {
    !is_on_ac_power() && DC_SLEEP_FPS_MONITOR.load(Ordering::Acquire)
}

/// True when battery animation downshift (120->60 FPS curves, 125->60 Hz popups) should apply.
pub fn dc_balanced_animations_active() -> bool {
    !is_on_ac_power() && DC_BALANCED_ANIMATIONS.load(Ordering::Acquire)
}

pub fn set_gamebar_active(active: bool) {
    GAMEBAR_ACTIVE.store(active, Ordering::Release);
}

pub fn is_gamebar_active() -> bool {
    GAMEBAR_ACTIVE.load(Ordering::Acquire)
}

pub fn set_taskbar_monitor_active(active: bool) {
    TASKBAR_MONITOR_ACTIVE.store(active, Ordering::Release);
}

pub fn is_taskbar_monitor_active() -> bool {
    TASKBAR_MONITOR_ACTIVE.load(Ordering::Acquire)
}

pub fn set_background_telemetry_flags(flags: u8) {
    BACKGROUND_TELEMETRY_FLAGS.store(flags, Ordering::Release);
}

pub fn background_telemetry_flags() -> u8 {
    BACKGROUND_TELEMETRY_FLAGS.load(Ordering::Acquire)
}

pub fn topology() -> &'static CpuTopology {
    TOPOLOGY.get_or_init(detect_topology_inner)
}

pub fn detect_cpu_vendor() -> CpuVendor {
    #[cfg(target_arch = "x86_64")]
    {
        let res = std::arch::x86_64::__cpuid(0);
        let mut vendor = [0u8; 12];
        vendor[0..4].copy_from_slice(&res.ebx.to_le_bytes());
        vendor[4..8].copy_from_slice(&res.edx.to_le_bytes());
        vendor[8..12].copy_from_slice(&res.ecx.to_le_bytes());
        match &vendor {
            b"GenuineIntel" => CpuVendor::Intel,
            b"AuthenticAMD" => CpuVendor::Amd,
            _ => CpuVendor::Other,
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        CpuVendor::Other
    }
}

#[cfg(windows)]
fn detect_topology_inner() -> CpuTopology {
    use windows::Win32::System::SystemInformation::{
        CpuSetInformation, GetLogicalProcessorInformationEx, GetSystemCpuSetInformation,
        RelationAll, RelationCache, RelationProcessorCore, SYSTEM_CPU_SET_INFORMATION,
        SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };

    struct CoreInfo {
        efficiency_class: u8,
        group: u16,
        mask: usize,
    }
    struct L3Domain {
        group: u16,
        mask: usize,
    }

    let vendor = detect_cpu_vendor();
    let mut cores = Vec::new();
    let mut l3_domains = Vec::new();

    unsafe {
        let mut len: u32 = 0;
        let _ = GetLogicalProcessorInformationEx(RelationAll, None, &mut len);
        if len > 0 {
            let mut buf = vec![0u64; (len as usize).div_ceil(std::mem::size_of::<u64>())];
            if GetLogicalProcessorInformationEx(
                RelationAll,
                Some(
                    buf.as_mut_ptr()
                        .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>(),
                ),
                &mut len,
            )
            .is_ok()
            {
                let total_len = (len as usize).min(buf.len() * std::mem::size_of::<u64>());
                let header_size = std::mem::size_of::<
                    windows::Win32::System::SystemInformation::LOGICAL_PROCESSOR_RELATIONSHIP,
                >() + std::mem::size_of::<u32>();
                let mut offset = 0usize;
                while offset + header_size <= total_len {
                    let base_ptr = buf.as_ptr().cast::<u8>().add(offset);
                    let rec_ptr = base_ptr.cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
                    let relationship = std::ptr::addr_of!((*rec_ptr).Relationship).read();
                    let rec_size = std::ptr::addr_of!((*rec_ptr).Size).read() as usize;
                    if rec_size < header_size || rec_size > total_len - offset {
                        break;
                    }
                    let rec_end = base_ptr as usize + rec_size;
                    let masks_in_record = |start: *const windows::Win32::System::SystemInformation::GROUP_AFFINITY,
                                           groups: u16,
                                           min_groups: u16| {
                        let room = rec_end.saturating_sub(start as usize)
                            / std::mem::size_of::<
                                windows::Win32::System::SystemInformation::GROUP_AFFINITY,
                            >();
                        std::slice::from_raw_parts(
                            start,
                            usize::from(groups.max(min_groups)).min(room),
                        )
                    };
                    if relationship == RelationProcessorCore {
                        let proc_ptr = std::ptr::addr_of!((*rec_ptr).Anonymous.Processor);
                        if (proc_ptr as usize)
                            + std::mem::size_of::<
                                windows::Win32::System::SystemInformation::PROCESSOR_RELATIONSHIP,
                            >()
                            <= rec_end
                        {
                            let proc = &*proc_ptr;
                            let masks_ptr = std::ptr::addr_of!((*proc_ptr).GroupMask).cast();
                            for gm in masks_in_record(masks_ptr, proc.GroupCount, 1) {
                                cores.push(CoreInfo {
                                    efficiency_class: proc.EfficiencyClass,
                                    group: gm.Group,
                                    mask: gm.Mask,
                                });
                            }
                        }
                    } else if relationship == RelationCache {
                        let cache_ptr = std::ptr::addr_of!((*rec_ptr).Anonymous.Cache);
                        if (cache_ptr as usize)
                            + std::mem::size_of::<
                                windows::Win32::System::SystemInformation::CACHE_RELATIONSHIP,
                            >()
                            <= rec_end
                        {
                            let cache = &*cache_ptr;
                            if cache.Level == 3 {
                                let masks_ptr =
                                    std::ptr::addr_of!((*cache_ptr).Anonymous.GroupMasks).cast();
                                for gm in masks_in_record(masks_ptr, cache.GroupCount, 1) {
                                    l3_domains.push(L3Domain {
                                        group: gm.Group,
                                        mask: gm.Mask,
                                    });
                                }
                            }
                        }
                    }
                    offset += rec_size;
                }
            }
        }
    }

    let max_eff = cores.iter().map(|c| c.efficiency_class).max().unwrap_or(0);
    let min_eff = cores.iter().map(|c| c.efficiency_class).min().unwrap_or(0);

    let mut higher_l3_masks: Vec<(u16, usize)> = Vec::new();
    for l3 in &l3_domains {
        let has_higher = cores.iter().any(|c| {
            c.efficiency_class > min_eff && c.group == l3.group && (c.mask & l3.mask) != 0
        });
        if has_higher {
            higher_l3_masks.push((l3.group, l3.mask));
        }
    }

    let mut lp_e_lp = HashSet::<(u16, u8)>::new();
    let mut e_lp = HashSet::<(u16, u8)>::new();

    if max_eff > min_eff {
        for c in &cores {
            if c.efficiency_class < max_eff {
                let shares_higher_l3 = higher_l3_masks
                    .iter()
                    .any(|&(g, m)| g == c.group && (c.mask & m) != 0);
                for bit in 0..(size_of::<usize>() * 8) {
                    if (c.mask & (1usize << bit)) != 0 {
                        if c.efficiency_class == min_eff && !shares_higher_l3 {
                            lp_e_lp.insert((c.group, bit as u8));
                        }
                        e_lp.insert((c.group, bit as u8));
                    }
                }
            }
        }
    }

    let (tier, target_lps) = if max_eff == min_eff {
        (SchedulingTier::Homogeneous, HashSet::new())
    } else if !lp_e_lp.is_empty() {
        (SchedulingTier::LpEIsland, lp_e_lp)
    } else if !e_lp.is_empty() {
        (SchedulingTier::ECores, e_lp)
    } else {
        (SchedulingTier::Homogeneous, HashSet::new())
    };

    let mut logical_count = 0usize;
    let mut preferred_cpu_set_ids = Vec::new();

    unsafe {
        let mut req_len: u32 = 0;
        let _ = GetSystemCpuSetInformation(None, 0, &mut req_len, None, Some(0));
        if req_len > 0 {
            // Allocate u64-aligned storage so SYSTEM_CPU_SET_INFORMATION (8-byte aligned) is never UB.
            let words = (req_len as usize).div_ceil(size_of::<u64>());
            let mut buf = vec![0u64; words];
            let cap_bytes = buf.len() * size_of::<u64>();
            if GetSystemCpuSetInformation(
                Some(buf.as_mut_ptr().cast::<SYSTEM_CPU_SET_INFORMATION>()),
                cap_bytes as u32,
                &mut req_len,
                None,
                Some(0),
            )
            .as_bool()
            {
                let limit = (req_len as usize).min(cap_bytes);
                let base = buf.as_ptr().cast::<u8>();
                let min_size = size_of::<SYSTEM_CPU_SET_INFORMATION>();
                let mut offset = 0usize;
                while offset + min_size <= limit {
                    let item = std::ptr::read_unaligned(
                        base.add(offset).cast::<SYSTEM_CPU_SET_INFORMATION>(),
                    );
                    let rec_size = item.Size as usize;
                    if rec_size < min_size || rec_size > limit - offset {
                        break;
                    }
                    if item.Type == CpuSetInformation {
                        let cs = item.Anonymous.CpuSet;
                        logical_count += 1;
                        if target_lps.contains(&(cs.Group, cs.LogicalProcessorIndex)) {
                            preferred_cpu_set_ids.push(cs.Id);
                        }
                    }
                    offset += rec_size;
                }
            }
        }
    }

    if logical_count == 0 {
        logical_count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
    }

    CpuTopology {
        vendor,
        tier,
        logical_count,
        preferred_cpu_set_ids,
    }
}

#[cfg(not(windows))]
fn detect_topology_inner() -> CpuTopology {
    CpuTopology {
        vendor: CpuVendor::Other,
        tier: SchedulingTier::Homogeneous,
        logical_count: 1,
        preferred_cpu_set_ids: Vec::new(),
    }
}

/// Applies Alcor's 3-tier background scheduling policy to the current thread.
#[cfg(windows)]
pub fn apply_background_eco_qos() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, SetThreadPriority, SetThreadSelectedCpuSets,
        THREAD_POWER_THROTTLING_CURRENT_VERSION, THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_BELOW_NORMAL, ThreadPowerThrottling,
    };

    let topo = topology();
    unsafe {
        let thread = GetCurrentThread();
        let _ = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);

        let state = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        };
        let _ = SetThreadInformation(
            thread,
            ThreadPowerThrottling,
            (&state as *const THREAD_POWER_THROTTLING_STATE).cast(),
            size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        );

        match topo.tier {
            SchedulingTier::LpEIsland | SchedulingTier::ECores => {
                if !topo.preferred_cpu_set_ids.is_empty() {
                    let _ = SetThreadSelectedCpuSets(thread, &topo.preferred_cpu_set_ids);
                }
            }
            SchedulingTier::Homogeneous => {
                // Strictly never pin CpuSets on homogeneous CPUs.
            }
        }
    }
}

#[cfg(not(windows))]
pub fn apply_background_eco_qos() {}

/// Configures Windows 11 process-level timer coalescing (`IGNORE_TIMER_RESOLUTION`)
/// so hidden/idle states never hold the global system timer tick at 1 ms, preserving
/// deep CPU C-states (C8/C10) without slowing down foreground UI or popup animations.
#[cfg(windows)]
pub fn apply_process_low_power_policy() {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
        ProcessPowerThrottling, SetProcessInformation,
    };

    unsafe {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        };
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

#[cfg(not(windows))]
pub fn apply_process_low_power_policy() {}

/// Checks if a fullscreen game or presentation app currently covers the screen.
/// Explicitly excludes Windows shell desktop/taskbar classes (`WorkerW`, `Progman`,
/// `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`) so clicking the desktop wallpaper on Windows 11
/// never falsely activates fullscreen suppression.
///
/// Results are cached lock-free for 250 ms so high-frequency callers (marquee, taskbar,
/// media widget, sampler) avoid repeated `SHQueryUserNotificationState` shell RPCs.
#[cfg(windows)]
pub fn is_fullscreen_active() -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::System::SystemInformation::GetTickCount64;
    use windows::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
        IsWindowVisible, IsZoomed, WS_CAPTION, WS_THICKFRAME,
    };

    // Packed `(tick_ms << 1) | result_bit`.
    static CACHE: AtomicU64 = AtomicU64::new(0);
    let now_ms = unsafe { GetTickCount64() };
    let cached = CACHE.load(Ordering::Relaxed);
    if cached != 0 {
        let cached_ms = cached >> 1;
        if now_ms.saturating_sub(cached_ms) < 250 {
            return (cached & 1) != 0;
        }
    }

    #[inline]
    fn eq_ascii(slice: &[u16], ascii: &[u8]) -> bool {
        slice.len() == ascii.len()
            && slice
                .iter()
                .zip(ascii.iter())
                .all(|(&w, &b)| w == u16::from(b))
    }

    let result = unsafe {
        let fg = GetForegroundWindow();
        let is_shell_desktop = if !fg.0.is_null() {
            let mut cls = [0u16; 64];
            let len = GetClassNameW(fg, &mut cls) as usize;
            let name = &cls[..len];
            eq_ascii(name, b"WorkerW")
                || eq_ascii(name, b"Progman")
                || eq_ascii(name, b"Shell_TrayWnd")
                || eq_ascii(name, b"Shell_SecondaryTrayWnd")
        } else {
            false
        };
        if is_shell_desktop {
            false
        } else if let Ok(state) = SHQueryUserNotificationState()
            && (state == QUNS_RUNNING_D3D_FULL_SCREEN
                || state == QUNS_PRESENTATION_MODE
                || state == QUNS_BUSY)
        {
            true
        } else if fg.0.is_null() || !IsWindowVisible(fg).as_bool() {
            false
        } else {
            let style = GetWindowLongW(fg, GWL_STYLE) as u32;
            let is_normal_maximized = IsZoomed(fg).as_bool()
                && (style & WS_CAPTION.0) == WS_CAPTION.0
                && (style & WS_THICKFRAME.0) != 0;
            let mut win_rect = RECT::default();
            if is_normal_maximized || GetWindowRect(fg, &mut win_rect).is_err() {
                false
            } else {
                let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                    let mr = mi.rcMonitor;
                    win_rect.left <= mr.left
                        && win_rect.top <= mr.top
                        && win_rect.right >= mr.right
                        && win_rect.bottom >= mr.bottom
                } else {
                    false
                }
            }
        }
    };

    CACHE.store((now_ms << 1) | u64::from(result), Ordering::Relaxed);
    result
}

static SESSION_LOCKED: AtomicBool = AtomicBool::new(false);

/// Updates whether the Windows desktop session is currently locked (`Win+L` / `WTS_SESSION_LOCK`).
pub fn set_session_locked(locked: bool) {
    SESSION_LOCKED.store(locked, Ordering::Release);
}

/// Returns `true` when the Windows interactive session is locked (`Win+L`).
pub fn is_session_locked() -> bool {
    SESSION_LOCKED.load(Ordering::Acquire)
}

/// Returns `true` only when a fullscreen application is actively covering `target_hmon`.
/// Directly verifies that the foreground window covers `target_hmon`'s monitor rect so a
/// fullscreen app on Monitor 1 never freezes Taskbar Monitor / Media Widget on Monitor 2.
#[cfg(windows)]
pub fn is_fullscreen_on_monitor(target_hmon: isize) -> bool {
    if target_hmon == 0 || !is_fullscreen_active() {
        return false;
    }
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
        IsWindowVisible, IsZoomed, WS_CAPTION, WS_THICKFRAME,
    };
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || !IsWindowVisible(fg).as_bool() {
            return false;
        }
        let fg_mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if fg_mon.0 as isize != target_hmon {
            return false;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, &mut cls) as usize;
        if n > 0 {
            let matches_ascii =
                |s: &[u8]| n == s.len() && cls[..n].iter().zip(s).all(|(&a, &b)| a == u16::from(b));
            if matches_ascii(b"Progman")
                || matches_ascii(b"WorkerW")
                || matches_ascii(b"Shell_TrayWnd")
                || matches_ascii(b"Shell_SecondaryTrayWnd")
            {
                return false;
            }
        }
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        let is_normal_maximized = IsZoomed(fg).as_bool()
            && (style & WS_CAPTION.0) == WS_CAPTION.0
            && (style & WS_THICKFRAME.0) != 0;
        if is_normal_maximized {
            return false;
        }
        let mut win_rect = RECT::default();
        if GetWindowRect(fg, &mut win_rect).is_err() {
            return false;
        }
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(fg_mon, &mut mi).as_bool() {
            return false;
        }
        let mr = mi.rcMonitor;
        win_rect.left <= mr.left
            && win_rect.top <= mr.top
            && win_rect.right >= mr.right
            && win_rect.bottom >= mr.bottom
    }
}

#[cfg(not(windows))]
pub fn is_fullscreen_on_monitor(_target_hmon: isize) -> bool {
    false
}

/// Checks live AC/DC status and system battery presence via `GetSystemPowerStatus` (zero polling cost).
#[cfg(windows)]
pub fn refresh_ac_power_status() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut sps = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut sps) }.is_ok() {
        // BatteryFlag 128 = No system battery, 255 = Unknown status
        let has_battery = (sps.BatteryFlag & 128) == 0 && sps.BatteryFlag != 255;
        set_has_system_battery(has_battery);
        let on_ac = !has_battery || sps.ACLineStatus != 0;
        set_on_ac_power(on_ac);
        return is_on_ac_power();
    }
    is_on_ac_power()
}

#[cfg(test)]
mod power_policy_tests {
    use super::*;

    #[test]
    fn power_policy_mode_overrides_physical_ac_and_gates_dc_flags() {
        // Save/restore global atomics around test assertions.
        let prev_ac = is_physical_ac_power();
        let prev_mode = power_policy_mode();

        set_dc_policy_flags(true, true, true);
        set_on_ac_power(true);

        set_power_policy_mode(POWER_POLICY_AUTO);
        assert!(is_on_ac_power());
        assert!(!dc_hardware_power_save_active());
        assert!(!dc_sleep_fps_monitor_active());
        assert!(!dc_balanced_animations_active());

        // Forcing AlwaysDc activates all enabled DC sub-policies even on AC.
        set_power_policy_mode(POWER_POLICY_ALWAYS_DC);
        assert!(!is_on_ac_power());
        assert!(dc_hardware_power_save_active());
        assert!(dc_sleep_fps_monitor_active());
        assert!(dc_balanced_animations_active());

        // Individual DC sub-flags still gate independently.
        set_dc_policy_flags(false, true, false);
        assert!(!dc_hardware_power_save_active());
        assert!(dc_sleep_fps_monitor_active());
        assert!(!dc_balanced_animations_active());

        // Forcing AlwaysAc stays full-power even on physical DC battery.
        set_on_ac_power(false);
        set_power_policy_mode(POWER_POLICY_ALWAYS_AC);
        assert!(is_on_ac_power());
        assert!(!dc_sleep_fps_monitor_active());

        // Restore defaults.
        set_dc_policy_flags(true, true, true);
        set_on_ac_power(prev_ac);
        set_power_policy_mode(prev_mode);
    }
}
