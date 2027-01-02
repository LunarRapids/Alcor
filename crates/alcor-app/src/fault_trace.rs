//! System Fault Trace (`系统 → 故障追踪`) engine:
//! - Bounded rolling ring log strictly inside `<alcor.exe dir>\data\fault-trace\`.
//! - Boot ID + heartbeat + Windows Event Log (`Kernel-Power 41`, `EventLog 6008`,
//!   `BugCheck`, `Display 4101` TDR, `WHEA-Logger`, `disk`/`stornvme`) correlation to
//!   distinguish system hard-freezes/unexpected reboots from app exits and lock the
//!   pre-crash evidence automatically.
//! - Boot configuration snapshots & change diffing.
//! - Sanitized ZIP diagnostic pack export with optional embedded AI investigation prompt.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use alcor_core::Snapshot;
use alcor_core::hardware::{HardwareInventory, collect_hardware_inventory};
use serde::{Deserialize, Serialize};

use crate::settings::{FaultTraceSettings, fault_trace_dir};
use crate::zip_writer::{ZipBuilder, sanitize_user_paths};

const MAX_LOCKED_INCIDENTS: usize = 16;
const MAX_CONFIG_SNAPSHOTS: usize = 16;
const MAX_MINIDUMP_ATTACH_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MINIDUMPS_PER_ZIP: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultSample {
    pub ts_ms: u64,
    pub cpu_pct: f32,
    pub cpu_temp_c: Option<f32>,
    pub cpu_clock_mhz: Option<f32>,
    pub cpu_power_w: Option<f32>,
    pub gpu_pct: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub gpu_vram_pct: Option<f32>,
    pub gpu_power_w: Option<f32>,
    pub mem_pct: f32,
    pub commit_pct: f32,
    pub disk_active_pct: f32,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    pub active_game: Option<String>,
    pub top_procs: Vec<FaultProcItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultProcItem {
    pub name: String,
    pub pid: u32,
    pub cpu_pct: f32,
    pub mem_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FaultHeartbeat {
    pub boot_id_ms: u64,
    pub last_tick_ms: u64,
    pub clean_shutdown: bool,
    pub interval_secs: u8,
    pub sample_count: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsFaultEvent {
    pub ts_ms: u64,
    pub channel: String,
    pub provider: String,
    pub event_id: u32,
    pub level: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MinidumpMeta {
    pub file_name: String,
    pub full_path: String,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSnapshot {
    pub captured_ms: u64,
    pub boot_id_ms: u64,
    pub cpu_name: String,
    pub gpus: Vec<String>,
    pub disks: Vec<String>,
    pub inventory: HardwareInventory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigDiffItem {
    pub field: String,
    pub previous: String,
    pub current: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultIncident {
    pub id: String,
    pub detected_ms: u64,
    pub last_sample_ms: u64,
    /// `"abnormalShutdown"` | `"bsod"` | `"driverReset"` | `"hardwareError"` | `"manual"`
    pub kind: String,
    pub summary: String,
    pub unread: bool,
    pub sample_count: usize,
    pub events: Vec<WindowsFaultEvent>,
    pub minidumps: Vec<MinidumpMeta>,
    pub config_diff: Vec<ConfigDiffItem>,
    pub ring_excerpt_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FaultTraceOverview {
    pub enabled: bool,
    pub recording: bool,
    pub has_unread_incident: bool,
    pub ring_bytes: u64,
    pub sample_count: u64,
    pub last_sample_ms: u64,
    pub config_diff: Vec<ConfigDiffItem>,
    pub latest_config_ms: u64,
    pub incidents: Vec<FaultIncident>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticExportOptions {
    pub include_telemetry: bool,
    pub include_config: bool,
    pub include_events: bool,
    pub include_minidump: bool,
    pub include_ai_prompt: bool,
    pub include_self_diag: bool,
}

impl Default for DiagnosticExportOptions {
    fn default() -> Self {
        Self {
            include_telemetry: true,
            include_config: true,
            include_events: true,
            include_minidump: true,
            include_ai_prompt: true,
            include_self_diag: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticSizeEstimate {
    pub telemetry_bytes: u64,
    pub config_bytes: u64,
    pub events_bytes: u64,
    pub minidump_bytes: u64,
    pub ai_prompt_bytes: u64,
    pub self_diag_bytes: u64,
    pub total_bytes: u64,
}

struct RuntimeState {
    initialized: bool,
    disk_loaded: bool,
    last_write_ms: u64,
    sample_count: u64,
    last_error: Option<String>,
    ring_bytes_cached: u64,
    ring_bytes_checked_at: Option<std::time::Instant>,
    incidents: Vec<FaultIncident>,
    snapshots: Vec<ConfigSnapshot>,
    config_diff: Vec<ConfigDiffItem>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            initialized: false,
            disk_loaded: false,
            last_write_ms: 0,
            sample_count: 0,
            last_error: None,
            ring_bytes_cached: 0,
            ring_bytes_checked_at: None,
            incidents: Vec::new(),
            snapshots: Vec::new(),
            config_diff: Vec::new(),
        }
    }
}

static FAULT_STATE: Mutex<Option<RuntimeState>> = Mutex::new(None);
static HEARTBEAT_IO_LOCK: Mutex<()> = Mutex::new(());
static SHUTTING_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ATOMIC_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(windows)]
pub fn current_boot_id_ms() -> u64 {
    let uptime_ms = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    now_unix_ms().saturating_sub(uptime_ms)
}

#[cfg(not(windows))]
pub fn current_boot_id_ms() -> u64 {
    0
}

fn incidents_dir(root: &Path) -> PathBuf {
    root.join("incidents")
}

fn ring_path(root: &Path) -> PathBuf {
    root.join("ring.jsonl")
}

fn ring_prev_path(root: &Path) -> PathBuf {
    root.join("ring.prev.jsonl")
}

fn heartbeat_path(root: &Path) -> PathBuf {
    root.join("heartbeat.json")
}

fn snapshots_path(root: &Path) -> PathBuf {
    root.join("config_snapshots.json")
}

fn incidents_index_path(root: &Path) -> PathBuf {
    root.join("incidents.json")
}

fn write_file_atomic(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("fault"));
    tmp_name.push(format!(".{pid}.{seq}.tmp"));
    let tmp = path.with_file_name(tmp_name);
    let written = fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if written.is_ok() {
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

fn is_safe_incident_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn resolve_safe_excerpt_path(root: &Path, rel: &str) -> Option<PathBuf> {
    let trimmed = rel.trim();
    let rest = trimmed
        .strip_prefix("incidents/")
        .or_else(|| trimmed.strip_prefix("incidents\\"))?;
    let stem = rest.strip_suffix(".jsonl")?;
    if !is_safe_incident_id(stem) {
        return None;
    }
    Some(incidents_dir(root).join(format!("{stem}.jsonl")))
}

fn load_incidents(root: &Path) -> Vec<FaultIncident> {
    fs::read_to_string(incidents_index_path(root))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_incidents(root: &Path, incidents: &[FaultIncident]) {
    if let Ok(json) = serde_json::to_string_pretty(incidents) {
        write_file_atomic(&incidents_index_path(root), json.as_bytes());
    }
}

fn load_snapshots(root: &Path) -> Vec<ConfigSnapshot> {
    fs::read_to_string(snapshots_path(root))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_snapshots(root: &Path, snaps: &[ConfigSnapshot]) {
    if let Ok(json) = serde_json::to_string_pretty(snaps) {
        write_file_atomic(&snapshots_path(root), json.as_bytes());
    }
}

fn write_heartbeat(root: &Path, hb: &FaultHeartbeat) {
    if let Ok(json) = serde_json::to_string(hb) {
        write_file_atomic(&heartbeat_path(root), json.as_bytes());
    }
}

/// Computes human-readable field diffs between two boot config snapshots.
pub fn diff_config_snapshots(prev: &ConfigSnapshot, cur: &ConfigSnapshot) -> Vec<ConfigDiffItem> {
    let mut diffs = Vec::new();
    let mut push = |field: &str, a: &str, b: &str| {
        if a.trim() != b.trim() && (!a.trim().is_empty() || !b.trim().is_empty()) {
            diffs.push(ConfigDiffItem {
                field: field.to_string(),
                previous: a.trim().to_string(),
                current: b.trim().to_string(),
            });
        }
    };
    push("CPU", &prev.cpu_name, &cur.cpu_name);
    push(
        "BIOS",
        &prev.inventory.bios_version,
        &cur.inventory.bios_version,
    );
    push("OS", &prev.inventory.os_detail, &cur.inventory.os_detail);
    push(
        "PowerPlan",
        &prev.inventory.power_plan,
        &cur.inventory.power_plan,
    );
    if prev.inventory.hags_enabled != cur.inventory.hags_enabled {
        let fmt_bool = |v: Option<bool>| match v {
            Some(true) => "on",
            Some(false) => "off",
            None => "-",
        };
        push(
            "HAGS",
            fmt_bool(prev.inventory.hags_enabled),
            fmt_bool(cur.inventory.hags_enabled),
        );
    }
    let prev_drv = prev.inventory.gpu_drivers.join("; ");
    let cur_drv = cur.inventory.gpu_drivers.join("; ");
    push("GpuDriver", &prev_drv, &cur_drv);
    let prev_mem = prev.inventory.memory_modules.join("; ");
    let cur_mem = cur.inventory.memory_modules.join("; ");
    push("Memory", &prev_mem, &cur_mem);
    let prev_mon = prev.inventory.monitors.join("; ");
    let cur_mon = cur.inventory.monitors.join("; ");
    push("Monitors", &prev_mon, &cur_mon);
    diffs
}

/// Initializes Fault Trace on app startup (called once asynchronously when needed or enabled).
/// Checks previous heartbeat to detect unexpected reboot / hard freeze and locks evidence.
pub fn init_startup(settings: &FaultTraceSettings, snapshot: Option<&Snapshot>) {
    let root = fault_trace_dir();
    if !settings.enabled && !root.exists() {
        // Leave `initialized = false` so enabling Fault Trace later in the same session
        // captures a fresh boot ConfigSnapshot baseline immediately.
        return;
    }
    let boot_id = current_boot_id_ms();
    let now = now_unix_ms();

    let mut incidents = load_incidents(&root);
    let mut snapshots = load_snapshots(&root);

    // Check previous heartbeat for abnormal reboot / hard freeze
    if let Ok(raw) = fs::read_to_string(heartbeat_path(&root))
        && let Ok(prev) = serde_json::from_str::<FaultHeartbeat>(&raw)
    {
        let rebooted = prev.boot_id_ms > 0 && boot_id.abs_diff(prev.boot_id_ms) > 60_000;
        if !prev.clean_shutdown && rebooted && prev.sample_count > 0 {
            let events = if settings.include_event_logs {
                query_recent_windows_fault_events(prev.last_tick_ms.saturating_sub(30 * 60_000))
            } else {
                Vec::new()
            };
            let minidumps = if settings.include_minidump {
                scan_recent_minidumps(prev.last_tick_ms.saturating_sub(60 * 60_000))
            } else {
                Vec::new()
            };

            let has_bsod = !minidumps.is_empty()
                || events.iter().any(|e| {
                    e.provider.contains("BugCheck")
                        || (e.event_id == 1001
                            && (e.provider.contains("WER")
                                || e.provider.contains("Error Reporting")
                                || e.provider.contains("BugCheck")))
                });
            let has_tdr = events
                .iter()
                .any(|e| e.event_id == 4101 || e.provider.eq_ignore_ascii_case("Display"));
            let has_whea = events
                .iter()
                .any(|e| e.provider.contains("WHEA") || e.event_id == 18 || e.event_id == 19);

            let kind = if has_bsod {
                "bsod"
            } else if has_whea {
                "hardwareError"
            } else if has_tdr {
                "driverReset"
            } else {
                "abnormalShutdown"
            };

            // Lock ring excerpt to incidents/<id>.jsonl so future rolling writes never overwrite it.
            let inc_id = format!("inc-{now}");
            let _ = fs::create_dir_all(incidents_dir(&root));
            let excerpt_path = incidents_dir(&root).join(format!("{inc_id}.jsonl"));
            let excerpt = collect_recent_ring_lines(&root, 1200);
            let sample_count = excerpt.lines().count();
            let stored_excerpt =
                if !excerpt.is_empty() && fs::write(&excerpt_path, &excerpt).is_ok() {
                    Some(format!("incidents/{inc_id}.jsonl"))
                } else {
                    None
                };

            let summary = if has_bsod {
                alcor_core::tr!("faultTrace.summaryDump", count = minidumps.len().max(1))
            } else if has_whea {
                alcor_core::i18n::text("faultTrace.summaryWhea")
            } else if has_tdr {
                alcor_core::i18n::text("faultTrace.summaryTdr")
            } else {
                alcor_core::i18n::text("faultTrace.summaryPower")
            };

            incidents.insert(
                0,
                FaultIncident {
                    id: inc_id,
                    detected_ms: now,
                    last_sample_ms: prev.last_tick_ms,
                    kind: kind.to_string(),
                    summary,
                    unread: true,
                    sample_count,
                    events,
                    minidumps,
                    config_diff: Vec::new(),
                    ring_excerpt_path: stored_excerpt,
                },
            );
            if incidents.len() > MAX_LOCKED_INCIDENTS {
                for evicted in incidents.drain(MAX_LOCKED_INCIDENTS..) {
                    if let Some(ex_path) = evicted.ring_excerpt_path
                        && let Some(safe) = resolve_safe_excerpt_path(&root, &ex_path)
                    {
                        let _ = fs::remove_file(safe);
                    } else if is_safe_incident_id(&evicted.id) {
                        let _ = fs::remove_file(
                            incidents_dir(&root).join(format!("{}.jsonl", evicted.id)),
                        );
                    }
                }
            }
            save_incidents(&root, &incidents);
        }
    }

    // Capture boot configuration snapshot once per boot when Fault Trace is enabled
    let mut config_diff = Vec::new();
    if settings.enabled {
        let same_boot = snapshots
            .first()
            .is_some_and(|s| s.boot_id_ms.abs_diff(boot_id) <= 60_000);
        if !same_boot {
            let cur = build_config_snapshot(boot_id, snapshot);
            if let Some(prev) = snapshots.first() {
                config_diff = diff_config_snapshots(prev, &cur);
            }
            snapshots.insert(0, cur);
            snapshots.truncate(MAX_CONFIG_SNAPSHOTS);
            save_snapshots(&root, &snapshots);
        } else if snapshots.len() >= 2 {
            config_diff = diff_config_snapshots(&snapshots[1], &snapshots[0]);
        }

        let _hb = HEARTBEAT_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if !SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire) {
            write_heartbeat(
                &root,
                &FaultHeartbeat {
                    boot_id_ms: boot_id,
                    last_tick_ms: now,
                    clean_shutdown: false,
                    interval_secs: settings.interval_secs,
                    sample_count: 0,
                    last_error: None,
                },
            );
        }
    } else if snapshots.len() >= 2 {
        config_diff = diff_config_snapshots(&snapshots[1], &snapshots[0]);
    }

    if let Ok(mut guard) = FAULT_STATE.lock() {
        let st = guard.get_or_insert_with(RuntimeState::default);
        st.initialized = true;
        st.disk_loaded = true;
        st.incidents = incidents;
        st.snapshots = snapshots;
        st.config_diff = config_diff;
    }
}

fn build_config_snapshot(boot_id: u64, snapshot: Option<&Snapshot>) -> ConfigSnapshot {
    let inv = collect_hardware_inventory();
    let cpu_name = snapshot
        .map(|s| s.hardware.cpu.name.trim().to_string())
        .unwrap_or_default();
    let gpus = snapshot
        .map(|s| {
            s.hardware
                .gpus
                .iter()
                .map(|g| g.info.name.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let disks = snapshot
        .map(|s| {
            s.hardware
                .disks
                .iter()
                .map(|d| d.info.model.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    ConfigSnapshot {
        captured_ms: now_unix_ms(),
        boot_id_ms: boot_id,
        cpu_name,
        gpus,
        disks,
        inventory: inv,
    }
}

/// Forces an immediate hardware/driver/power configuration re-check.
pub fn refresh_config_snapshot(snapshot: Option<&Snapshot>) -> FaultTraceOverview {
    let root = fault_trace_dir();
    let boot_id = current_boot_id_ms();
    let cur = build_config_snapshot(boot_id, snapshot);
    if let Ok(mut guard) = FAULT_STATE.lock() {
        let st = guard.get_or_insert_with(RuntimeState::default);
        if st.snapshots.is_empty() {
            st.snapshots = load_snapshots(&root);
        }
        if let Some(prev) = st.snapshots.first() {
            st.config_diff = diff_config_snapshots(prev, &cur);
        }
        st.snapshots.insert(0, cur);
        st.snapshots.truncate(MAX_CONFIG_SNAPSHOTS);
        save_snapshots(&root, &st.snapshots);
    }
    overview(true)
}

/// Records one rolling sample if Fault Trace is enabled and `interval_secs` has elapsed.
pub fn maybe_record_sample(
    settings: &FaultTraceSettings,
    snap: &Snapshot,
    active_game: Option<&str>,
) {
    if !settings.enabled {
        return;
    }
    let now = now_unix_ms();
    let interval_ms = u64::from(settings.interval_secs.clamp(1, 5)) * 1000;

    let need_init = {
        let mut guard = match FAULT_STATE.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let st = guard.get_or_insert_with(RuntimeState::default);
        if !st.initialized {
            true
        } else if now.saturating_sub(st.last_write_ms) < interval_ms {
            return;
        } else {
            st.last_write_ms = now;
            false
        }
    };
    if need_init {
        init_startup(settings, Some(snap));
        return;
    }

    let hw = &snap.hardware;
    let sys = &snap.system;
    let gpu0 = hw.gpus.first();
    let gpu_vram_pct = gpu0.and_then(|g| {
        (g.info.dedicated_total > 0)
            .then(|| (g.dedicated_used as f32 / g.info.dedicated_total as f32) * 100.0)
    });
    let commit_pct = if sys.commit_limit > 0 {
        (sys.commit_used as f32 / sys.commit_limit as f32) * 100.0
    } else {
        0.0
    };
    let mem_pct = if sys.mem_total > 0 {
        (sys.mem_used as f32 / sys.mem_total as f32) * 100.0
    } else {
        0.0
    };
    let disk_active_pct = hw
        .disks
        .iter()
        .filter_map(|d| d.active)
        .fold(0.0f32, f32::max);
    let disk_read_bps: u64 = hw.disks.iter().filter_map(|d| d.read).sum();
    let disk_write_bps: u64 = hw.disks.iter().filter_map(|d| d.write).sum();
    let net_rx_bps: u64 = hw.nics.iter().map(|n| n.rx).sum();
    let net_tx_bps: u64 = hw.nics.iter().map(|n| n.tx).sum();

    let mut top_procs: Vec<FaultProcItem> = snap
        .processes
        .iter()
        .filter(|p| p.pid > 4 && (p.cpu >= 1.5 || p.private_ws >= 256 * 1024 * 1024))
        .map(|p| FaultProcItem {
            name: p.name.to_string(),
            pid: p.pid,
            cpu_pct: (p.cpu * 10.0).round() / 10.0,
            mem_mb: p.private_ws / (1024 * 1024),
        })
        .collect();
    top_procs.sort_by(|a, b| {
        b.cpu_pct
            .partial_cmp(&a.cpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    top_procs.truncate(5);

    let cpu_temp_c = hw
        .cpu_sensors
        .as_ref()
        .and_then(|s| s.package_celsius.or(s.control_celsius));
    let cpu_power_w = hw
        .power
        .package
        .or_else(|| hw.cpu_sensors.as_ref().and_then(|s| s.package_watts));
    let sample = FaultSample {
        ts_ms: now,
        cpu_pct: (sys.cpu * 10.0).round() / 10.0,
        cpu_temp_c,
        cpu_clock_mhz: hw.cpu_mhz.map(|v| v as f32),
        cpu_power_w,
        gpu_pct: gpu0.map(|g| g.util),
        gpu_temp_c: gpu0.and_then(|g| g.temperature),
        gpu_vram_pct,
        gpu_power_w: gpu0.and_then(|g| g.board_power.or(g.power)),
        mem_pct: (mem_pct * 10.0).round() / 10.0,
        commit_pct: (commit_pct * 10.0).round() / 10.0,
        disk_active_pct,
        disk_read_bps,
        disk_write_bps,
        net_rx_bps,
        net_tx_bps,
        active_game: active_game.map(str::to_string),
        top_procs,
    };

    if SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let root = fault_trace_dir();
    let _ = fs::create_dir_all(&root);
    let max_half_bytes = (u64::from(settings.max_size_mb.clamp(32, 512)) * 1024 * 1024) / 2;
    let rp = ring_path(&root);
    if let Ok(md) = fs::metadata(&rp)
        && md.len() >= max_half_bytes
    {
        let prev = ring_prev_path(&root);
        if fs::rename(&rp, &prev).is_err() {
            let _ = fs::remove_file(&prev);
            if fs::rename(&rp, &prev).is_err() {
                // Enforce disk quota even if ring.prev.jsonl is momentarily locked.
                let _ = fs::File::create(&rp);
            }
        }
    }

    if let Ok(line) = serde_json::to_string(&sample) {
        let io_res = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&rp)
            .and_then(|mut f| writeln!(f, "{line}").map(|()| f));
        match io_res {
            Ok(mut f) => {
                let (sample_count, last_err) = if let Ok(mut guard) = FAULT_STATE.lock() {
                    let st = guard.get_or_insert_with(RuntimeState::default);
                    st.sample_count = st.sample_count.saturating_add(1);
                    st.last_error = None;
                    (st.sample_count, st.last_error.clone())
                } else {
                    return;
                };
                if sample_count == 1 || sample_count % 5 == 0 {
                    let _ = f.flush();
                    let _hb = HEARTBEAT_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    if !SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire) {
                        write_heartbeat(
                            &root,
                            &FaultHeartbeat {
                                boot_id_ms: current_boot_id_ms(),
                                last_tick_ms: now,
                                clean_shutdown: false,
                                interval_secs: settings.interval_secs,
                                sample_count,
                                last_error: last_err,
                            },
                        );
                    }
                }
            }
            Err(e) => {
                if let Ok(mut guard) = FAULT_STATE.lock() {
                    let st = guard.get_or_insert_with(RuntimeState::default);
                    st.last_error = Some(e.to_string());
                }
            }
        }
    }
}

/// Marks a clean application or OS shutdown so the next boot does not false-flag a hard freeze.
pub fn mark_clean_shutdown(settings: &FaultTraceSettings) {
    SHUTTING_DOWN.store(true, std::sync::atomic::Ordering::Release);
    let root = fault_trace_dir();
    if !root.exists() {
        return;
    }
    let sample_count = FAULT_STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.sample_count))
        .unwrap_or(0);
    let _hb = HEARTBEAT_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    write_heartbeat(
        &root,
        &FaultHeartbeat {
            boot_id_ms: current_boot_id_ms(),
            last_tick_ms: now_unix_ms(),
            clean_shutdown: true,
            interval_secs: settings.interval_secs,
            sample_count,
            last_error: None,
        },
    );
}

pub fn has_unread_incident() -> bool {
    if let Ok(mut guard) = FAULT_STATE.lock() {
        let st = guard.get_or_insert_with(RuntimeState::default);
        if !st.disk_loaded && !st.initialized {
            let root = fault_trace_dir();
            st.incidents = load_incidents(&root);
            st.snapshots = load_snapshots(&root);
            if st.snapshots.len() >= 2 {
                st.config_diff = diff_config_snapshots(&st.snapshots[1], &st.snapshots[0]);
            }
            st.disk_loaded = true;
        }
        return st.incidents.iter().any(|i| i.unread);
    }
    false
}

pub fn mark_all_incidents_read() {
    let root = fault_trace_dir();
    if let Ok(mut guard) = FAULT_STATE.lock() {
        let st = guard.get_or_insert_with(RuntimeState::default);
        let mut changed = false;
        for inc in &mut st.incidents {
            if inc.unread {
                inc.unread = false;
                changed = true;
            }
        }
        if changed {
            save_incidents(&root, &st.incidents);
        }
    }
}

pub fn delete_incident(id: &str) {
    let root = fault_trace_dir();
    if let Ok(mut guard) = FAULT_STATE.lock() {
        let st = guard.get_or_insert_with(RuntimeState::default);
        if let Some(pos) = st.incidents.iter().position(|i| i.id == id) {
            let removed = st.incidents.remove(pos);
            if let Some(rel) = removed.ring_excerpt_path
                && let Some(safe) = resolve_safe_excerpt_path(&root, &rel)
            {
                let _ = fs::remove_file(safe);
            }
            save_incidents(&root, &st.incidents);
        }
    }
}

pub fn clear_all_history() {
    let root = fault_trace_dir();
    let _ = fs::remove_file(ring_path(&root));
    let _ = fs::remove_file(ring_prev_path(&root));
    let _ = fs::remove_file(incidents_index_path(&root));
    let _ = fs::remove_dir_all(incidents_dir(&root));
    if let Ok(mut guard) = FAULT_STATE.lock() {
        if let Some(ref mut st) = *guard {
            st.incidents.clear();
            st.sample_count = 0;
            st.ring_bytes_cached = 0;
            st.ring_bytes_checked_at = Some(std::time::Instant::now());
        }
    }
}

pub fn overview(enabled: bool) -> FaultTraceOverview {
    if let Ok(mut guard) = FAULT_STATE.lock() {
        let st = guard.get_or_insert_with(RuntimeState::default);
        if !st.disk_loaded && !st.initialized {
            let root = fault_trace_dir();
            st.incidents = load_incidents(&root);
            st.snapshots = load_snapshots(&root);
            if st.snapshots.len() >= 2 {
                st.config_diff = diff_config_snapshots(&st.snapshots[1], &st.snapshots[0]);
            }
            st.disk_loaded = true;
        }
        // Refresh on-disk ring byte size at most once per second so scrolling
        // never triggers 60-120 synchronous fs::metadata() syscalls/sec on the UI thread.
        let ring_stale = st
            .ring_bytes_checked_at
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(1));
        if ring_stale {
            let root = fault_trace_dir();
            st.ring_bytes_cached = fs::metadata(ring_path(&root)).map(|m| m.len()).unwrap_or(0)
                + fs::metadata(ring_prev_path(&root))
                    .map(|m| m.len())
                    .unwrap_or(0);
            st.ring_bytes_checked_at = Some(std::time::Instant::now());
        }
        FaultTraceOverview {
            enabled,
            recording: enabled,
            has_unread_incident: st.incidents.iter().any(|i| i.unread),
            ring_bytes: st.ring_bytes_cached,
            sample_count: st.sample_count,
            last_sample_ms: st.last_write_ms,
            config_diff: st.config_diff.clone(),
            latest_config_ms: st.snapshots.first().map(|s| s.captured_ms).unwrap_or(0),
            incidents: st.incidents.clone(),
        }
    } else {
        FaultTraceOverview::default()
    }
}

fn collect_recent_ring_lines(root: &Path, max_lines: usize) -> String {
    use std::io::BufRead;
    if max_lines == 0 {
        return String::new();
    }
    let mut ring: std::collections::VecDeque<String> =
        std::collections::VecDeque::with_capacity(max_lines.min(4096));
    for path in [ring_prev_path(root), ring_path(root)] {
        if let Ok(file) = fs::File::open(path) {
            let reader = std::io::BufReader::with_capacity(32 * 1024, file);
            for line in reader.lines().map_while(Result::ok) {
                if !line.trim().is_empty() {
                    if ring.len() >= max_lines {
                        ring.pop_front();
                    }
                    ring.push_back(line);
                }
            }
        }
    }
    let out: Vec<String> = ring.into_iter().collect();
    out.join("\n")
}

pub fn estimate_export_sizes(
    opts: DiagnosticExportOptions,
    incident_id: Option<&str>,
) -> DiagnosticSizeEstimate {
    let root = fault_trace_dir();
    let telemetry_bytes = if opts.include_telemetry {
        if let Some(id) = incident_id.filter(|id| is_safe_incident_id(id)) {
            fs::metadata(incidents_dir(&root).join(format!("{id}.jsonl")))
                .map(|m| m.len())
                .unwrap_or(0)
        } else {
            fs::metadata(ring_path(&root)).map(|m| m.len()).unwrap_or(0)
                + fs::metadata(ring_prev_path(&root))
                    .map(|m| m.len())
                    .unwrap_or(0)
        }
    } else {
        0
    };
    let config_bytes = if opts.include_config {
        fs::metadata(snapshots_path(&root))
            .map(|m| m.len().max(2048))
            .unwrap_or(2048)
    } else {
        0
    };
    let events_bytes = if opts.include_events { 16 * 1024 } else { 0 };
    let minidump_bytes = if opts.include_minidump {
        scan_recent_minidumps(0)
            .into_iter()
            .take(MAX_MINIDUMPS_PER_ZIP)
            .filter(|m| m.size_bytes <= MAX_MINIDUMP_ATTACH_BYTES)
            .map(|m| m.size_bytes)
            .sum()
    } else {
        0
    };
    let ai_prompt_bytes = if opts.include_ai_prompt {
        ai_fault_analysis_prompt().len() as u64
    } else {
        0
    };
    let self_diag_bytes = if opts.include_self_diag { 2048 } else { 0 };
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

/// Exports a sanitized Fault Trace diagnostic ZIP archive to `out_path`.
pub fn export_fault_zip(
    out_path: &Path,
    opts: DiagnosticExportOptions,
    incident_id: Option<&str>,
    active_leaks: &[alcor_core::leaks::Leak],
    compressor: Option<fn(&[u8]) -> Vec<u8>>,
) -> Result<usize, String> {
    let root = fault_trace_dir();
    let ov = overview(true);
    let selected_inc = incident_id.and_then(|id| ov.incidents.iter().find(|i| i.id == id).cloned());

    let mut zb = ZipBuilder::new(compressor);
    let summary = serde_json::json!({
        "generator": "Alcor Fault Trace",
        "exportedAtMs": now_unix_ms(),
        "incident": selected_inc,
        "ringBytes": ov.ring_bytes,
        "configDiff": ov.config_diff,
    });
    zb.add_sanitized_text(
        "summary.json",
        &serde_json::to_string_pretty(&summary).unwrap_or_default(),
    );

    if opts.include_telemetry {
        let data = if let Some(ref inc) = selected_inc {
            inc.ring_excerpt_path
                .as_ref()
                .and_then(|rel| resolve_safe_excerpt_path(&root, rel))
                .and_then(|p| fs::read_to_string(p).ok())
                .unwrap_or_else(|| collect_recent_ring_lines(&root, 1800))
        } else {
            collect_recent_ring_lines(&root, 1800)
        };
        zb.add_sanitized_text("timeline.jsonl", &data);
    }

    if opts.include_config {
        let snaps = load_snapshots(&root);
        let cfg = serde_json::json!({
            "currentInventory": collect_hardware_inventory(),
            "recentBootSnapshots": snaps,
            "configDiff": ov.config_diff,
        });
        zb.add_sanitized_text(
            "config_snapshot.json",
            &serde_json::to_string_pretty(&cfg).unwrap_or_default(),
        );
    }

    if opts.include_events {
        let events = selected_inc
            .as_ref()
            .filter(|i| !i.events.is_empty())
            .map(|i| i.events.clone())
            .unwrap_or_else(|| {
                query_recent_windows_fault_events(now_unix_ms().saturating_sub(24 * 3600 * 1000))
            });
        zb.add_sanitized_text(
            "windows_events.json",
            &serde_json::to_string_pretty(&events).unwrap_or_default(),
        );
    }

    if opts.include_minidump {
        let dumps = scan_recent_minidumps(0);
        let sanitized_index: Vec<_> = dumps
            .iter()
            .map(|d| {
                serde_json::json!({
                    "fileName": d.file_name,
                    "path": sanitize_user_paths(&d.full_path),
                    "sizeBytes": d.size_bytes,
                    "modifiedMs": d.modified_ms,
                    "source": d.source,
                })
            })
            .collect();
        zb.add_sanitized_text(
            "minidumps_index.json",
            &serde_json::to_string_pretty(&sanitized_index).unwrap_or_default(),
        );
        for dump in dumps
            .iter()
            .filter(|d| d.size_bytes > 0 && d.size_bytes <= MAX_MINIDUMP_ATTACH_BYTES)
            .take(MAX_MINIDUMPS_PER_ZIP)
        {
            if let Ok(raw) = fs::read(&dump.full_path) {
                zb.add_bytes(&format!("minidumps/{}", dump.file_name), &raw);
            }
        }
    }

    if opts.include_ai_prompt {
        zb.add_sanitized_text("AI_Prompt.txt", &ai_fault_analysis_prompt());
    }

    if opts.include_self_diag {
        let diag = serde_json::json!({
            "bootIdMs": current_boot_id_ms(),
            "sampleCount": ov.sample_count,
            "lastSampleMs": ov.last_sample_ms,
            "heartbeat": fs::read_to_string(heartbeat_path(&root)).ok(),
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

/// Concise JSON summary exposed directly to Alcor MCP read-only tools.
pub fn mcp_summary() -> serde_json::Value {
    let ov = overview(true);
    let recent_events =
        query_recent_windows_fault_events(now_unix_ms().saturating_sub(24 * 3600 * 1000));
    let recent_dumps = scan_recent_minidumps(0);
    let sanitized_incidents: Vec<serde_json::Value> = ov
        .incidents
        .into_iter()
        .take(8)
        .map(|inc| {
            serde_json::json!({
                "id": inc.id,
                "detectedMs": inc.detected_ms,
                "lastSampleMs": inc.last_sample_ms,
                "kind": inc.kind,
                "summary": inc.summary,
                "unread": inc.unread,
                "sampleCount": inc.sample_count,
                "events": inc.events.into_iter().take(12).collect::<Vec<_>>(),
                "minidumps": inc.minidumps.into_iter().take(8).map(|d| serde_json::json!({
                    "fileName": d.file_name,
                    "sizeBytes": d.size_bytes,
                    "modifiedMs": d.modified_ms,
                    "source": d.source,
                })).collect::<Vec<_>>(),
                "configDiff": inc.config_diff,
            })
        })
        .collect();
    serde_json::json!({
        "hasUnreadIncident": ov.has_unread_incident,
        "ringBytes": ov.ring_bytes,
        "sampleCount": ov.sample_count,
        "configDiff": ov.config_diff,
        "incidents": sanitized_incidents,
        "recentWindowsFaultEvents": recent_events.into_iter().take(20).collect::<Vec<_>>(),
        "recentMinidumps": recent_dumps.into_iter().take(8).map(|d| serde_json::json!({
            "fileName": d.file_name,
            "sizeBytes": d.size_bytes,
            "modifiedMs": d.modified_ms,
            "source": d.source,
        })).collect::<Vec<_>>(),
    })
}

/// Scans `%SystemRoot%\Minidump` and `%SystemRoot%\LiveKernelReports` for recent small dump files.
pub fn scan_recent_minidumps(since_ms: u64) -> Vec<MinidumpMeta> {
    let mut out = Vec::new();
    let sys_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let dirs = [
        ("Minidump", sys_root.join("Minidump")),
        ("LiveKernelReports", sys_root.join("LiveKernelReports")),
    ];
    for (source, dir) in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_dmp = path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("dmp"));
            if !is_dmp {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            let modified_ms = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            if since_ms > 0 && modified_ms < since_ms {
                continue;
            }
            out.push(MinidumpMeta {
                file_name: entry.file_name().to_string_lossy().to_string(),
                full_path: path.to_string_lossy().to_string(),
                size_bytes: md.len(),
                modified_ms,
                source: source.to_string(),
            });
        }
    }
    out.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms));
    out.truncate(16);
    out
}

#[cfg(windows)]
struct WevtApi {
    evt_query: unsafe extern "system" fn(
        isize,
        windows::core::PCWSTR,
        windows::core::PCWSTR,
        u32,
    ) -> isize,
    evt_next: unsafe extern "system" fn(isize, u32, *mut isize, u32, u32, *mut u32) -> i32,
    evt_render: unsafe extern "system" fn(
        isize,
        isize,
        u32,
        u32,
        *mut std::ffi::c_void,
        *mut u32,
        *mut u32,
    ) -> i32,
    evt_close: unsafe extern "system" fn(isize) -> i32,
}

#[cfg(windows)]
fn load_wevtapi() -> Option<&'static WevtApi> {
    use std::sync::OnceLock;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, w};

    static WEVT_API: OnceLock<Option<WevtApi>> = OnceLock::new();
    WEVT_API
        .get_or_init(|| unsafe {
            // Loaded once for process lifetime — prevents leaking DLL refcounts on repeated queries.
            let hmod = LoadLibraryW(w!("wevtapi.dll")).ok()?;
            let p_query = GetProcAddress(hmod, PCSTR(c"EvtQuery".as_ptr().cast()))?;
            let p_next = GetProcAddress(hmod, PCSTR(c"EvtNext".as_ptr().cast()))?;
            let p_render = GetProcAddress(hmod, PCSTR(c"EvtRender".as_ptr().cast()))?;
            let p_close = GetProcAddress(hmod, PCSTR(c"EvtClose".as_ptr().cast()))?;
            Some(WevtApi {
                evt_query: std::mem::transmute(p_query),
                evt_next: std::mem::transmute(p_next),
                evt_render: std::mem::transmute(p_render),
                evt_close: std::mem::transmute(p_close),
            })
        })
        .as_ref()
}

/// Queries recent critical/error Windows System events (Kernel-Power 41, EventLog 6008,
/// BugCheck 1001, Display 4101 TDR, WHEA-Logger, disk/stornvme) via dynamic `wevtapi.dll`.
#[cfg(windows)]
pub(crate) fn query_system_event_xmls(xpath: &str, max_events: usize) -> Vec<String> {
    use windows::core::PCWSTR;

    const EVT_QUERY_CHANNEL_PATH: u32 = 0x1;
    const EVT_QUERY_REVERSE_DIRECTION: u32 = 0x200;
    const EVT_RENDER_EVENT_XML: u32 = 1;

    let mut out = Vec::new();
    let Some(api) = load_wevtapi() else {
        return out;
    };
    let cap = max_events.clamp(1, 200);
    let ch_w: Vec<u16> = "System".encode_utf16().chain(Some(0)).collect();
    let q_w: Vec<u16> = xpath.encode_utf16().chain(Some(0)).collect();

    unsafe {
        let hq = (api.evt_query)(
            0,
            PCWSTR(ch_w.as_ptr()),
            PCWSTR(q_w.as_ptr()),
            EVT_QUERY_CHANNEL_PATH | EVT_QUERY_REVERSE_DIRECTION,
        );
        if hq == 0 {
            return out;
        }
        let mut handles = [0isize; 24];
        let mut xml_buf = vec![0u16; 8192];
        for _batch in 0..10 {
            if out.len() >= cap {
                break;
            }
            let mut returned = 0u32;
            if (api.evt_next)(
                hq,
                handles.len() as u32,
                handles.as_mut_ptr(),
                2000,
                0,
                &mut returned,
            ) == 0
                || returned == 0
            {
                break;
            }
            for &eh in &handles[..(returned as usize).min(handles.len())] {
                if eh == 0 {
                    continue;
                }
                let mut used = 0u32;
                let mut props = 0u32;
                let ok = (api.evt_render)(
                    0,
                    eh,
                    EVT_RENDER_EVENT_XML,
                    (xml_buf.len() * 2) as u32,
                    xml_buf.as_mut_ptr().cast(),
                    &mut used,
                    &mut props,
                );
                let _ = (api.evt_close)(eh);
                if ok != 0 && used >= 4 && out.len() < cap {
                    let words = (used as usize / 2).min(xml_buf.len());
                    out.push(String::from_utf16_lossy(&xml_buf[..words]));
                }
            }
        }
        let _ = (api.evt_close)(hq);
    }
    out
}

#[cfg(not(windows))]
pub(crate) fn query_system_event_xmls(_xpath: &str, _max_events: usize) -> Vec<String> {
    Vec::new()
}

#[cfg(windows)]
pub fn query_recent_windows_fault_events(since_ms: u64) -> Vec<WindowsFaultEvent> {
    let xpath = "*[System[(EventID=41 or EventID=6008 or EventID=1001 or EventID=4101 or EventID=18 or EventID=19 or EventID=129 or EventID=153 or Level=1 or Level=2 or (Level<=3 and (Provider[@Name='Display'] or Provider[@Name='nvlddmkm'] or Provider[@Name='amdwddmg'] or Provider[@Name='Microsoft-Windows-USB-USBHUB3'] or Provider[@Name='USBXHCI'] or Provider[@Name='BTHUSB'] or Provider[@Name='BTHPORT'])))]]";
    let xmls = query_system_event_xmls(xpath, 32);
    let mut out = Vec::new();
    for xml in xmls {
        if let Some(ev) = parse_event_xml(&xml, "System") {
            if since_ms == 0 || ev.ts_ms == 0 || ev.ts_ms >= since_ms {
                out.push(ev);
                if out.len() >= 28 {
                    break;
                }
            }
        }
    }
    out
}

/// Queries up to `limit` Windows System fault events newer than `since_ms` (loops `EvtNext`
/// in batches so MCP `get_recent_system_events(days, limit)` respects the full requested window).
#[cfg(windows)]
pub fn query_recent_windows_fault_events_limited(
    since_ms: i64,
    limit: usize,
) -> Vec<WindowsFaultEvent> {
    let mut out = Vec::new();
    let cap = limit.clamp(1, 100);
    let since = u64::try_from(since_ms).unwrap_or(0);
    let Some(api) = load_wevtapi() else {
        return out;
    };
    const EVT_QUERY_CHANNEL_PATH: u32 = 0x1;
    const EVT_QUERY_REVERSE_DIRECTION: u32 = 0x200;
    const EVT_RENDER_EVENT_XML: u32 = 1;
    let channel = "System";
    let query = "*[System[(EventID=41 or EventID=1001 or EventID=6008 or EventID=4101 or EventID=129 or EventID=153 or EventID=17 or EventID=18 or EventID=19 or EventID=20 or (Level<=3 and (Provider[@Name='Display'] or Provider[@Name='nvlddmkm'] or Provider[@Name='amdwddmg'] or Provider[@Name='Microsoft-Windows-USB-USBHUB3'] or Provider[@Name='USBXHCI'] or Provider[@Name='BTHUSB'] or Provider[@Name='BTHPORT'])))]]";
    let ch_w: Vec<u16> = channel.encode_utf16().chain(std::iter::once(0)).collect();
    let q_w: Vec<u16> = query.encode_utf16().chain(std::iter::once(0)).collect();

    use windows::core::PCWSTR;
    unsafe {
        let hq = (api.evt_query)(
            0,
            PCWSTR(ch_w.as_ptr()),
            PCWSTR(q_w.as_ptr()),
            EVT_QUERY_CHANNEL_PATH | EVT_QUERY_REVERSE_DIRECTION,
        );
        if hq == 0 {
            return out;
        }
        let mut handles = [0isize; 24];
        let mut xml_buf = vec![0u16; 4096];
        let mut older_reached = false;
        for _batch in 0..8 {
            if out.len() >= cap || older_reached {
                break;
            }
            let mut returned = 0u32;
            if (api.evt_next)(
                hq,
                handles.len() as u32,
                handles.as_mut_ptr(),
                2000,
                0,
                &mut returned,
            ) == 0
                || returned == 0
            {
                break;
            }
            for &eh in &handles[..(returned as usize).min(handles.len())] {
                if eh == 0 {
                    continue;
                }
                let mut used = 0u32;
                let mut props = 0u32;
                let ok = (api.evt_render)(
                    0,
                    eh,
                    EVT_RENDER_EVENT_XML,
                    (xml_buf.len() * 2) as u32,
                    xml_buf.as_mut_ptr().cast(),
                    &mut used,
                    &mut props,
                );
                let _ = (api.evt_close)(eh);
                if ok != 0 && used >= 4 && out.len() < cap && !older_reached {
                    let words = (used as usize / 2).min(xml_buf.len());
                    let xml = String::from_utf16_lossy(&xml_buf[..words]);
                    if let Some(ev) = parse_event_xml(&xml, "System") {
                        if since > 0 && ev.ts_ms > 0 && ev.ts_ms < since {
                            older_reached = true;
                        } else {
                            out.push(ev);
                        }
                    }
                }
            }
        }
        let _ = (api.evt_close)(hq);
    }
    out
}

#[cfg(not(windows))]
pub fn query_recent_windows_fault_events(_since_ms: u64) -> Vec<WindowsFaultEvent> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn query_recent_windows_fault_events_limited(
    _since_ms: i64,
    _limit: usize,
) -> Vec<WindowsFaultEvent> {
    Vec::new()
}

fn parse_event_xml(xml: &str, channel: &str) -> Option<WindowsFaultEvent> {
    let provider = extract_attr(xml, "Provider Name='")
        .or_else(|| extract_attr(xml, "Provider Name=\""))
        .unwrap_or_else(|| "System".into());
    let event_id: u32 = extract_tag_text(xml, "EventID")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let level_num: u32 = extract_tag_text(xml, "Level")
        .and_then(|s| s.parse().ok())
        .unwrap_or(2);
    let level = match level_num {
        1 => "Critical",
        2 => "Error",
        3 => "Warning",
        _ => "Info",
    }
    .to_string();
    let time_str = extract_attr(xml, "SystemTime='")
        .or_else(|| extract_attr(xml, "SystemTime=\""))
        .unwrap_or_default();
    let ts_ms = parse_iso_utc_ms(&time_str).unwrap_or(0);

    let first_data = extract_tag_text(xml, "Data")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let summary = match (provider.as_str(), event_id) {
        (p, 41) if p.contains("Kernel-Power") => alcor_core::i18n::text("faultTrace.evPower41"),
        (_, 6008) => alcor_core::i18n::text("faultTrace.evEvent6008"),
        (_, 1001) => alcor_core::tr!("faultTrace.evBugcheck", provider = provider.as_str()),
        (_, 4101) => {
            if let Some(drv) = first_data.as_deref() {
                format!("{} ({drv})", alcor_core::i18n::text("faultTrace.evTdr4101"))
            } else {
                alcor_core::i18n::text("faultTrace.evTdr4101")
            }
        }
        (p, _) if p.contains("USB") || p.eq_ignore_ascii_case("USBXHCI") => {
            alcor_core::tr!(
                "faultTrace.evUsb",
                provider = provider.as_str(),
                id = event_id
            )
        }
        (p, _) if p.eq_ignore_ascii_case("BTHUSB") || p.eq_ignore_ascii_case("BTHPORT") => {
            alcor_core::tr!(
                "faultTrace.evBluetooth",
                provider = provider.as_str(),
                id = event_id
            )
        }
        (p, 18 | 19) if p.contains("WHEA") => {
            alcor_core::tr!(
                "faultTrace.evWhea",
                provider = provider.as_str(),
                id = event_id
            )
        }
        (_, 129 | 153) => {
            alcor_core::tr!(
                "faultTrace.evDisk",
                provider = provider.as_str(),
                id = event_id
            )
        }
        _ => format!("{provider} EventID={event_id}"),
    };

    Some(WindowsFaultEvent {
        ts_ms,
        channel: channel.to_string(),
        provider,
        event_id,
        level,
        summary,
    })
}

pub(crate) fn extract_attr_pub(xml: &str, prefix: &str) -> Option<String> {
    extract_attr(xml, prefix)
}

pub(crate) fn extract_tag_text_pub(xml: &str, tag: &str) -> Option<String> {
    extract_tag_text(xml, tag)
}

fn extract_attr(xml: &str, prefix: &str) -> Option<String> {
    let start = xml.find(prefix)? + prefix.len();
    let quote = prefix.chars().last()?;
    let end = xml[start..].find(quote)?;
    Some(xml[start..start + end].to_string())
}

fn extract_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start_tag = xml.find(&open)?;
    let rel_gt = xml[start_tag..].find('>')?;
    if xml[start_tag..start_tag + rel_gt].trim_end().ends_with('/') {
        return None;
    }
    let gt = start_tag + rel_gt + 1;
    let close = format!("</{tag}>");
    let end = xml[gt..].find(&close)?;
    Some(xml[gt..gt + end].trim().to_string())
}

pub(crate) fn parse_iso_utc_ms_pub(s: &str) -> Option<u64> {
    parse_iso_utc_ms(s)
}

fn parse_iso_utc_ms(s: &str) -> Option<u64> {
    let dt = time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()?;
    let ms = dt.unix_timestamp_nanos() / 1_000_000;
    u64::try_from(ms).ok()
}

pub fn ai_fault_analysis_prompt() -> String {
    alcor_core::i18n::text("faultTrace.aiPrompt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_diff_detects_driver_and_power_plan_changes() {
        let mut a = ConfigSnapshot {
            captured_ms: 1,
            boot_id_ms: 1,
            cpu_name: "Contoso CPU".into(),
            gpus: vec!["Contoso GPU".into()],
            disks: vec![],
            inventory: HardwareInventory {
                bios_version: "1.00".into(),
                power_plan: "Balanced".into(),
                gpu_drivers: vec!["GPU (560.00)".into()],
                ..Default::default()
            },
        };
        let mut b = a.clone();
        b.inventory.power_plan = "High Performance".into();
        b.inventory.gpu_drivers = vec!["GPU (566.14)".into()];
        let diffs = diff_config_snapshots(&a, &b);
        assert_eq!(diffs.len(), 2);
        assert!(diffs.iter().any(|d| d.field == "PowerPlan"));
        assert!(diffs.iter().any(|d| d.field == "GpuDriver"));
        a.inventory.power_plan = "High Performance".into();
        a.inventory.gpu_drivers = vec!["GPU (566.14)".into()];
        assert!(diff_config_snapshots(&a, &b).is_empty());
    }

    #[test]
    fn parses_windows_event_xml_cleanly() {
        let xml = r#"<Event><System><Provider Name='Microsoft-Windows-Kernel-Power'/><EventID>41</EventID><Level>1</Level><TimeCreated SystemTime='2026-12-25T02:10:00.0000000Z'/></System></Event>"#;
        let ev = parse_event_xml(xml, "System").unwrap();
        assert_eq!(ev.event_id, 41);
        assert_eq!(ev.level, "Critical");
        assert!(ev.ts_ms > 0);
    }

    #[test]
    fn rejects_path_traversal_incident_ids_and_excerpt_paths() {
        assert!(is_safe_incident_id("inc-1798207502549"));
        assert!(!is_safe_incident_id(""));
        assert!(!is_safe_incident_id("../settings"));
        assert!(!is_safe_incident_id("a\\b"));
        assert!(!is_safe_incident_id("inc.jsonl"));

        let root = PathBuf::from("C:/Contoso/data/fault-trace");
        assert!(resolve_safe_excerpt_path(&root, "incidents/inc-123.jsonl").is_some());
        assert!(resolve_safe_excerpt_path(&root, "incidents/../heartbeat.json").is_none());
        assert!(resolve_safe_excerpt_path(&root, "../incidents/inc-123.jsonl").is_none());
        assert!(resolve_safe_excerpt_path(&root, "incidents/sub/inc-123.jsonl").is_none());
    }
}
