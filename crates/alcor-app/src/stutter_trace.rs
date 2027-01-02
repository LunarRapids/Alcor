//! Game Stutter Trace (`系统 → 游戏卡顿追踪`) engine:
//! - Activates ONLY when a recognized game is running.
//! - Zero disk writes during normal play: keeps a 75-second rolling in-memory ring buffer
//!   of raw frametimes, 1 Hz hardware/culprit snapshots, and optional bounded admin ETW
//!   driver DPC/ISR spikes.
//! - Captures 60s before -> 15s after on frametime spike threshold or manual hotkey mark,
//!   persists compact events strictly under `<alcor.exe dir>\data\stutter-trace\`.
//! - Aligns multiple sessions per game to detect fixed-time periodic stutters.
//! - Zero DLL injection, zero game hooks, zero protected game memory reads.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use alcor_core::Snapshot;
use alcor_core::hardware::collect_hardware_inventory;
use serde::{Deserialize, Serialize};

use crate::fault_trace::{
    DiagnosticExportOptions, DiagnosticSizeEstimate, current_boot_id_ms,
    query_recent_windows_fault_events, scan_recent_minidumps,
};
use crate::settings::{StutterTraceSettings, stutter_trace_dir};
use crate::zip_writer::ZipBuilder;

const RING_FRAME_CAPACITY: usize = 9_000; // ~75s at 120fps bounded in RAM
const RING_HW_CAPACITY: usize = 80;
const RING_DPC_CAPACITY: usize = 512;
const MAX_SAVED_EVENTS: usize = 64;
const AUTO_COOLDOWN_MS: u64 = 20_000;
const POST_CAPTURE_MS: u64 = 15_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameSample {
    pub ts_ms: u64,
    pub frametime_ms: f32,
    pub fps: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StutterHwSlice {
    pub ts_ms: u64,
    pub cpu_pct: f32,
    pub max_core_pct: f32,
    pub gpu_pct: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub vram_pct: Option<f32>,
    pub disk_active_pct: f32,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    pub top_bg_procs: Vec<BgCulprit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BgCulprit {
    pub name: String,
    pub pid: u32,
    pub cpu_pct: f32,
    pub disk_bps: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverDelaySpike {
    pub ts_ms: u64,
    pub kind: String, // "DPC" | "ISR"
    pub duration_us: u32,
    pub module: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StutterEvent {
    pub id: String,
    pub triggered_ms: u64,
    pub session_id: String,
    pub game_name: String,
    pub experiment_tag: String,
    pub manual: bool,
    pub since_boot_secs: u64,
    pub since_launch_secs: u64,
    pub since_game_entered_secs: Option<u64>,
    pub peak_frametime_ms: f32,
    pub low_1_fps: f32,
    pub duration_ms: u32,
    /// `"backgroundProcess"` | `"diskLatency"` | `"vramPressure"` | `"gpuThrottle"` | `"networkJitter"` | `"driverDpc"`
    pub causes: Vec<String>,
    pub top_culprit_name: Option<String>,
    /// `"strong"` | `"medium"` | `"weak"`
    pub evidence_strength: String,
    pub replay_ts_hint: Option<String>,
    pub frames: Vec<FrameSample>,
    pub hw_slices: Vec<StutterHwSlice>,
    pub driver_spikes: Vec<DriverDelaySpike>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodicPattern {
    pub game_name: String,
    pub minute_mark: u32,
    pub occurrences: usize,
    pub distinct_sessions: usize,
    pub common_culprit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DeepTraceStatus {
    pub active: bool,
    pub requires_admin: bool,
    pub remaining_secs: Option<u64>,
    pub unlimited: bool,
    pub spike_count: usize,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StutterTraceOverview {
    pub enabled: bool,
    pub system_active: bool,
    pub active_game: Option<String>,
    pub game_entered_marked: bool,
    pub deep_trace: DeepTraceStatus,
    pub events: Vec<StutterEvent>,
    pub patterns: Vec<PeriodicPattern>,
}

struct PendingCapture {
    event: StutterEvent,
    finish_at: std::time::Instant,
    last_dpc_seq: u64,
}

struct StutterRuntime {
    loaded: bool,
    system_active: bool,
    active_game: Option<String>,
    session_id: String,
    game_launch_ms: u64,
    game_entered_ms: Option<u64>,
    last_auto_trigger_ms: u64,
    hung_fg_streak: u8,
    last_dpc_auto_seq: u64,
    frame_ring: VecDeque<FrameSample>,
    hw_ring: VecDeque<StutterHwSlice>,
    dpc_ring: VecDeque<(u64, DriverDelaySpike)>,
    next_dpc_seq: u64,
    pending: Option<PendingCapture>,
    events: Vec<StutterEvent>,
    cached_patterns: Option<Vec<PeriodicPattern>>,
    deep_active: bool,
    deep_end_ms: Option<u64>,
    deep_unlimited: bool,
    deep_stop_flag: Option<Arc<AtomicBool>>,
    deep_error: Option<String>,
}

impl Default for StutterRuntime {
    fn default() -> Self {
        Self {
            loaded: false,
            system_active: false,
            active_game: None,
            session_id: String::new(),
            game_launch_ms: 0,
            game_entered_ms: None,
            last_auto_trigger_ms: 0,
            hung_fg_streak: 0,
            last_dpc_auto_seq: 0,
            frame_ring: VecDeque::with_capacity(512),
            hw_ring: VecDeque::with_capacity(RING_HW_CAPACITY),
            dpc_ring: VecDeque::with_capacity(64),
            next_dpc_seq: 0,
            pending: None,
            events: Vec::new(),
            cached_patterns: None,
            deep_active: false,
            deep_end_ms: None,
            deep_unlimited: false,
            deep_stop_flag: None,
            deep_error: None,
        }
    }
}

static STUTTER_STATE: Mutex<Option<StutterRuntime>> = Mutex::new(None);
static STUTTER_IO_LOCK: Mutex<()> = Mutex::new(());
static STUTTER_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Lock-free fast-path guards so disabled Stutter Trace performs zero mutex locking,
/// zero clock syscalls, zero ring allocation, and zero disk reads on 1 Hz ticks.
static STUTTER_SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);
static DEEP_TRACE_ACTIVE: AtomicBool = AtomicBool::new(false);
static DEEP_TRACE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn events_path() -> std::path::PathBuf {
    stutter_trace_dir().join("events.json")
}

fn load_events() -> Vec<StutterEvent> {
    fs::read_to_string(events_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_events(events: &[StutterEvent]) {
    use std::io::Write;
    let _io = STUTTER_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = stutter_trace_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(events) {
        let path = events_path();
        let seq = STUTTER_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp = path.with_file_name(format!("events.{pid}.{seq}.tmp"));
        let ok = fs::File::create(&tmp).and_then(|mut f| {
            f.write_all(json.as_bytes())?;
            f.sync_all()
        });
        if ok.is_ok() {
            if fs::rename(&tmp, &path).is_err() {
                let _ = fs::remove_file(&tmp);
            }
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}

fn ensure_loaded(rt: &mut StutterRuntime) {
    if !rt.loaded {
        rt.events = load_events();
        rt.cached_patterns = None;
        rt.loaded = true;
    }
}

/// Feeds a 1 Hz hardware + game FPS sample into the in-memory ring buffer.
/// Writes zero bytes to disk unless a stutter threshold or manual mark finishes its post-window.
pub fn ingest_tick(
    settings: &StutterTraceSettings,
    snap: &Snapshot,
    active_game: Option<&str>,
    fps: Option<f32>,
    low_1_fps: Option<f32>,
    frametime_ms: Option<f32>,
    replay_running: bool,
) {
    if !settings.enabled
        && !STUTTER_SESSION_ACTIVE.load(Ordering::Acquire)
        && !DEEP_TRACE_ACTIVE.load(Ordering::Acquire)
    {
        return;
    }
    let now = now_unix_ms();
    let mut guard = match STUTTER_STATE.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let rt = guard.get_or_insert_with(StutterRuntime::default);

    // Check timed expiry on Depth Driver Trace (silent auto-stop, no popup)
    if rt.deep_active
        && let Some(end_ms) = rt.deep_end_ms
        && now >= end_ms
    {
        stop_deep_trace_locked(rt);
    }

    if !settings.enabled {
        if rt.deep_active {
            stop_deep_trace_locked(rt);
        }
        if rt.system_active
            || rt.active_game.is_some()
            || rt.pending.is_some()
            || !rt.dpc_ring.is_empty()
        {
            rt.system_active = false;
            rt.active_game = None;
            rt.game_entered_ms = None;
            rt.hung_fg_streak = 0;
            rt.frame_ring.clear();
            rt.hw_ring.clear();
            rt.dpc_ring.clear();
            rt.pending = None;
            STUTTER_SESSION_ACTIVE.store(false, Ordering::Release);
        }
        return;
    }
    ensure_loaded(rt);
    if !rt.system_active {
        rt.system_active = true;
        STUTTER_SESSION_ACTIVE.store(true, Ordering::Release);
        if rt.session_id.is_empty() {
            rt.session_id = format!("sys-{now}");
            rt.game_launch_ms = now;
        }
    }

    // Detect game launch / exit transitions while keeping system-wide ring alive
    let game_owned = active_game.map(str::trim).filter(|s| !s.is_empty());
    match (rt.active_game.as_deref(), game_owned) {
        (None, Some(g)) => {
            rt.active_game = Some(g.to_string());
            rt.session_id = format!("sess-{now}");
            rt.game_launch_ms = now;
            rt.game_entered_ms = None;
            rt.frame_ring.clear();
        }
        (Some(prev), Some(cur)) if !prev.eq_ignore_ascii_case(cur) => {
            if let Some(p) = rt.pending.take() {
                let snap_events = finalize_pending_locked(rt, p);
                std::thread::spawn(move || save_events(&snap_events));
            }
            rt.active_game = Some(cur.to_string());
            rt.session_id = format!("sess-{now}");
            rt.game_launch_ms = now;
            rt.game_entered_ms = None;
            rt.frame_ring.clear();
        }
        (Some(_), None) => {
            // Flush any pending post-capture window before leaving game session,
            // then continue system-wide monitoring seamlessly.
            if let Some(p) = rt.pending.take() {
                let snap_events = finalize_pending_locked(rt, p);
                std::thread::spawn(move || save_events(&snap_events));
            }
            rt.active_game = None;
            rt.session_id = format!("sys-{now}");
            rt.game_launch_ms = now;
            rt.game_entered_ms = None;
            rt.frame_ring.clear();
            if rt.deep_active && settings.deep_trace_stop_on_exit {
                stop_deep_trace_locked(rt);
            }
        }
        _ => {}
    }

    let game_name = rt.active_game.clone().unwrap_or_default();

    // Record frametime sample into bounded RAM ring
    let ft = frametime_ms
        .filter(|v| v.is_finite() && *v > 0.0)
        .or_else(|| fps.filter(|&f| f > 0.5).map(|f| 1000.0 / f));
    if let Some(ft_ms) = ft {
        let f_val = fps.unwrap_or_else(|| if ft_ms > 0.0 { 1000.0 / ft_ms } else { 0.0 });
        if rt.frame_ring.len() >= RING_FRAME_CAPACITY {
            rt.frame_ring.pop_front();
        }
        rt.frame_ring.push_back(FrameSample {
            ts_ms: now,
            frametime_ms: (ft_ms * 10.0).round() / 10.0,
            fps: (f_val * 10.0).round() / 10.0,
        });
    }

    // Build 1 Hz hardware + background culprit slice in RAM
    let hw = &snap.hardware;
    let sys = &snap.system;
    let max_core_pct = sys.cores.iter().flatten().copied().fold(sys.cpu, f32::max);
    let gpu0 = hw.gpus.first();
    let vram_pct = gpu0.and_then(|g| {
        (g.info.dedicated_total > 0)
            .then(|| (g.dedicated_used as f32 / g.info.dedicated_total as f32) * 100.0)
    });
    let disk_active_pct = hw
        .disks
        .iter()
        .filter_map(|d| d.active)
        .fold(0.0f32, f32::max);
    let net_rx_bps: u64 = hw.nics.iter().map(|n| n.rx).sum();
    let net_tx_bps: u64 = hw.nics.iter().map(|n| n.tx).sum();

    let mut top_bg_procs: Vec<BgCulprit> = snap
        .processes
        .iter()
        .filter(|p| {
            let disk_bps = p
                .disk_read
                .unwrap_or(0)
                .saturating_add(p.disk_write.unwrap_or(0));
            p.pid > 4
                && !p.name.eq_ignore_ascii_case(&game_name)
                && (p.cpu >= 2.0 || disk_bps >= 2 * 1024 * 1024)
        })
        .map(|p| BgCulprit {
            name: p.name.to_string(),
            pid: p.pid,
            cpu_pct: (p.cpu * 10.0).round() / 10.0,
            disk_bps: p
                .disk_read
                .unwrap_or(0)
                .saturating_add(p.disk_write.unwrap_or(0)),
        })
        .collect();
    top_bg_procs.sort_by(|a, b| {
        b.cpu_pct
            .partial_cmp(&a.cpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    top_bg_procs.truncate(5);

    if rt.hw_ring.len() >= RING_HW_CAPACITY {
        rt.hw_ring.pop_front();
    }
    rt.hw_ring.push_back(StutterHwSlice {
        ts_ms: now,
        cpu_pct: (sys.cpu * 10.0).round() / 10.0,
        max_core_pct: (max_core_pct * 10.0).round() / 10.0,
        gpu_pct: gpu0.map(|g| g.util),
        gpu_temp_c: gpu0.and_then(|g| g.temperature),
        vram_pct,
        disk_active_pct,
        net_rx_bps,
        net_tx_bps,
        top_bg_procs,
    });

    // If a pending post-capture window is active, append and flush once 15s elapsed (monotonic).
    let mut events_to_save: Option<Vec<StutterEvent>> = None;
    if let Some(ref mut pending) = rt.pending {
        if ft.is_some()
            && pending.event.frames.len() < 200
            && let Some(last_f) = rt.frame_ring.back()
        {
            pending.event.frames.push(last_f.clone());
            if last_f.frametime_ms > pending.event.peak_frametime_ms {
                pending.event.peak_frametime_ms = last_f.frametime_ms;
            }
        }
        if pending.event.hw_slices.len() < 120
            && let Some(last_hw) = rt.hw_ring.back()
        {
            pending.event.hw_slices.push(last_hw.clone());
        }
        for (seq, d) in &rt.dpc_ring {
            if *seq > pending.last_dpc_seq && pending.event.driver_spikes.len() < 256 {
                pending.event.driver_spikes.push(d.clone());
                pending.last_dpc_seq = *seq;
            }
        }
        if std::time::Instant::now() >= pending.finish_at
            && let Some(done) = rt.pending.take()
        {
            events_to_save = Some(finalize_pending_locked(rt, done));
        }
        drop(guard);
        if let Some(snapshot_events) = events_to_save {
            save_events(&snapshot_events);
        }
        return;
    }

    // 1. Silent automatic trigger on game frametime spike >= threshold_ms (when game active)
    let thresh = f32::from(settings.threshold_ms.clamp(30, 500));
    if rt.active_game.is_some()
        && let Some(ft_ms) = ft
        && ft_ms >= thresh
        && now.saturating_sub(rt.last_auto_trigger_ms) >= AUTO_COOLDOWN_MS
    {
        rt.last_auto_trigger_ms = now;
        start_capture_locked(
            rt,
            settings,
            now,
            false,
            ft_ms,
            low_1_fps.unwrap_or(0.0),
            replay_running,
            None,
        );
        return;
    }

    // 2. System-wide automatic trigger: foreground window hung >= 2s
    if let Some(hung_app) = detect_hung_foreground_app() {
        rt.hung_fg_streak = rt.hung_fg_streak.saturating_add(1);
        if rt.hung_fg_streak >= 2 && now.saturating_sub(rt.last_auto_trigger_ms) >= AUTO_COOLDOWN_MS
        {
            rt.last_auto_trigger_ms = now;
            rt.hung_fg_streak = 0;
            start_capture_locked(
                rt,
                settings,
                now,
                false,
                2000.0,
                0.0,
                replay_running,
                Some((hung_app, "windowHung".into())),
            );
            return;
        }
    } else {
        rt.hung_fg_streak = 0;
    }

    // 3. System-wide automatic trigger: severe driver DPC/ISR spike (>= 4 ms) while deep trace runs
    if rt.deep_active
        && let Some((seq, spike)) = rt.dpc_ring.back().cloned()
        && seq > rt.last_dpc_auto_seq
        && spike.duration_us >= 4_000
        && now.saturating_sub(rt.last_auto_trigger_ms) >= AUTO_COOLDOWN_MS
    {
        rt.last_dpc_auto_seq = seq;
        rt.last_auto_trigger_ms = now;
        let target = rt
            .active_game
            .clone()
            .unwrap_or_else(crate::settings::detect_foreground_app_folder_name);
        start_capture_locked(
            rt,
            settings,
            now,
            false,
            (spike.duration_us as f32) / 1000.0,
            0.0,
            replay_running,
            Some((target, "driverDpc".into())),
        );
    }
}

#[cfg(windows)]
fn detect_hung_foreground_app() -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, IsHungAppWindow,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        if IsHungAppWindow(hwnd).as_bool() {
            return Some(crate::settings::detect_foreground_app_folder_name());
        }
    }
    None
}

#[cfg(not(windows))]
fn detect_hung_foreground_app() -> Option<String> {
    None
}

/// Manual hotkey mark: marks the moment the user entered gameplay (`标记进入游戏`).
/// Returns `true` if a game is active and the mark was recorded.
pub fn mark_game_entered(settings: &StutterTraceSettings) -> bool {
    if !settings.enabled {
        return false;
    }
    let Ok(mut guard) = STUTTER_STATE.lock() else {
        return false;
    };
    let rt = guard.get_or_insert_with(StutterRuntime::default);
    if rt.active_game.is_none() {
        return false;
    }
    rt.game_entered_ms = Some(now_unix_ms());
    true
}

/// Manual hotkey mark: immediately captures 60s before -> 15s after (`手动标记卡顿`).
/// Works both in games and on the general Windows desktop whenever Stutter Trace is enabled.
pub fn mark_manual_stutter(settings: &StutterTraceSettings, replay_running: bool) -> bool {
    if !settings.enabled {
        return false;
    }
    let Ok(mut guard) = STUTTER_STATE.lock() else {
        return false;
    };
    let rt = guard.get_or_insert_with(StutterRuntime::default);
    ensure_loaded(rt);
    let now = now_unix_ms();
    let peak = rt
        .frame_ring
        .iter()
        .rev()
        .take(10)
        .map(|f| f.frametime_ms)
        .fold(0.0f32, f32::max);
    let low_1 = rt
        .frame_ring
        .iter()
        .rev()
        .take(30)
        .map(|f| f.fps)
        .fold(f32::MAX, f32::min);
    let low_1 = if low_1.is_finite() && low_1 < f32::MAX {
        low_1
    } else {
        0.0
    };
    let target_override = if rt.active_game.is_none() {
        Some((
            crate::settings::detect_foreground_app_folder_name(),
            String::new(),
        ))
    } else {
        None
    };
    start_capture_locked(
        rt,
        settings,
        now,
        true,
        peak,
        low_1,
        replay_running,
        target_override,
    );
    true
}

#[allow(clippy::too_many_arguments)]
fn start_capture_locked(
    rt: &mut StutterRuntime,
    settings: &StutterTraceSettings,
    now: u64,
    manual: bool,
    peak_ft: f32,
    low_1_fps: f32,
    replay_running: bool,
    system_override: Option<(String, String)>,
) {
    let cutoff = now.saturating_sub(60_000);
    let frames: Vec<FrameSample> = rt
        .frame_ring
        .iter()
        .filter(|f| f.ts_ms >= cutoff)
        .cloned()
        .collect();
    let hw_slices: Vec<StutterHwSlice> = rt
        .hw_ring
        .iter()
        .filter(|s| s.ts_ms >= cutoff)
        .cloned()
        .collect();
    let driver_spikes: Vec<DriverDelaySpike> = rt
        .dpc_ring
        .iter()
        .filter(|(_, d)| d.ts_ms >= cutoff)
        .map(|(_, d)| d.clone())
        .collect();

    let boot_id = current_boot_id_ms();
    let since_boot_secs = now.saturating_sub(boot_id) / 1000;
    let since_launch_secs = now.saturating_sub(rt.game_launch_ms) / 1000;
    let since_game_entered_secs = rt.game_entered_ms.map(|m| now.saturating_sub(m) / 1000);

    let replay_ts_hint = if settings.link_replay_timestamp && replay_running {
        Some(format!("replay@{now}"))
    } else {
        None
    };

    let (mut causes, top_culprit_name, evidence_strength) =
        diagnose_stutter_evidence(&hw_slices, &driver_spikes, peak_ft, now);
    let (target_name, extra_cause) = match system_override {
        Some((name, cause)) => (name, (!cause.is_empty()).then_some(cause)),
        None => (
            rt.active_game
                .clone()
                .unwrap_or_else(crate::settings::detect_foreground_app_folder_name),
            None,
        ),
    };
    if let Some(c) = extra_cause
        && !causes.contains(&c)
    {
        causes.insert(0, c);
    }

    let event = StutterEvent {
        id: format!("stut-{now}"),
        triggered_ms: now,
        session_id: rt.session_id.clone(),
        game_name: target_name,
        experiment_tag: settings.experiment_tag.trim().to_string(),
        manual,
        since_boot_secs,
        since_launch_secs,
        since_game_entered_secs,
        peak_frametime_ms: peak_ft,
        low_1_fps,
        duration_ms: peak_ft.round().max(1.0) as u32,
        causes,
        top_culprit_name,
        evidence_strength,
        replay_ts_hint,
        frames,
        hw_slices,
        driver_spikes,
    };

    if let Some(prev) = rt.pending.take() {
        let snap_events = finalize_pending_locked(rt, prev);
        std::thread::spawn(move || save_events(&snap_events));
    }
    rt.pending = Some(PendingCapture {
        event,
        finish_at: std::time::Instant::now() + std::time::Duration::from_millis(POST_CAPTURE_MS),
        last_dpc_seq: rt.next_dpc_seq,
    });
}

fn finalize_pending_locked(rt: &mut StutterRuntime, mut p: PendingCapture) -> Vec<StutterEvent> {
    let had_window_hung = p.event.causes.iter().any(|c| c == "windowHung");
    let (mut causes, culprit, strength) = diagnose_stutter_evidence(
        &p.event.hw_slices,
        &p.event.driver_spikes,
        p.event.peak_frametime_ms,
        p.event.triggered_ms,
    );
    if had_window_hung && !causes.iter().any(|c| c == "windowHung") {
        causes.insert(0, "windowHung".to_owned());
    }
    p.event.causes = causes;
    p.event.top_culprit_name = culprit;
    p.event.evidence_strength = strength;

    rt.events.insert(0, p.event);
    rt.events.truncate(MAX_SAVED_EVENTS);
    rt.cached_patterns = None;
    rt.events.clone()
}

fn diagnose_stutter_evidence(
    hw_slices: &[StutterHwSlice],
    driver_spikes: &[DriverDelaySpike],
    peak_ft: f32,
    triggered_ms: u64,
) -> (Vec<String>, Option<String>, String) {
    let mut causes = Vec::new();
    let mut culprit: Option<String> = None;

    // Inspect hardware slices centered around the actual stutter (`[t-5s, t+3s]`)
    // instead of the post-capture tail 7-15s after the spike.
    let win_start = triggered_ms.saturating_sub(5_000);
    let win_end = triggered_ms.saturating_add(3_000);
    let focused: Vec<&StutterHwSlice> = hw_slices
        .iter()
        .filter(|s| s.ts_ms >= win_start && s.ts_ms <= win_end)
        .collect();
    let recent_slices: Vec<&StutterHwSlice> = if !focused.is_empty() {
        focused
    } else if hw_slices.len() > 8 {
        hw_slices[hw_slices.len() - 8..].iter().collect()
    } else {
        hw_slices.iter().collect()
    };

    if let Some(dpc) = driver_spikes.iter().max_by_key(|d| d.duration_us)
        && dpc.duration_us >= 2_000
    {
        causes.push("driverDpc".into());
        culprit = Some(dpc.module.clone());
    }

    if let Some(top_bg) = recent_slices
        .iter()
        .flat_map(|s| s.top_bg_procs.iter())
        .max_by(|a, b| {
            a.cpu_pct
                .partial_cmp(&b.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        && (top_bg.cpu_pct >= 12.0 || top_bg.disk_bps >= 30 * 1024 * 1024)
    {
        causes.push("backgroundProcess".into());
        if culprit.is_none() {
            culprit = Some(top_bg.name.clone());
        }
    }

    if recent_slices.iter().any(|s| s.disk_active_pct >= 80.0) {
        causes.push("diskLatency".into());
    }
    if recent_slices
        .iter()
        .any(|s| s.vram_pct.is_some_and(|v| v >= 94.0))
    {
        causes.push("vramPressure".into());
    }
    if recent_slices
        .iter()
        .any(|s| s.gpu_temp_c.is_some_and(|t| t >= 86.0))
    {
        causes.push("gpuThrottle".into());
    }

    let strength = if causes.len() >= 2 || (peak_ft >= 120.0 && !causes.is_empty()) {
        "strong"
    } else if !causes.is_empty() {
        "medium"
    } else {
        "weak"
    };

    (causes, culprit, strength.into())
}

/// Detects fixed-time periodic stutters across distinct runs of the same game.
pub fn analyze_periodic_patterns(events: &[StutterEvent]) -> Vec<PeriodicPattern> {
    let mut buckets: HashMap<(String, u32), Vec<&StutterEvent>> = HashMap::new();
    for ev in events {
        let rel_secs = ev.since_game_entered_secs.unwrap_or(ev.since_launch_secs);
        let minute_mark = ((rel_secs + 30) / 60) as u32;
        if minute_mark == 0 {
            continue;
        }
        buckets
            .entry((ev.game_name.clone(), minute_mark))
            .or_default()
            .push(ev);
    }

    let mut patterns = Vec::new();
    for ((game_name, minute_mark), group) in buckets {
        let mut sessions = std::collections::HashSet::new();
        let mut culprit_counts: HashMap<String, usize> = HashMap::new();
        for ev in &group {
            sessions.insert(ev.session_id.as_str());
            if let Some(ref c) = ev.top_culprit_name {
                *culprit_counts.entry(c.clone()).or_insert(0) += 1;
            }
        }
        if sessions.len() >= 2 {
            let common_culprit = culprit_counts
                .into_iter()
                .max_by_key(|(_, n)| *n)
                .map(|(name, _)| name);
            patterns.push(PeriodicPattern {
                game_name,
                minute_mark,
                occurrences: group.len(),
                distinct_sessions: sessions.len(),
                common_culprit,
            });
        }
    }
    patterns.sort_by(|a, b| b.distinct_sessions.cmp(&a.distinct_sessions));
    patterns
}

/// Starts optional admin-only Depth Driver Trace (bounded RAM ring, silent auto-stop).
pub fn start_deep_trace(minutes: u16, is_elevated: bool) -> Result<(), String> {
    if !is_elevated {
        return Err("requires_admin".into());
    }
    let Ok(mut guard) = STUTTER_STATE.lock() else {
        return Err("lock_error".into());
    };
    let rt = guard.get_or_insert_with(StutterRuntime::default);
    stop_deep_trace_locked(rt);

    #[cfg(windows)]
    {
        refresh_kernel_driver_map();
        if let Err(err) = start_depth_dpc_etw_session() {
            rt.deep_error = Some(err.clone());
            return Err(err);
        }
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    let generation = DEEP_TRACE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let now = now_unix_ms();
    rt.deep_active = true;
    DEEP_TRACE_ACTIVE.store(true, Ordering::Release);
    rt.deep_unlimited = minutes == 0;
    rt.deep_end_ms = if minutes == 0 {
        None
    } else {
        Some(now.saturating_add(u64::from(minutes.clamp(10, 180)) * 60_000))
    };
    rt.deep_stop_flag = Some(stop_flag.clone());
    rt.deep_error = None;

    // Spawn lightweight bounded DPC/ISR consumer thread (native Win11 system logger ETW).
    if let Err(err) = std::thread::Builder::new()
        .name("alcor-deep-dpc".into())
        .spawn(move || {
            alcor_core::qos::apply_background_eco_qos();
            run_depth_dpc_session(stop_flag, generation);
        })
    {
        stop_deep_trace_locked(rt);
        return Err(format!("spawn deep-dpc worker failed: {err}"));
    }

    Ok(())
}

pub fn stop_deep_trace() {
    let pending_save = if let Ok(mut guard) = STUTTER_STATE.lock() {
        if let Some(ref mut rt) = *guard {
            stop_deep_trace_locked(rt);
            rt.pending.take().map(|p| finalize_pending_locked(rt, p))
        } else {
            None
        }
    } else {
        None
    };
    if let Some(events) = pending_save {
        save_events(&events);
    }
}

fn stop_deep_trace_locked(rt: &mut StutterRuntime) {
    DEEP_TRACE_GEN.fetch_add(1, Ordering::AcqRel);
    if let Some(flag) = rt.deep_stop_flag.take() {
        flag.store(true, Ordering::Release);
    }
    rt.deep_active = false;
    rt.deep_end_ms = None;
    DEEP_TRACE_ACTIVE.store(false, Ordering::Release);
    #[cfg(windows)]
    stop_depth_dpc_etw_session();
}

#[cfg(windows)]
const DEEP_DPC_SESSION_NAME: &str = "AlcorDeepDpcSession";
#[cfg(windows)]
const DPC_SPIKE_THRESHOLD_US: u32 = 2_000;

#[cfg(windows)]
fn enable_system_profile_privilege() {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        SE_SYSTEM_PROFILE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .is_err()
        {
            return;
        }
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(None, SE_SYSTEM_PROFILE_NAME, &mut luid).is_ok() {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            let _ = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
        }
        let _ = CloseHandle(token);
    }
}

#[cfg(windows)]
fn stop_depth_dpc_etw_session() {
    use windows::Win32::System::Diagnostics::Etw::{
        CONTROLTRACE_HANDLE, ControlTraceW, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
    };
    use windows::core::PCWSTR;

    let name_w: Vec<u16> = DEEP_DPC_SESSION_NAME
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let name_room = name_w.len().max(1024) * 2;
    let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() + name_room;
    let mut raw = vec![0u64; props_size.div_ceil(8)];
    unsafe {
        let props = &mut *(raw.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>());
        props.Wnode.BufferSize = props_size as u32;
        props.LoggerNameOffset = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() as u32;
        let _ = ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(name_w.as_ptr()),
            props,
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

static KERNEL_DRIVERS: OnceLock<RwLock<Vec<(u64, String)>>> = OnceLock::new();

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32EnumDeviceDrivers(
        image_base: *mut *mut core::ffi::c_void,
        cb: u32,
        needed: *mut u32,
    ) -> i32;
    fn K32GetDeviceDriverBaseNameW(
        image_base: *mut core::ffi::c_void,
        base_name: *mut u16,
        size: u32,
    ) -> u32;
}

/// Refreshes the cached sorted list of loaded kernel driver base addresses so
/// real-time ETW DPC/ISR callbacks resolve addresses to `.sys` names with zero syscalls.
#[cfg(windows)]
fn refresh_kernel_driver_map() {
    let mut needed = 0u32;
    let ok = unsafe { K32EnumDeviceDrivers(std::ptr::null_mut(), 0, &mut needed) };
    if ok == 0 || needed == 0 {
        return;
    }
    let count = ((needed as usize) / std::mem::size_of::<*mut core::ffi::c_void>()).min(4096);
    let mut bases = vec![std::ptr::null_mut::<core::ffi::c_void>(); count + 32];
    let cb = (bases.len() * std::mem::size_of::<*mut core::ffi::c_void>()) as u32;
    let mut actual = 0u32;
    if unsafe { K32EnumDeviceDrivers(bases.as_mut_ptr(), cb, &mut actual) } == 0 {
        return;
    }
    let got = ((actual as usize) / std::mem::size_of::<*mut core::ffi::c_void>()).min(bases.len());
    let mut entries = Vec::with_capacity(got);
    let mut name_buf = [0u16; 260];
    for &base in &bases[..got] {
        if base.is_null() {
            continue;
        }
        let len = unsafe {
            K32GetDeviceDriverBaseNameW(base, name_buf.as_mut_ptr(), name_buf.len() as u32)
        } as usize;
        if len > 0 && len <= name_buf.len() {
            let name = String::from_utf16_lossy(&name_buf[..len]);
            entries.push((base as u64, name));
        }
    }
    entries.sort_unstable_by_key(|(addr, _)| *addr);
    let lock = KERNEL_DRIVERS.get_or_init(|| RwLock::new(Vec::new()));
    if let Ok(mut w) = lock.write() {
        *w = entries;
    }
}

fn resolve_kernel_module_in(table: &[(u64, String)], addr: u64) -> String {
    const MAX_DRIVER_IMAGE_SPAN: u64 = 64 * 1024 * 1024;
    let idx = table.partition_point(|&(base, _)| base <= addr);
    if idx > 0 {
        let (base, ref name) = table[idx - 1];
        let offset = addr.saturating_sub(base);
        if offset < MAX_DRIVER_IMAGE_SPAN {
            return format!("{name}+0x{offset:X}");
        }
    }
    format!("0x{addr:016X}")
}

#[cfg(windows)]
fn resolve_kernel_module(addr: u64) -> String {
    if let Some(lock) = KERNEL_DRIVERS.get()
        && let Ok(table) = lock.read()
    {
        return resolve_kernel_module_in(&table, addr);
    }
    format!("0x{addr:016X}")
}

#[cfg(windows)]
fn qpc_freq_us() -> f64 {
    static FREQ: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *FREQ.get_or_init(|| unsafe {
        let mut f = 0i64;
        let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut f);
        if f > 0 { f as f64 / 1_000_000.0 } else { 10.0 }
    })
}

#[cfg(windows)]
unsafe extern "system" fn depth_dpc_event_cb(
    record: *mut windows::Win32::System::Diagnostics::Etw::EVENT_RECORD,
) {
    // PerfInfo GUID {CE1DBFCA-4862-411A-ABEC-E4F0DFCD1D5A}
    // Classic kernel PerfInfo DPC opcodes: 66 (ThreadedDPC), 68 (DPC), 69 (TimerDPC); ISR: 67.
    const PERFINFO_GUID: windows::core::GUID =
        windows::core::GUID::from_u128(0xce1dbfca_4862_411a_abec_e4f0dfcd1d5a);
    if record.is_null() {
        return;
    }
    let rec = unsafe { &*record };
    let hdr = &rec.EventHeader;
    if hdr.ProviderId != PERFINFO_GUID {
        return;
    }
    let opcode = hdr.EventDescriptor.Opcode;
    let kind = match opcode {
        66 | 68 | 69 => "DPC",
        67 => "ISR",
        _ => return,
    };
    if rec.UserData.is_null() || rec.UserDataLength < 16 {
        return;
    }
    // Payload layout (64-bit Windows): InitialTime (i64 QPC @ 0), Routine (u64 @ 8).
    let raw = unsafe { std::slice::from_raw_parts(rec.UserData as *const u8, 16) };
    let initial_qpc = i64::from_le_bytes(raw[0..8].try_into().unwrap_or([0; 8]));
    let routine = u64::from_le_bytes(raw[8..16].try_into().unwrap_or([0; 8]));
    let end_qpc = hdr.TimeStamp;
    if end_qpc <= initial_qpc {
        return;
    }
    let dur_us = ((end_qpc - initial_qpc) as f64 / qpc_freq_us()).round() as u32;
    if dur_us < DPC_SPIKE_THRESHOLD_US {
        return;
    }
    push_driver_spike(DriverDelaySpike {
        ts_ms: now_unix_ms(),
        kind: kind.to_string(),
        duration_us: dur_us,
        module: resolve_kernel_module(routine),
    });
}

#[cfg(windows)]
fn start_depth_dpc_etw_session() -> Result<(), String> {
    use windows::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_NO_SYSTEM_RESOURCES, ERROR_SUCCESS,
    };
    use windows::Win32::System::Com::CoCreateGuid;
    use windows::Win32::System::Diagnostics::Etw::{
        CONTROLTRACE_HANDLE, EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_TRACE_FLAG,
        EVENT_TRACE_FLAG_DPC, EVENT_TRACE_FLAG_INTERRUPT, EVENT_TRACE_PROPERTIES,
        EVENT_TRACE_REAL_TIME_MODE, EVENT_TRACE_SYSTEM_LOGGER_MODE, EnableTraceEx2, StartTraceW,
        TRACE_LEVEL_INFORMATION, WNODE_FLAG_TRACED_GUID,
    };
    use windows::core::{GUID, PCWSTR};

    // Windows 10/11 SystemInterruptProvider {D4BBEE17-B545-4888-858B-744169015B25}
    // Keywords: 0x20 (DPC) | 0x40 (ISR)
    const SYSTEM_INTERRUPT_PROVIDER_GUID: GUID =
        GUID::from_u128(0xd4bbee17_b545_4888_858b_744169015b25);
    const KW_DPC_ISR: u64 = 0x20 | 0x40;

    enable_system_profile_privilege();
    stop_depth_dpc_etw_session();

    let name_w: Vec<u16> = DEEP_DPC_SESSION_NAME
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // Reserve >= 1024 WCHARs for ETW logger name copy-back (matches `net_process.rs`).
    let name_room = name_w.len().max(1024) * 2;
    let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() + name_room;
    let session_guid = unsafe { CoCreateGuid() }.unwrap_or_else(|_| GUID::zeroed());

    let init_props = |raw: &mut Vec<u64>, enable_flags: EVENT_TRACE_FLAG| {
        raw.fill(0);
        let props = unsafe { &mut *(raw.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>()) };
        props.Wnode.BufferSize = props_size as u32;
        props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        props.Wnode.ClientContext = 1; // QPC clock
        props.Wnode.Guid = session_guid;
        props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE | EVENT_TRACE_SYSTEM_LOGGER_MODE;
        props.EnableFlags = enable_flags;
        props.BufferSize = 64;
        // Let ETW size min/max buffers automatically for high-core-count CPUs
        // instead of capping MaximumBuffers at 8 (which starves >8-thread systems).
        props.MinimumBuffers = 0;
        props.MaximumBuffers = 0;
        props.FlushTimer = 1;
        props.LoggerNameOffset = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() as u32;
    };

    let try_start = |enable_flags: EVENT_TRACE_FLAG| -> Result<CONTROLTRACE_HANDLE, windows::Win32::Foundation::WIN32_ERROR> {
        let mut raw = vec![0u64; props_size.div_ceil(8)];
        init_props(&mut raw, enable_flags);
        let mut handle = CONTROLTRACE_HANDLE::default();
        let mut err = unsafe {
            StartTraceW(
                &mut handle,
                PCWSTR(name_w.as_ptr()),
                raw.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>(),
            )
        };
        if err == ERROR_ALREADY_EXISTS {
            stop_depth_dpc_etw_session();
            init_props(&mut raw, enable_flags);
            handle = CONTROLTRACE_HANDLE::default();
            err = unsafe {
                StartTraceW(
                    &mut handle,
                    PCWSTR(name_w.as_ptr()),
                    raw.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>(),
                )
            };
        }
        if err == ERROR_SUCCESS {
            Ok(handle)
        } else {
            Err(err)
        }
    };

    // Primary path: dedicated private System Logger with classic DPC/ISR flags.
    let first_err = match try_start(EVENT_TRACE_FLAG_DPC | EVENT_TRACE_FLAG_INTERRUPT) {
        Ok(_) => return Ok(()),
        Err(e) => e,
    };

    // Fallback path: start private System Logger with EnableFlags=0 and attach
    // SystemInterruptProvider via EnableTraceEx2 (handles stricter Win11 builds).
    if let Ok(handle) = try_start(EVENT_TRACE_FLAG(0)) {
        let en = unsafe {
            EnableTraceEx2(
                handle,
                &SYSTEM_INTERRUPT_PROVIDER_GUID,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                KW_DPC_ISR,
                0,
                0,
                None,
            )
        };
        if en == ERROR_SUCCESS {
            return Ok(());
        }
        stop_depth_dpc_etw_session();
    }

    if first_err == ERROR_NO_SYSTEM_RESOURCES {
        Err("etw_slots_full".into())
    } else if first_err == ERROR_ACCESS_DENIED {
        Err("etw_access_denied".into())
    } else {
        Err(format!("etw_failed:{}", first_err.0))
    }
}

#[cfg(windows)]
fn run_depth_dpc_session(stop_flag: Arc<AtomicBool>, generation: u64) {
    use windows::Win32::System::Diagnostics::Etw::{
        CloseTrace, EVENT_TRACE_LOGFILEW, OpenTraceW, PROCESS_TRACE_MODE_EVENT_RECORD,
        PROCESS_TRACE_MODE_REAL_TIME, ProcessTrace,
    };
    use windows::core::PWSTR;

    if stop_flag.load(Ordering::Acquire) || DEEP_TRACE_GEN.load(Ordering::Acquire) != generation {
        return;
    }

    let mut name_w: Vec<u16> = DEEP_DPC_SESSION_NAME
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut open_failed = false;

    // Drain real-time DPC/ISR events synchronously via ProcessTrace (0 polling sleeps;
    // unblocks immediately when `stop_depth_dpc_etw_session()` stops the ETW session).
    unsafe {
        let mut logfile = EVENT_TRACE_LOGFILEW::default();
        logfile.LoggerName = PWSTR(name_w.as_mut_ptr());
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(depth_dpc_event_cb);

        let trace_h = OpenTraceW(&mut logfile);
        if trace_h.Value != u64::MAX {
            let handles = [trace_h];
            let _ = ProcessTrace(&handles, None, None);
            let _ = CloseTrace(trace_h);
        } else {
            open_failed = true;
        }
    }
    // Lock STUTTER_STATE BEFORE comparing DEEP_TRACE_GEN so a concurrent start_deep_trace
    // cannot interleave and have its newly started ETW session killed by this exiting thread.
    if let Ok(mut guard) = STUTTER_STATE.lock() {
        if DEEP_TRACE_GEN.load(Ordering::Acquire) == generation {
            stop_depth_dpc_etw_session();
            if let Some(ref mut rt) = *guard {
                rt.deep_active = false;
                rt.deep_end_ms = None;
                if open_failed && !stop_flag.load(Ordering::Acquire) {
                    rt.deep_error = Some("etw_open_failed".into());
                }
            }
            DEEP_TRACE_ACTIVE.store(false, Ordering::Release);
        }
    }
}

#[cfg(not(windows))]
fn run_depth_dpc_session(stop_flag: Arc<AtomicBool>, _generation: u64) {
    while !stop_flag.load(Ordering::Acquire) {
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

pub fn push_driver_spike(spike: DriverDelaySpike) {
    if let Ok(mut guard) = STUTTER_STATE.lock() {
        if let Some(ref mut rt) = *guard {
            if rt.dpc_ring.len() >= RING_DPC_CAPACITY {
                rt.dpc_ring.pop_front();
            }
            rt.next_dpc_seq = rt.next_dpc_seq.wrapping_add(1);
            let seq = rt.next_dpc_seq;
            rt.dpc_ring.push_back((seq, spike));
        }
    }
}

pub fn clear_all_events() {
    let _ = fs::remove_file(events_path());
    if let Ok(mut guard) = STUTTER_STATE.lock() {
        if let Some(ref mut rt) = *guard {
            rt.events.clear();
            rt.cached_patterns = None;
            rt.pending = None;
        }
    }
}

pub fn overview(enabled: bool, is_elevated: bool) -> StutterTraceOverview {
    let now = now_unix_ms();
    if let Ok(mut guard) = STUTTER_STATE.lock() {
        let rt = guard.get_or_insert_with(StutterRuntime::default);
        ensure_loaded(rt);
        if rt.deep_active
            && let Some(end) = rt.deep_end_ms
            && now >= end
        {
            stop_deep_trace_locked(rt);
        }
        let remaining_secs = if rt.deep_active {
            rt.deep_end_ms.map(|end| end.saturating_sub(now) / 1000)
        } else {
            None
        };
        let patterns = rt
            .cached_patterns
            .get_or_insert_with(|| analyze_periodic_patterns(&rt.events))
            .clone();
        StutterTraceOverview {
            enabled,
            system_active: rt.system_active,
            active_game: rt.active_game.clone(),
            game_entered_marked: rt.game_entered_ms.is_some(),
            deep_trace: DeepTraceStatus {
                active: rt.deep_active,
                requires_admin: !is_elevated,
                remaining_secs,
                unlimited: rt.deep_unlimited,
                spike_count: rt.dpc_ring.len(),
                last_error: rt.deep_error.clone(),
            },
            events: rt.events.clone(),
            patterns,
        }
    } else {
        StutterTraceOverview::default()
    }
}

fn snapshot_dpc_ring() -> Vec<DriverDelaySpike> {
    STUTTER_STATE
        .lock()
        .ok()
        .and_then(|g| {
            g.as_ref()
                .map(|rt| rt.dpc_ring.iter().map(|(_, d)| d.clone()).collect())
        })
        .unwrap_or_default()
}

fn summarize_driver_spikes(spikes: &[DriverDelaySpike]) -> Vec<serde_json::Value> {
    let mut by_driver: HashMap<&str, (usize, u32, u64)> = HashMap::new();
    for s in spikes {
        let drv = s.module.split('+').next().unwrap_or(s.module.as_str());
        let entry = by_driver.entry(drv).or_insert((0, 0, 0));
        entry.0 += 1;
        entry.1 = entry.1.max(s.duration_us);
        entry.2 = entry.2.saturating_add(u64::from(s.duration_us));
    }
    let mut list: Vec<_> = by_driver.into_iter().collect();
    list.sort_unstable_by(|a, b| b.1.1.cmp(&a.1.1).then_with(|| b.1.0.cmp(&a.1.0)));
    list.into_iter()
        .take(16)
        .map(|(driver, (count, max_us, total_us))| {
            serde_json::json!({
                "driver": driver,
                "spikeCount": count,
                "maxDurationUs": max_us,
                "totalDurationUs": total_us,
            })
        })
        .collect()
}

pub fn estimate_export_sizes(opts: DiagnosticExportOptions) -> DiagnosticSizeEstimate {
    let telemetry_bytes = if opts.include_telemetry {
        fs::metadata(events_path())
            .map(|m| m.len().max(1024))
            .unwrap_or(1024)
    } else {
        0
    };
    let config_bytes = if opts.include_config { 2048 } else { 0 };
    let dpc_count = STUTTER_STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|rt| rt.dpc_ring.len() as u64))
        .unwrap_or(0);
    let events_bytes = if opts.include_events {
        12 * 1024 + dpc_count * 120
    } else {
        0
    };
    let minidump_bytes = if opts.include_minidump { 2048 } else { 0 };
    let ai_prompt_bytes = if opts.include_ai_prompt {
        ai_stutter_analysis_prompt().len() as u64
    } else {
        0
    };
    let self_diag_bytes = if opts.include_self_diag { 1024 } else { 0 };
    let total_bytes = telemetry_bytes
        + config_bytes
        + events_bytes
        + minidump_bytes
        + ai_prompt_bytes
        + self_diag_bytes;
    DiagnosticSizeEstimate {
        telemetry_bytes,
        config_bytes,
        events_bytes,
        minidump_bytes,
        ai_prompt_bytes,
        self_diag_bytes,
        total_bytes,
    }
}

pub fn export_stutter_zip(
    out_path: &Path,
    opts: DiagnosticExportOptions,
    game_filter: Option<&str>,
    active_leaks: &[alcor_core::leaks::Leak],
    compressor: Option<fn(&[u8]) -> Vec<u8>>,
) -> Result<usize, String> {
    let ov = overview(true, alcor_core::privilege::is_elevated());
    let filtered: Vec<StutterEvent> = ov
        .events
        .into_iter()
        .filter(|e| {
            game_filter
                .filter(|g| !g.is_empty())
                .is_none_or(|g| e.game_name.eq_ignore_ascii_case(g))
        })
        .collect();
    let patterns = analyze_periodic_patterns(&filtered);

    let mut zb = ZipBuilder::new(compressor);
    if opts.include_telemetry {
        let payload = serde_json::json!({
            "generator": "Alcor Game Stutter Trace",
            "exportedAtMs": now_unix_ms(),
            "eventCount": filtered.len(),
            "periodicPatterns": patterns,
            "events": filtered,
        });
        zb.add_sanitized_text(
            "stutter_events.json",
            &serde_json::to_string_pretty(&payload).unwrap_or_default(),
        );
    }
    if opts.include_config {
        zb.add_sanitized_text(
            "config_snapshot.json",
            &serde_json::to_string_pretty(&collect_hardware_inventory()).unwrap_or_default(),
        );
    }
    if opts.include_events {
        let spikes = snapshot_dpc_ring();
        let top_drivers = summarize_driver_spikes(&spikes);
        let deep_payload = serde_json::json!({
            "exportedAtMs": now_unix_ms(),
            "deepTraceStatus": ov.deep_trace,
            "totalSpikes": spikes.len(),
            "topDrivers": top_drivers,
            "spikes": spikes,
        });
        zb.add_sanitized_text(
            "deep_driver_spikes.json",
            &serde_json::to_string_pretty(&deep_payload).unwrap_or_default(),
        );
        let evs = query_recent_windows_fault_events(now_unix_ms().saturating_sub(24 * 3600 * 1000));
        zb.add_sanitized_text(
            "windows_events.json",
            &serde_json::to_string_pretty(&evs).unwrap_or_default(),
        );
    }
    if opts.include_minidump {
        let dumps = scan_recent_minidumps(0);
        zb.add_sanitized_text(
            "minidumps_index.json",
            &serde_json::to_string_pretty(&dumps).unwrap_or_default(),
        );
    }
    if opts.include_ai_prompt {
        zb.add_sanitized_text("AI_Prompt.txt", &ai_stutter_analysis_prompt());
    }
    if opts.include_self_diag {
        let diag = serde_json::json!({
            "activeGame": ov.active_game,
            "deepTrace": ov.deep_trace,
        });
        zb.add_sanitized_text(
            "self_diagnostics.json",
            &serde_json::to_string_pretty(&diag).unwrap_or_default(),
        );
        let leaks_report = serde_json::json!({
            "exportedAtMs": now_unix_ms(),
            "activeLeaks": active_leaks,
            "topNonpagedPoolTags": alcor_core::leaks::top_nonpaged_pool_tags(8),
        });
        zb.add_sanitized_text(
            "resource_leaks.json",
            &serde_json::to_string_pretty(&leaks_report).unwrap_or_default(),
        );
    }
    zb.write_to_file(out_path).map_err(|e| e.to_string())
}

pub fn mcp_summary() -> serde_json::Value {
    let ov = overview(true, alcor_core::privilege::is_elevated());
    serde_json::json!({
        "activeGame": ov.active_game,
        "deepTrace": ov.deep_trace,
        "periodicPatterns": ov.patterns,
        "recentEvents": ov.events.into_iter().take(15).map(|e| serde_json::json!({
            "id": e.id,
            "gameName": e.game_name,
            "experimentTag": e.experiment_tag,
            "manual": e.manual,
            "sinceBootSecs": e.since_boot_secs,
            "sinceLaunchSecs": e.since_launch_secs,
            "sinceGameEnteredSecs": e.since_game_entered_secs,
            "peakFrametimeMs": e.peak_frametime_ms,
            "low1Fps": e.low_1_fps,
            "causes": e.causes,
            "topCulprit": e.top_culprit_name,
            "evidenceStrength": e.evidence_strength,
            "replayTsHint": e.replay_ts_hint,
        })).collect::<Vec<_>>(),
    })
}

pub fn ai_stutter_analysis_prompt() -> String {
    alcor_core::i18n::text("stutterTrace.aiPrompt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periodic_pattern_detects_fixed_minute_stutter_across_sessions() {
        let mk = |sess: &str, secs: u64, culprit: &str| StutterEvent {
            id: format!("id-{sess}-{secs}"),
            triggered_ms: 1000,
            session_id: sess.into(),
            game_name: "League of Legends.exe".into(),
            experiment_tag: "原始设置".into(),
            manual: false,
            since_boot_secs: 600,
            since_launch_secs: secs + 30,
            since_game_entered_secs: Some(secs),
            peak_frametime_ms: 180.0,
            low_1_fps: 22.0,
            duration_ms: 180,
            causes: vec!["backgroundProcess".into()],
            top_culprit_name: Some(culprit.into()),
            evidence_strength: "strong".into(),
            replay_ts_hint: None,
            frames: vec![],
            hw_slices: vec![],
            driver_spikes: vec![],
        };
        let events = vec![
            mk("s1", 118, "Updater.exe"),
            mk("s2", 124, "Updater.exe"),
            mk("s3", 121, "Updater.exe"),
        ];
        let patterns = analyze_periodic_patterns(&events);
        assert_eq!(patterns.len(), 1);
        assert_eq!(patterns[0].minute_mark, 2);
        assert_eq!(patterns[0].distinct_sessions, 3);
        assert_eq!(patterns[0].common_culprit.as_deref(), Some("Updater.exe"));
    }

    #[test]
    fn disabled_ingest_tick_stays_zero_overhead_without_allocating_runtime() {
        STUTTER_SESSION_ACTIVE.store(false, Ordering::Release);
        DEEP_TRACE_ACTIVE.store(false, Ordering::Release);
        if let Ok(mut g) = STUTTER_STATE.lock() {
            *g = None;
        }
        let cfg = StutterTraceSettings {
            enabled: false,
            ..StutterTraceSettings::default()
        };
        ingest_tick(
            &cfg,
            &Snapshot::default(),
            Some("ContosoGame.exe"),
            Some(120.0),
            Some(90.0),
            Some(8.3),
            false,
        );
        assert!(STUTTER_STATE.lock().unwrap().is_none());
    }

    #[test]
    fn resolves_kernel_driver_addresses_and_summarizes_spikes() {
        let table = vec![
            (0xFFFF_F800_0100_0000, "ntoskrnl.exe".to_owned()),
            (0xFFFF_F803_4A00_0000, "nvlddmkm.sys".to_owned()),
        ];
        assert_eq!(
            resolve_kernel_module_in(&table, 0xFFFF_F803_4A00_1234),
            "nvlddmkm.sys+0x1234"
        );
        assert_eq!(
            resolve_kernel_module_in(&table, 0x0000_0000_0001_0000),
            "0x0000000000010000"
        );
        let spikes = vec![
            DriverDelaySpike {
                ts_ms: 1,
                kind: "DPC".into(),
                duration_us: 3200,
                module: "nvlddmkm.sys+0x10".into(),
            },
            DriverDelaySpike {
                ts_ms: 2,
                kind: "DPC".into(),
                duration_us: 5800,
                module: "nvlddmkm.sys+0x20".into(),
            },
            DriverDelaySpike {
                ts_ms: 3,
                kind: "ISR".into(),
                duration_us: 2500,
                module: "ndis.sys+0x8".into(),
            },
        ];
        let summary = summarize_driver_spikes(&spikes);
        assert_eq!(summary[0]["driver"], "nvlddmkm.sys");
        assert_eq!(summary[0]["spikeCount"], 2);
        assert_eq!(summary[0]["maxDurationUs"], 5800);
        assert_eq!(summary[1]["driver"], "ndis.sys");
    }
}
