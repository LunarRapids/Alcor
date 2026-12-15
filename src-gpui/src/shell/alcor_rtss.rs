//! Pure RTSS (`RTSSSharedMemoryV2`) FPS/Frametime shared-memory reader and optional
//! on-demand lifecycle manager (Alcor keeps 100% of the UI; never pushes RTSS OSD).

use alcor_app::settings::AlcorRtssSettings;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const RTSS_SIGNATURE: u32 = 0x5254_5353; // 'RTSS'
const RTSS_STALE_MS: u32 = 2500;
const FRAMETIME_RING_CAP: usize = 600;

/// Connection & power-gating status reported to the Components UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtssStatus {
    Connected { managed_by_alcor: bool },
    NotRunning { exe_found: bool },
    NotInstalled,
    PausedByPower,
    UacCancelled,
}

impl RtssStatus {
    pub fn is_connected(self) -> bool {
        matches!(self, Self::Connected { .. })
    }
}

/// Live RTSS telemetry sample for the active 3D application.
#[derive(Debug, Clone, Default)]
pub struct RtssSample {
    pub pid: u32,
    pub fps: f32,
    pub low_1_fps: f32,
    pub low_01_fps: f32,
    pub avg_fps: f32,
    pub frametime_ms: f32,
    pub api: &'static str,
}

/// Raw parsed entry from one `RTSS_SHARED_MEMORY_APP_ENTRY` slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawRtssAppEntry {
    pub pid: u32,
    pub flags: u32,
    pub time0: u32,
    pub time1: u32,
    pub frames: u32,
    pub frame_time_us: u32,
}

impl RawRtssAppEntry {
    pub fn api_name(self) -> &'static str {
        match self.flags & 0xFFFF {
            0x0001 => "OpenGL",
            0x0002 => "DDraw",
            0x0003 => "D3D8",
            0x0004 | 0x0005 => "D3D9",
            0x0006 => "D3D10",
            0x0007 => "D3D11",
            0x0008 | 0x0009 => "D3D12",
            0x000A => "Vulkan",
            _ => "3D",
        }
    }

    pub fn live_fps(self) -> Option<f32> {
        let dt_ms = self.time1.wrapping_sub(self.time0);
        if dt_ms > 0 && dt_ms < 10_000 && self.frames > 0 {
            let fps = (self.frames as f32) * 1000.0 / (dt_ms as f32);
            if fps.is_finite() && (0.5..=10_000.0).contains(&fps) {
                return Some(fps);
            }
        }
        if self.frame_time_us >= 100 && self.frame_time_us <= 2_000_000 {
            let fps = 1_000_000.0 / (self.frame_time_us as f32);
            if fps.is_finite() && (0.5..=10_000.0).contains(&fps) {
                return Some(fps);
            }
        }
        None
    }

    pub fn frametime_ms(self) -> Option<f32> {
        if self.frame_time_us >= 100 && self.frame_time_us <= 2_000_000 {
            return Some(self.frame_time_us as f32 / 1000.0);
        }
        self.live_fps().map(|fps| 1000.0 / fps)
    }
}

/// Parses a `RTSSSharedMemoryV2` byte buffer safely with bounds checking, returning
/// all non-stale active 3D entries (`GetTickCount() - time1 <= RTSS_STALE_MS`).
pub fn parse_rtss_shared_memory(buf: &[u8], now_tick_ms: u32) -> Option<Vec<RawRtssAppEntry>> {
    if buf.len() < 36 {
        return None;
    }
    let read_u32 = |off: usize| -> Option<u32> {
        let slice: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(slice))
    };
    let sig = read_u32(0)?;
    if sig != RTSS_SIGNATURE {
        return None;
    }
    let version = read_u32(4)?;
    if (version >> 16) < 2 {
        return None;
    }
    let entry_size = read_u32(8)? as usize;
    let arr_offset = read_u32(12)? as usize;
    let arr_count = (read_u32(16)? as usize).min(256);
    if entry_size < 284 {
        return None;
    }

    let mut out = Vec::new();
    for i in 0..arr_count {
        let base = arr_offset.checked_add(i.checked_mul(entry_size)?)?;
        if base.checked_add(284)? > buf.len() {
            break;
        }
        let pid = read_u32(base)?;
        if pid == 0 {
            continue;
        }
        let flags = read_u32(base + 264)?;
        let time0 = read_u32(base + 268)?;
        let time1 = read_u32(base + 272)?;
        let frames = read_u32(base + 276)?;
        let frame_time_us = read_u32(base + 280)?;
        // Signed delta prevents unsigned underflow when RTSS advances `time1`
        // a few milliseconds after our `GetTickCount()` call.
        let age_ms = now_tick_ms.wrapping_sub(time1) as i32;
        if time1 == 0 || age_ms > RTSS_STALE_MS as i32 || age_ms < -5_000 {
            continue;
        }
        out.push(RawRtssAppEntry {
            pid,
            flags,
            time0,
            time1,
            frames,
            frame_time_us,
        });
    }
    Some(out)
}

#[derive(Default)]
struct RollingStats {
    pid: u32,
    frametimes_ms: VecDeque<f32>,
    session_sum_ms: f64,
    session_count: u64,
}

impl RollingStats {
    fn reset_for(&mut self, pid: u32) {
        self.pid = pid;
        self.frametimes_ms.clear();
        self.session_sum_ms = 0.0;
        self.session_count = 0;
    }

    fn push(&mut self, entry: RawRtssAppEntry) -> Option<RtssSample> {
        let fps = entry.live_fps()?;
        let ft_ms = entry.frametime_ms()?;
        if self.pid != entry.pid {
            self.reset_for(entry.pid);
        }
        if self.frametimes_ms.len() >= FRAMETIME_RING_CAP {
            self.frametimes_ms.pop_front();
        }
        self.frametimes_ms.push_back(ft_ms);
        self.session_sum_ms += f64::from(ft_ms);
        self.session_count = self.session_count.saturating_add(1);

        let mut sorted: Vec<f32> = self.frametimes_ms.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let n = sorted.len();
        let p99_ms = sorted[((n as f32 * 0.99).ceil() as usize).clamp(1, n) - 1];
        let p999_ms = sorted[((n as f32 * 0.999).ceil() as usize).clamp(1, n) - 1];
        let low_1_fps = if p99_ms > 0.01 {
            (1000.0 / p99_ms).min(fps)
        } else {
            fps
        };
        let low_01_fps = if p999_ms > 0.01 {
            (1000.0 / p999_ms).min(low_1_fps)
        } else {
            low_1_fps
        };
        let avg_fps = if self.session_count > 0 && self.session_sum_ms > 0.01 {
            ((self.session_count as f64) * 1000.0 / self.session_sum_ms) as f32
        } else {
            fps
        };

        Some(RtssSample {
            pid: entry.pid,
            fps,
            low_1_fps,
            low_01_fps,
            avg_fps,
            frametime_ms: ft_ms,
            api: entry.api_name(),
        })
    }
}

struct ManagerState {
    managed_by_alcor: bool,
    uac_cancelled: bool,
    last_launch_attempt: Option<Instant>,
    stats: RollingStats,
    last_sample: Option<RtssSample>,
    last_sample_at: Option<Instant>,
}

impl Default for ManagerState {
    fn default() -> Self {
        Self {
            managed_by_alcor: false,
            uac_cancelled: false,
            last_launch_attempt: None,
            stats: RollingStats::default(),
            last_sample: None,
            last_sample_at: None,
        }
    }
}

static STATE: Mutex<Option<ManagerState>> = Mutex::new(None);
static CONNECTED_LIVE: AtomicBool = AtomicBool::new(false);
/// Short 500 ms cache for header-only liveness probes used by UI repaints so
/// rendering Settings/Components never maps shared memory repeatedly per frame.
static LAST_ALIVE_PROBE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

fn record_alive_probe(alive: bool) {
    if let Ok(mut g) = LAST_ALIVE_PROBE.lock() {
        *g = Some((Instant::now(), alive));
    }
}

fn with_state<R>(f: impl FnOnce(&mut ManagerState) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(ManagerState::default);
    f(st)
}

/// Fast atomic check for whether RTSS is currently connected and serving live data.
pub fn is_connected_fast() -> bool {
    CONNECTED_LIVE.load(Ordering::Acquire)
}

/// Clears a previous UAC cancellation flag (e.g. when user edits RTSS path or re-toggles RTSS).
pub fn reset_uac_cancelled() {
    with_state(|st| {
        st.uac_cancelled = false;
        st.last_launch_attempt = None;
    });
}

/// Auto-detects `RTSS.exe` from custom path, Windows Registry, or standard install directories.
pub fn detect_rtss_exe(custom_path: &str) -> Option<PathBuf> {
    let trimmed = custom_path.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_file() {
            return Some(p);
        }
        let nested = p.join("RTSS.exe");
        if nested.is_file() {
            return Some(nested);
        }
    }
    #[cfg(windows)]
    {
        if let Some(reg_path) = query_rtss_registry_path() {
            if reg_path.is_file() {
                return Some(reg_path);
            }
        }
    }
    for candidate in [
        r"C:\Program Files (x86)\RivaTuner Statistics Server\RTSS.exe",
        r"C:\Program Files\RivaTuner Statistics Server\RTSS.exe",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(windows)]
fn query_rtss_registry_path() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, REG_SZ, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    use windows::core::PCWSTR;

    let subkeys = [
        (r"SOFTWARE\Unwinder\RTSS", "InstallPath"),
        (
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\RTSS",
            "InstallLocation",
        ),
        (
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\RTSS",
            "DisplayIcon",
        ),
    ];
    for (subkey, value_name) in subkeys {
        let mut hkey = HKEY::default();
        let sub_w: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
        let ok = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(sub_w.as_ptr()),
                Some(0),
                KEY_READ | KEY_WOW64_32KEY,
                &mut hkey,
            )
            .is_ok()
        };
        if !ok {
            continue;
        }
        let val_w: Vec<u16> = value_name.encode_utf16().chain(Some(0)).collect();
        let mut reg_type = REG_SZ;
        let mut buf = vec![0u16; 520];
        let mut bytes = (buf.len() * 2) as u32;
        let qok = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(val_w.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
            .is_ok()
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if qok && bytes >= 2 {
            let chars = (bytes as usize / 2).min(buf.len());
            let raw = String::from_utf16_lossy(&buf[..chars]);
            let cleaned = raw
                .trim_matches('\0')
                .trim()
                .trim_matches('"')
                .split(',')
                .next()
                .unwrap_or("")
                .trim();
            if cleaned.is_empty() {
                continue;
            }
            let p = PathBuf::from(cleaned);
            if p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("RTSS.exe"))
            {
                return Some(p);
            }
            let candidate = p.join("RTSS.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Opens `RTSSSharedMemoryV2` read-only and returns `(is_alive, active_entries)`.
#[cfg(windows)]
fn read_shared_memory_live() -> (bool, Vec<RawRtssAppEntry>) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
        VirtualQuery,
    };
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::core::w;

    unsafe {
        let Ok(handle) = OpenFileMappingW(FILE_MAP_READ.0, false, w!("RTSSSharedMemoryV2")) else {
            return (false, Vec::new());
        };
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            let _ = CloseHandle(handle);
            return (false, Vec::new());
        }
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        let region_size = if VirtualQuery(
            Some(view.Value),
            &mut mbi,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        ) != 0
        {
            mbi.RegionSize
        } else {
            0
        };
        let result = if region_size >= 36 {
            let slice = std::slice::from_raw_parts(view.Value as *const u8, region_size);
            let now_tick = GetTickCount();
            match parse_rtss_shared_memory(slice, now_tick) {
                Some(entries) => (true, entries),
                None => (false, Vec::new()),
            }
        } else {
            (false, Vec::new())
        };
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(handle);
        result
    }
}

/// Lightweight 36-byte header-only liveness check for `RTSSSharedMemoryV2`
/// (avoids mapping the full multi-MB view or scanning 256 slots on UI repaints).
#[cfg(windows)]
fn read_shared_memory_header_alive() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
    };
    use windows::core::w;

    unsafe {
        let Ok(handle) = OpenFileMappingW(FILE_MAP_READ.0, false, w!("RTSSSharedMemoryV2")) else {
            return false;
        };
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 36);
        let alive = if !view.Value.is_null() {
            let hdr = std::slice::from_raw_parts(view.Value as *const u8, 36);
            let sig = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
            let ver = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
            let entry_size = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
            sig == RTSS_SIGNATURE && (ver >> 16) >= 2 && entry_size >= 284
        } else {
            false
        };
        if !view.Value.is_null() {
            let _ = UnmapViewOfFile(view);
        }
        let _ = CloseHandle(handle);
        alive
    }
}

/// Checks whether RTSS shared memory is live right now (500 ms cached header probe).
pub fn is_rtss_running() -> bool {
    #[cfg(windows)]
    {
        if let Ok(g) = LAST_ALIVE_PROBE.lock()
            && let Some((at, alive)) = *g
            && at.elapsed() < Duration::from_millis(500)
        {
            return alive;
        }
        let alive = read_shared_memory_header_alive();
        record_alive_probe(alive);
        alive
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Resolves the foreground window's real process ID, unwrapping UWP
/// `ApplicationFrameHost.exe` child `CoreWindow` containers when present.
#[cfg(windows)]
fn foreground_real_pid() -> u32 {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetForegroundWindow, GetWindowThreadProcessId,
    };
    use windows::core::BOOL;

    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return 0;
        }
        let mut fg_pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid == 0 {
            return 0;
        }
        struct ChildProbe {
            host_pid: u32,
            child_pid: u32,
        }
        let mut probe = ChildProbe {
            host_pid: fg_pid,
            child_pid: 0,
        };
        unsafe extern "system" fn find_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let p = unsafe { &mut *(lparam.0 as *mut ChildProbe) };
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid != 0 && pid != p.host_pid {
                p.child_pid = pid;
                return BOOL(0);
            }
            BOOL(1)
        }
        let _ = EnumChildWindows(
            Some(fg),
            Some(find_child),
            LPARAM((&mut probe as *mut ChildProbe) as isize),
        );
        if probe.child_pid != 0 {
            probe.child_pid
        } else {
            fg_pid
        }
    }
}

/// Queries live RTSS connection status for the Settings / Components UI.
pub fn status(settings: &AlcorRtssSettings) -> RtssStatus {
    let power_paused = alcor_core::qos::dc_sleep_fps_monitor_active();
    if settings.enabled && power_paused {
        CONNECTED_LIVE.store(false, Ordering::Release);
        return RtssStatus::PausedByPower;
    }
    let (uac_cancelled, managed) = with_state(|st| (st.uac_cancelled, st.managed_by_alcor));
    if settings.enabled && uac_cancelled && !is_rtss_running() {
        CONNECTED_LIVE.store(false, Ordering::Release);
        return RtssStatus::UacCancelled;
    }
    if is_rtss_running() {
        CONNECTED_LIVE.store(settings.enabled, Ordering::Release);
        return RtssStatus::Connected {
            managed_by_alcor: managed,
        };
    }
    CONNECTED_LIVE.store(false, Ordering::Release);
    if detect_rtss_exe(&settings.exe_path).is_some() {
        RtssStatus::NotRunning { exe_found: true }
    } else {
        RtssStatus::NotInstalled
    }
}

/// Reads the active 3D game's FPS/Frametime/API sample from `RTSSSharedMemoryV2`.
/// Returns `None` if RTSS is disabled, paused by power policy, not running, or no 3D app is active.
pub fn poll_sample(settings: &AlcorRtssSettings) -> Option<RtssSample> {
    if !settings.enabled || alcor_core::qos::dc_sleep_fps_monitor_active() {
        CONNECTED_LIVE.store(false, Ordering::Release);
        return None;
    }
    #[cfg(windows)]
    {
        let (alive, entries) = read_shared_memory_live();
        record_alive_probe(alive);
        CONNECTED_LIVE.store(alive, Ordering::Release);
        if !alive {
            with_state(|st| {
                st.last_sample = None;
                st.last_sample_at = None;
            });
            return None;
        }
        if entries.is_empty() {
            return with_state(|st| {
                if st
                    .last_sample_at
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
                {
                    st.last_sample.clone()
                } else {
                    st.last_sample = None;
                    None
                }
            });
        }
        let fg_pid = foreground_real_pid();
        let my_pid = std::process::id();
        // Prefer the foreground window's real PID (including unwrapped UWP child PID) if RTSS
        // hooked it; otherwise pick the most recently updated actively-rendering 3D entry.
        let chosen = entries
            .iter()
            .copied()
            .find(|e| fg_pid != 0 && fg_pid != my_pid && e.pid == fg_pid)
            .or_else(|| {
                entries
                    .iter()
                    .copied()
                    .filter(|e| e.pid != my_pid && e.live_fps().is_some())
                    .max_by_key(|e| e.time1)
            })?;
        with_state(|st| {
            let sample = st.stats.push(chosen)?;
            st.last_sample = Some(sample.clone());
            st.last_sample_at = Some(Instant::now());
            Some(sample)
        })
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Synchronizes Alcor-managed RTSS process lifecycle:
/// - Starts `RTSS.exe` silently when AC-ready + enabled + auto_manage + display on + lid open.
/// - Gracefully stops an Alcor-launched RTSS instance on DC sleep, display off, lid closed, or disable.
/// - Never terminates a user-launched RTSS instance.
pub fn sync_lifecycle(settings: &AlcorRtssSettings, display_on: bool, lid_closed: bool) {
    let power_allows = !alcor_core::qos::dc_sleep_fps_monitor_active();
    let should_run =
        settings.enabled && settings.auto_manage && power_allows && display_on && !lid_closed;

    if should_run {
        if is_rtss_running() {
            CONNECTED_LIVE.store(true, Ordering::Release);
            return;
        }
        let skip = with_state(|st| {
            st.uac_cancelled
                || st
                    .last_launch_attempt
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(10))
        });
        if skip {
            return;
        }
        let Some(exe) = detect_rtss_exe(&settings.exe_path) else {
            return;
        };
        with_state(|st| st.last_launch_attempt = Some(Instant::now()));
        std::thread::Builder::new()
            .name("alcor-rtss-start".into())
            .spawn(move || launch_managed_rtss(&exe))
            .ok();
    } else {
        CONNECTED_LIVE.store(false, Ordering::Release);
        let should_stop = with_state(|st| st.managed_by_alcor);
        if should_stop {
            stop_managed_rtss();
        }
    }
}

/// Gracefully shuts down any Alcor-managed RTSS instance when Alcor exits.
pub fn shutdown() {
    CONNECTED_LIVE.store(false, Ordering::Release);
    let should_stop = with_state(|st| {
        let m = st.managed_by_alcor;
        st.managed_by_alcor = false;
        m
    });
    if should_stop {
        stop_managed_rtss_sync();
    }
}

#[cfg(windows)]
fn launch_managed_rtss(exe: &Path) {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PCWSTR, w};

    if is_rtss_running() {
        return;
    }

    let file = HSTRING::from(exe.as_os_str());
    let dir = exe.parent().map(|p| HSTRING::from(p.as_os_str()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => {
            with_state(|st| {
                st.managed_by_alcor = true;
                st.uac_cancelled = false;
            });
            // Wait up to 3s for RTSS shared memory to become ready.
            for _ in 0..15 {
                std::thread::sleep(Duration::from_millis(200));
                if read_shared_memory_header_alive() {
                    record_alive_probe(true);
                    CONNECTED_LIVE.store(true, Ordering::Release);
                    break;
                }
            }
        }
        Err(e) => {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                with_state(|st| st.uac_cancelled = true);
            }
            log::warn!("managed RTSS launch failed: {}", e);
        }
    }
}

fn stop_managed_rtss() {
    with_state(|st| st.managed_by_alcor = false);
    std::thread::Builder::new()
        .name("alcor-rtss-stop".into())
        .spawn(stop_managed_rtss_sync)
        .ok();
}

#[cfg(windows)]
fn stop_managed_rtss_sync() {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };
    use windows::core::BOOL;

    let (alive, entries) = read_shared_memory_live();
    if !alive {
        return;
    }
    let game_actively_hooked = !entries.is_empty();
    let rtss_pids = find_pids_by_name("RTSS.exe");
    if rtss_pids.is_empty() {
        return;
    }

    // Step 1: Send graceful WM_CLOSE to RTSS top-level windows so RTSS cleanly tears down
    // RTSSHooksLoader64.exe and removes its own tray icon.
    struct CloseCtx {
        pids: Vec<u32>,
    }
    let mut ctx = CloseCtx {
        pids: rtss_pids.clone(),
    };
    unsafe extern "system" fn enum_close(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &*(lparam.0 as *const CloseCtx) };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid != 0 && ctx.pids.contains(&pid) {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(
            Some(enum_close),
            LPARAM((&mut ctx as *mut CloseCtx) as isize),
        );
    }

    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(200));
        if !read_shared_memory_header_alive() {
            record_alive_probe(false);
            return;
        }
    }

    // Step 2: Only force-terminate if no 3D game is actively hooked right now, so we never
    // risk crashing an active hooked game on sudden AC unplug.
    if !game_actively_hooked {
        for name in ["RTSS.exe", "RTSSHooksLoader64.exe"] {
            for pid in find_pids_by_name(name) {
                terminate_pid(pid);
            }
        }
        record_alive_probe(false);
    }
}

#[cfg(windows)]
fn find_pids_by_name(target: &str) -> Vec<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::EnumProcesses;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::PWSTR;

    let mut out = Vec::new();
    let mut pids = vec![0u32; 2048];
    let mut bytes_returned = 0u32;
    let ok = unsafe {
        EnumProcesses(
            pids.as_mut_ptr(),
            (pids.len() * std::mem::size_of::<u32>()) as u32,
            &mut bytes_returned,
        )
        .is_ok()
    };
    if !ok {
        return out;
    }
    let count = (bytes_returned as usize) / std::mem::size_of::<u32>();
    let mut buf = [0u16; 520];
    for &pid in &pids[..count] {
        if pid == 0 {
            continue;
        }
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                continue;
            };
            let mut len = buf.len() as u32;
            let got = QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(h);
            if got && len > 0 {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                if Path::new(&full)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(target))
                {
                    out.push(pid);
                }
            }
        }
    }
    out
}

#[cfg(windows)]
fn terminate_pid(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 0);
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_fake_rtss_mem(entries: &[RawRtssAppEntry]) -> Vec<u8> {
        let entry_size = 320usize;
        let arr_offset = 64usize;
        let mut buf = vec![0u8; arr_offset + entry_size * entries.len().max(1)];
        let write_u32 = |b: &mut [u8], off: usize, v: u32| {
            b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        write_u32(&mut buf, 0, RTSS_SIGNATURE);
        write_u32(&mut buf, 4, 0x0002_0014); // v2.20
        write_u32(&mut buf, 8, entry_size as u32);
        write_u32(&mut buf, 12, arr_offset as u32);
        write_u32(&mut buf, 16, entries.len() as u32);
        for (i, e) in entries.iter().enumerate() {
            let base = arr_offset + i * entry_size;
            write_u32(&mut buf, base, e.pid);
            write_u32(&mut buf, base + 264, e.flags);
            write_u32(&mut buf, base + 268, e.time0);
            write_u32(&mut buf, base + 272, e.time1);
            write_u32(&mut buf, base + 276, e.frames);
            write_u32(&mut buf, base + 280, e.frame_time_us);
        }
        buf
    }

    #[test]
    fn parses_active_rtss_entries_and_filters_stale_slots() {
        let active = RawRtssAppEntry {
            pid: 4242,
            flags: 0x0001_0008, // D3D12
            time0: 10_000,
            time1: 11_000,
            frames: 144,
            frame_time_us: 6944,
        };
        let stale = RawRtssAppEntry {
            pid: 9999,
            flags: 0x000A, // Vulkan
            time0: 1_000,
            time1: 2_000,
            frames: 60,
            frame_time_us: 16_666,
        };
        let buf = build_fake_rtss_mem(&[active, stale]);
        let parsed = parse_rtss_shared_memory(&buf, 11_500).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].pid, 4242);
        assert_eq!(parsed[0].api_name(), "D3D12");
        assert!((parsed[0].live_fps().unwrap() - 144.0).abs() < 0.1);
        assert!((parsed[0].frametime_ms().unwrap() - 6.944).abs() < 0.01);

        // Regression test: slightly newer `time1` (written by RTSS right after GetTickCount)
        // must NOT underflow unsigned subtraction and be discarded as stale.
        let slightly_ahead = parse_rtss_shared_memory(&buf, 10_985).unwrap();
        assert_eq!(slightly_ahead.len(), 1);
        assert_eq!(slightly_ahead[0].pid, 4242);

        // High-FPS loading/menu screen (>2000 FPS, e.g. 250 us = 4000 FPS) must remain valid.
        let fast = RawRtssAppEntry {
            pid: 5151,
            flags: 0x0007,
            time0: 1000,
            time1: 1000,
            frames: 0,
            frame_time_us: 250,
        };
        assert!((fast.live_fps().unwrap() - 4000.0).abs() < 1.0);
        assert!((fast.frametime_ms().unwrap() - 0.25).abs() < 0.01);
    }

    #[test]
    fn rolling_stats_compute_percentiles_and_reset_on_pid_change() {
        let mut stats = RollingStats::default();
        let mut last = None;
        for i in 0..100u32 {
            let ft_us = if i == 99 { 20_000 } else { 10_000 }; // 99 frames at 10ms (100fps), 1 spike at 20ms (50fps)
            last = stats.push(RawRtssAppEntry {
                pid: 1001,
                flags: 0x000A,
                time0: 1000,
                time1: 2000,
                frames: 100,
                frame_time_us: ft_us,
            });
        }
        let s = last.unwrap();
        assert_eq!(s.api, "Vulkan");
        assert!((s.fps - 100.0).abs() < 0.5);
        assert!(s.low_01_fps <= 50.5);
        assert!(s.avg_fps > 95.0 && s.avg_fps <= 100.0);

        // Switching PID resets session averages cleanly.
        let s2 = stats
            .push(RawRtssAppEntry {
                pid: 2002,
                flags: 0x0007,
                time0: 2000,
                time1: 3000,
                frames: 60,
                frame_time_us: 16_667,
            })
            .unwrap();
        assert_eq!(s2.pid, 2002);
        assert_eq!(s2.api, "D3D11");
        assert!((s2.avg_fps - 60.0).abs() < 1.0);
    }
}
