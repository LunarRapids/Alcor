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
/// `RTSS_SHARED_MEMORY_APP_ENTRY` v2.5+ ring buffer offsets (verified from RTSSSharedMemory.h).
const RTSS_STAT_FT_BUF_OFFSET: usize = 924;
const RTSS_STAT_FT_BUF_LEN: usize = 1024;
const RTSS_STAT_FT_BUF_POS_OFFSET: usize = 5020;
const RTSS_STAT_ENTRY_MIN_SIZE: usize = 5028;

/// Responsive rolling window for 1% Low & 0.1% Low (matches PresentMon / CapFrameX).
const LOW_WINDOW_SECS: f64 = 8.0;
const LOW_RING_CAP: usize = 2400;
/// Rolling window for smoothed Average FPS (prevents stale loading screens from dragging Avg FPS down).
const AVG_WINDOW_SECS: f64 = 30.0;
const AVG_RING_CAP: usize = 60;
/// Valid per-frame duration bounds (filters DX12 0.2ms burst glitches and >500ms loading/Alt+Tab stalls).
const MIN_VALID_FT_MS: f32 = 0.25;
const MAX_VALID_FT_MS: f32 = 500.0;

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
    /// Byte offset of `dwStatFrameTimeBuf[1024]` inside the mapped view (v2.5+ only).
    pub stat_buf_offset: Option<usize>,
    /// Current write cursor (`dwStatFrameTimeBufPos`, mod 1024) when `stat_buf_offset` is `Some`.
    pub stat_buf_pos: u32,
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

    /// Smoothed average frametime (ms) consistent with `live_fps`, avoiding raw single-frame
    /// 0.2 ms DX12/FG present bursts when the 1-second frame count is available.
    pub fn smoothed_frametime_ms(self) -> Option<f32> {
        let dt_ms = self.time1.wrapping_sub(self.time0);
        if dt_ms > 0 && dt_ms < 10_000 && self.frames > 0 {
            let avg_ms = (dt_ms as f32) / (self.frames as f32);
            if avg_ms.is_finite() && (0.1..=2000.0).contains(&avg_ms) {
                return Some(avg_ms);
            }
        }
        if self.frame_time_us >= 100 && self.frame_time_us <= 2_000_000 {
            return Some(self.frame_time_us as f32 / 1000.0);
        }
        None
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
    let has_stat_buf = version >= 0x0002_0005;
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
        let (stat_buf_offset, stat_buf_pos) = if has_stat_buf
            && entry_size >= RTSS_STAT_ENTRY_MIN_SIZE
            && base.checked_add(RTSS_STAT_ENTRY_MIN_SIZE).is_some_and(|end| end <= buf.len())
        {
            let pos = read_u32(base + RTSS_STAT_FT_BUF_POS_OFFSET).unwrap_or(0);
            (Some(base + RTSS_STAT_FT_BUF_OFFSET), pos)
        } else {
            (None, 0)
        };
        out.push(RawRtssAppEntry {
            pid,
            flags,
            time0,
            time1,
            frames,
            frame_time_us,
            stat_buf_offset,
            stat_buf_pos,
        });
    }
    Some(out)
}

/// Extracts newly written per-frame durations (in milliseconds) from RTSS's
/// `dwStatFrameTimeBuf[1024]` circular buffer into `out`.
pub fn extract_rtss_ring_frames(
    buf: &[u8],
    stat_buf_offset: usize,
    prev_pos: Option<u32>,
    cur_pos: u32,
    out: &mut Vec<f32>,
) {
    out.clear();
    let end = match stat_buf_offset.checked_add(RTSS_STAT_FT_BUF_LEN * 4) {
        Some(e) if e <= buf.len() => e,
        _ => return,
    };
    let slice = &buf[stat_buf_offset..end];
    let cur = (cur_pos as usize) % RTSS_STAT_FT_BUF_LEN;
    let count = match prev_pos {
        Some(prev) => {
            let p = (prev as usize) % RTSS_STAT_FT_BUF_LEN;
            if p == cur {
                0
            } else {
                (cur + RTSS_STAT_FT_BUF_LEN - p) % RTSS_STAT_FT_BUF_LEN
            }
        }
        // On first sample for a PID, harvest up to the most recent 120 frames (~1-2s).
        None => 120,
    };
    if count == 0 {
        return;
    }
    let start = (cur + RTSS_STAT_FT_BUF_LEN - count) % RTSS_STAT_FT_BUF_LEN;
    for step in 0..count {
        let idx = (start + step) % RTSS_STAT_FT_BUF_LEN;
        let off = idx * 4;
        let us = u32::from_le_bytes([
            slice[off],
            slice[off + 1],
            slice[off + 2],
            slice[off + 3],
        ]);
        if us == 0 {
            continue;
        }
        let ms = us as f32 / 1000.0;
        if (MIN_VALID_FT_MS..=MAX_VALID_FT_MS).contains(&ms) {
            out.push(ms);
        }
    }
}

/// Computes PresentMon / CapFrameX slowest `fraction` average FPS (e.g. `0.01` = 1% Low,
/// `0.001` = 0.1% Low) using a descending-sorted slice of frame durations (ms).
fn compute_percentile_low_fps(sorted_desc_ms: &[f32], fraction: f64, cap_fps: f32) -> f32 {
    if sorted_desc_ms.is_empty() {
        return cap_fps;
    }
    let count_target = (sorted_desc_ms.len() as f64 * fraction).clamp(1.0, sorted_desc_ms.len() as f64);
    let full = count_target.floor() as usize;
    let frac = count_target - full as f64;
    let mut sum_slow = 0.0f64;
    for &ft in sorted_desc_ms.iter().take(full) {
        sum_slow += f64::from(ft);
    }
    if frac > 0.0
        && let Some(&next_ft) = sorted_desc_ms.get(full)
    {
        sum_slow += f64::from(next_ft) * frac;
    }
    let avg_slow_ms = (sum_slow / count_target) as f32;
    if avg_slow_ms > 0.1 {
        (1000.0 / avg_slow_ms).min(cap_fps)
    } else {
        cap_fps
    }
}

#[derive(Default)]
struct RollingStats {
    pid: u32,
    last_stat_pos: Option<u32>,
    last_time1: u32,
    last_push_at: Option<Instant>,
    /// Recent per-frame durations `(timestamp, frametime_ms)` over 8s for 1% / 0.1% Low.
    frame_ring: VecDeque<(Instant, f32)>,
    /// Recent 1s live FPS snapshots `(timestamp, fps)` over 30s for smooth Avg FPS.
    avg_ring: VecDeque<(Instant, f32)>,
    /// Reusable sort scratch buffer (avoids per-tick heap allocation).
    sort_scratch: Vec<f32>,
}

impl RollingStats {
    fn reset_for(&mut self, pid: u32) {
        self.pid = pid;
        self.last_stat_pos = None;
        self.last_time1 = 0;
        self.last_push_at = None;
        self.frame_ring.clear();
        self.avg_ring.clear();
    }

    fn push(
        &mut self,
        entry: RawRtssAppEntry,
        ring_frames_ms: &[f32],
        now: Instant,
    ) -> Option<RtssSample> {
        let live_fps = entry.live_fps()?;
        let base_ft_ms = entry.smoothed_frametime_ms()?;

        let paused_too_long = self
            .last_push_at
            .is_some_and(|t| now.saturating_duration_since(t) > Duration::from_secs(3));
        if self.pid != entry.pid || paused_too_long {
            self.reset_for(entry.pid);
        }
        self.last_push_at = Some(now);
        if entry.stat_buf_offset.is_some() {
            self.last_stat_pos = Some(entry.stat_buf_pos);
        }

        // Ingest true per-frame durations from RTSS `dwStatFrameTimeBuf` when populated;
        // otherwise ingest the smoothed 1s average frametime (never raw 0.2ms / >500ms spikes).
        if !ring_frames_ms.is_empty() {
            for &ft_ms in ring_frames_ms {
                if (MIN_VALID_FT_MS..=MAX_VALID_FT_MS).contains(&ft_ms) {
                    if self.frame_ring.len() >= LOW_RING_CAP {
                        self.frame_ring.pop_front();
                    }
                    self.frame_ring.push_back((now, ft_ms));
                }
            }
        } else if (MIN_VALID_FT_MS..=MAX_VALID_FT_MS).contains(&base_ft_ms) {
            if self.frame_ring.len() >= LOW_RING_CAP {
                self.frame_ring.pop_front();
            }
            self.frame_ring.push_back((now, base_ft_ms));
        }

        // Expire frames older than 8 seconds so lows respond quickly after brief loading hiccups.
        let low_cutoff = Duration::from_secs_f64(LOW_WINDOW_SECS);
        while let Some(&(ts, _)) = self.frame_ring.front() {
            if now.saturating_duration_since(ts) > low_cutoff {
                self.frame_ring.pop_front();
            } else {
                break;
            }
        }

        // Record 1s live FPS snapshot into the 30s rolling Avg FPS window.
        let time_advanced = entry.time1 != self.last_time1 || self.avg_ring.is_empty();
        if time_advanced {
            self.last_time1 = entry.time1;
            if self.avg_ring.len() >= AVG_RING_CAP {
                self.avg_ring.pop_front();
            }
            self.avg_ring.push_back((now, live_fps));
        }
        let avg_cutoff = Duration::from_secs_f64(AVG_WINDOW_SECS);
        while let Some(&(ts, _)) = self.avg_ring.front() {
            if now.saturating_duration_since(ts) > avg_cutoff {
                self.avg_ring.pop_front();
            } else {
                break;
            }
        }

        // Smoothed frametime: mean of freshly ingested frames (if >= 4), else 1s smoothed average.
        let frametime_ms = if ring_frames_ms.len() >= 4 {
            let sum: f64 = ring_frames_ms.iter().map(|&v| f64::from(v)).sum();
            (sum / ring_frames_ms.len() as f64) as f32
        } else {
            base_ft_ms
        };

        // Compute 1% Low and 0.1% Low via PresentMon frame-count slowest average (descending sort).
        self.sort_scratch.clear();
        self.sort_scratch
            .extend(self.frame_ring.iter().map(|&(_, ft)| ft));
        self.sort_scratch
            .sort_by(|a, b| b.total_cmp(a));
        let low_1_fps = compute_percentile_low_fps(&self.sort_scratch, 0.01, live_fps);
        let low_01_fps = compute_percentile_low_fps(&self.sort_scratch, 0.001, low_1_fps);

        // Compute rolling 30s Average FPS.
        let avg_fps = if !self.avg_ring.is_empty() {
            let sum: f64 = self.avg_ring.iter().map(|&(_, f)| f64::from(f)).sum();
            (sum / self.avg_ring.len() as f64) as f32
        } else {
            live_fps
        };

        Some(RtssSample {
            pid: entry.pid,
            fps: live_fps,
            low_1_fps,
            low_01_fps,
            avg_fps,
            frametime_ms,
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
/// 5-second cache for `detect_rtss_exe` keyed by `custom_path` so 60–120 FPS UI
/// repaints never hammer Windows Registry and filesystem `stat()` on every frame.
static DETECT_EXE_CACHE: Mutex<Option<(Instant, String, Option<PathBuf>)>> = Mutex::new(None);

/// Invalidates the cached RTSS executable detection (called on Pick/Reset/Re-detect).
pub fn invalidate_rtss_exe_cache() {
    if let Ok(mut g) = DETECT_EXE_CACHE.lock() {
        *g = None;
    }
}

/// Cached version of [`detect_rtss_exe`] (5-second TTL) for high-frequency UI rendering.
pub fn detect_rtss_exe_cached(custom_path: &str) -> Option<PathBuf> {
    let key = custom_path.trim();
    if let Ok(g) = DETECT_EXE_CACHE.lock()
        && let Some((at, ref cached_key, ref cached_val)) = *g
        && at.elapsed() < Duration::from_secs(5)
        && cached_key == key
    {
        return cached_val.clone();
    }
    let found = detect_rtss_exe(key);
    if let Ok(mut g) = DETECT_EXE_CACHE.lock() {
        *g = Some((Instant::now(), key.to_string(), found.clone()));
    }
    found
}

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
    for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(root) = std::env::var_os(env_key) {
            let p = PathBuf::from(root)
                .join("RivaTuner Statistics Server")
                .join("RTSS.exe");
            if p.is_file() {
                return Some(p);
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
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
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
    let probes = [
        (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_32KEY),
        (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_64KEY),
        (HKEY_CURRENT_USER, KEY_READ),
    ];
    for (hive, flags) in probes {
        for (subkey, value_name) in subkeys {
            let mut hkey = HKEY::default();
            let sub_w: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
            let ok = unsafe {
                RegOpenKeyExW(hive, PCWSTR(sub_w.as_ptr()), Some(0), flags, &mut hkey).is_ok()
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
    }
    None
}

/// Opens `RTSSSharedMemoryV2` read-only for `target_pid` (or header check when `target_pid == 0`),
/// extracting per-frame ring-buffer samples ONLY for the matching foreground game entry.
#[cfg(windows)]
fn read_shared_memory_for_pid(
    target_pid: u32,
    prev_pid: u32,
    prev_stat_pos: Option<u32>,
) -> (bool, Option<(RawRtssAppEntry, Vec<f32>)>) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
        VirtualQuery,
    };
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::core::w;

    unsafe {
        let Ok(handle) = OpenFileMappingW(FILE_MAP_READ.0, false, w!("RTSSSharedMemoryV2")) else {
            return (false, None);
        };
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            let _ = CloseHandle(handle);
            return (false, None);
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
                Some(entries) => {
                    let matched = if target_pid != 0 {
                        entries.into_iter().find(|e| e.pid == target_pid).map(|e| {
                            let mut ring = Vec::new();
                            if let Some(off) = e.stat_buf_offset {
                                let p = if prev_pid == e.pid { prev_stat_pos } else { None };
                                extract_rtss_ring_frames(slice, off, p, e.stat_buf_pos, &mut ring);
                            }
                            (e, ring)
                        })
                    } else {
                        None
                    };
                    (true, matched)
                }
                None => (false, None),
            }
        } else {
            (false, None)
        };
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(handle);
        result
    }
}

/// Opens `RTSSSharedMemoryV2` read-only and returns whether any 3D entry is currently active.
#[cfg(windows)]
fn read_shared_memory_has_active_entries() -> (bool, bool) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
        VirtualQuery,
    };
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::core::w;

    unsafe {
        let Ok(handle) = OpenFileMappingW(FILE_MAP_READ.0, false, w!("RTSSSharedMemoryV2")) else {
            return (false, false);
        };
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            let _ = CloseHandle(handle);
            return (false, false);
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
            match parse_rtss_shared_memory(slice, GetTickCount()) {
                Some(entries) => (true, !entries.is_empty()),
                None => (false, false),
            }
        } else {
            (false, false)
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
    if detect_rtss_exe_cached(&settings.exe_path).is_some() {
        RtssStatus::NotRunning { exe_found: true }
    } else {
        RtssStatus::NotInstalled
    }
}

/// Reads the active foreground game's FPS/Frametime/API sample from `RTSSSharedMemoryV2`.
/// Returns `None` if RTSS is disabled, paused by power policy, not running, or the
/// foreground window is not an eligible game / 3D target (never falls back to background apps).
pub fn poll_sample(settings: &AlcorRtssSettings) -> Option<RtssSample> {
    if !settings.enabled || alcor_core::qos::dc_sleep_fps_monitor_active() {
        CONNECTED_LIVE.store(false, Ordering::Release);
        return None;
    }
    #[cfg(windows)]
    {
        let fg_pid = alcor_core::game_detect::resolve_fps_target_pid();
        let my_pid = std::process::id();
        let target_pid = if fg_pid != 0 && fg_pid != my_pid {
            fg_pid
        } else {
            0
        };
        let (prev_pid, prev_pos) = with_state(|st| (st.stats.pid, st.stats.last_stat_pos));
        let (alive, matched) = read_shared_memory_for_pid(target_pid, prev_pid, prev_pos);
        record_alive_probe(alive);
        CONNECTED_LIVE.store(alive, Ordering::Release);
        if !alive {
            with_state(|st| {
                st.last_sample = None;
                st.last_sample_at = None;
                st.stats.reset_for(0);
            });
            return None;
        }
        let Some((chosen, ring_frames)) = matched else {
            return with_state(|st| {
                // Keep reading briefly (<1.5s) ONLY if the same eligible game is still foreground
                // (avoids 1-tick flicker during frame cadence boundaries), never on desktop!
                if target_pid != 0
                    && st.last_sample.as_ref().is_some_and(|s| s.pid == target_pid)
                    && st
                        .last_sample_at
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(1500))
                {
                    st.last_sample.clone()
                } else {
                    st.last_sample = None;
                    st.last_sample_at = None;
                    None
                }
            });
        };
        let now = Instant::now();
        with_state(|st| {
            let sample = st.stats.push(chosen, &ring_frames, now)?;
            st.last_sample = Some(sample.clone());
            st.last_sample_at = Some(now);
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

    let (alive, game_actively_hooked) = read_shared_memory_has_active_entries();
    if !alive {
        return;
    }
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
            stat_buf_offset: None,
            stat_buf_pos: 0,
        };
        let stale = RawRtssAppEntry {
            pid: 9999,
            flags: 0x000A, // Vulkan
            time0: 1_000,
            time1: 2_000,
            frames: 60,
            frame_time_us: 16_666,
            stat_buf_offset: None,
            stat_buf_pos: 0,
        };
        let buf = build_fake_rtss_mem(&[active, stale]);
        let parsed = parse_rtss_shared_memory(&buf, 11_500).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].pid, 4242);
        assert_eq!(parsed[0].api_name(), "D3D12");
        assert!((parsed[0].live_fps().unwrap() - 144.0).abs() < 0.1);
        assert!((parsed[0].smoothed_frametime_ms().unwrap() - 6.944).abs() < 0.02);

        // Regression test: slightly newer `time1` (written by RTSS right after GetTickCount)
        // must NOT underflow unsigned subtraction and be discarded as stale.
        let slightly_ahead = parse_rtss_shared_memory(&buf, 10_985).unwrap();
        assert_eq!(slightly_ahead.len(), 1);
        assert_eq!(slightly_ahead[0].pid, 4242);

        // Regression test: DX12 single-frame 200us glitch must NOT report 0.2ms when live FPS is 150.
        let dx12_glitch = RawRtssAppEntry {
            pid: 5151,
            flags: 0x0008,
            time0: 1000,
            time1: 2000,
            frames: 150,
            frame_time_us: 200,
            stat_buf_offset: None,
            stat_buf_pos: 0,
        };
        assert!((dx12_glitch.live_fps().unwrap() - 150.0).abs() < 0.1);
        assert!((dx12_glitch.smoothed_frametime_ms().unwrap() - 6.667).abs() < 0.05);
    }

    #[test]
    fn ring_buffer_wraparound_and_loading_stall_filtering() {
        let entry_size = RTSS_STAT_ENTRY_MIN_SIZE;
        let arr_offset = 64usize;
        let mut buf = vec![0u8; arr_offset + entry_size];
        let write_u32 = |b: &mut [u8], off: usize, v: u32| {
            b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        write_u32(&mut buf, 0, RTSS_SIGNATURE);
        write_u32(&mut buf, 4, 0x0002_0014);
        write_u32(&mut buf, 8, entry_size as u32);
        write_u32(&mut buf, 12, arr_offset as u32);
        write_u32(&mut buf, 16, 1);
        write_u32(&mut buf, arr_offset, 7777);
        write_u32(&mut buf, arr_offset + 264, 0x0008);
        write_u32(&mut buf, arr_offset + 268, 10_000);
        write_u32(&mut buf, arr_offset + 272, 11_000);
        write_u32(&mut buf, arr_offset + 276, 150);
        write_u32(&mut buf, arr_offset + 280, 200);
        // Write 8 frames wrapping across index 1020..1024 -> 0..4, including one 900ms loading stall
        // and one 0.1ms invalid burst that must both be filtered out.
        let stat_off = arr_offset + RTSS_STAT_FT_BUF_OFFSET;
        let samples_us: [u32; 8] = [6667, 6667, 900_000, 100, 6667, 10_000, 6667, 6667];
        for (k, &us) in samples_us.iter().enumerate() {
            let idx = (1020 + k) % RTSS_STAT_FT_BUF_LEN;
            write_u32(&mut buf, stat_off + idx * 4, us);
        }
        write_u32(&mut buf, arr_offset + RTSS_STAT_FT_BUF_POS_OFFSET, 4);

        let parsed = parse_rtss_shared_memory(&buf, 11_100).unwrap();
        assert_eq!(parsed.len(), 1);
        let mut ring = Vec::new();
        extract_rtss_ring_frames(
            &buf,
            parsed[0].stat_buf_offset.unwrap(),
            Some(1020),
            parsed[0].stat_buf_pos,
            &mut ring,
        );
        // Only the 6 valid frames survive (900ms stall & 0.1ms burst dropped).
        assert_eq!(ring.len(), 6);

        let mut stats = RollingStats::default();
        let sample = stats.push(parsed[0], &ring, Instant::now()).unwrap();
        assert!((sample.fps - 150.0).abs() < 0.5);
        assert!(sample.low_1_fps >= 95.0, "loading stall must not pin 1% Low to 1 FPS: {}", sample.low_1_fps);
        assert!(sample.frametime_ms > 5.0 && sample.frametime_ms < 10.0);
    }

    #[test]
    fn rolling_stats_compute_percentiles_and_reset_on_pid_change() {
        let mut stats = RollingStats::default();
        let now = Instant::now();
        let mut frames = vec![10.0f32; 99];
        frames.push(20.0f32); // 99 frames at 10ms (100fps), 1 spike at 20ms (50fps)
        let s = stats
            .push(
                RawRtssAppEntry {
                    pid: 1001,
                    flags: 0x000A,
                    time0: 1000,
                    time1: 2000,
                    frames: 100,
                    frame_time_us: 10_000,
                    stat_buf_offset: None,
                    stat_buf_pos: 0,
                },
                &frames,
                now,
            )
            .unwrap();
        assert_eq!(s.api, "Vulkan");
        assert!((s.fps - 100.0).abs() < 0.5);
        assert!((s.low_1_fps - 50.0).abs() < 1.0);
        assert!((s.low_01_fps - 50.0).abs() < 1.0);
        assert!((s.avg_fps - 100.0).abs() < 1.0);

        // Switching PID resets session averages cleanly.
        let s2 = stats
            .push(
                RawRtssAppEntry {
                    pid: 2002,
                    flags: 0x0007,
                    time0: 2000,
                    time1: 3000,
                    frames: 60,
                    frame_time_us: 16_667,
                    stat_buf_offset: None,
                    stat_buf_pos: 0,
                },
                &[],
                now + Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(s2.pid, 2002);
        assert_eq!(s2.api, "D3D11");
        assert!((s2.avg_fps - 60.0).abs() < 1.0);
    }
}
