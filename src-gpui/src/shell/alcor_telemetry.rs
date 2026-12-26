//! Read-only Local Named Shared Memory Telemetry API (`Local\AlcorTelemetryV1`).
//!
//! Layout (`16,384` bytes total):
//! - Bytes `0..256`: `AlcorTelemetryHeaderV1` (`#[repr(C)]`), SeqLock-protected fixed binary
//!   scalars for C/C++/C#/Rust/secondary-display consumers (microsecond zero-parse reads).
//! - Bytes `256..16384`: Compact UTF-8 JSON object (`json_len` bytes) with full structured
//!   multi-GPU, multi-disk, NIC, NPU, battery, FPS/RTSS, and system overview readings for
//!   Python/Node/PowerShell/OBS/Rainmeter scripts.
//!
//! Strict privacy & performance invariants:
//! - Disabled by default (`telemetry_shm_enabled = false`): never creates a mapping, 0 overhead.
//! - Piggybacks directly on Alcor's existing 1 Hz sampler snapshot: zero extra threads,
//!   zero hardware polls, zero network sockets, zero firewall prompts.
//! - Strictly aggregate hardware & FPS metrics only — NEVER publishes process lists,
//!   command lines, network connections, file paths, or hardware serial numbers.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering, fence};

use alcor_core::Snapshot;
use alcor_service::FpsSnapshot;
use serde_json::json;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE,
    UnmapViewOfFile,
};
use windows::core::{PCWSTR, w};

use super::alcor_rtss::RtssSample;

static LATEST_FPS: Mutex<Option<FpsSnapshot>> = Mutex::new(None);
static LATEST_RTSS: Mutex<Option<RtssSample>> = Mutex::new(None);

/// Updates the cached ETW FPS snapshot read by telemetry, trace, and MCP.
pub(crate) fn set_latest_fps(snap: Option<FpsSnapshot>) {
    if let Ok(mut g) = LATEST_FPS.lock() {
        *g = snap;
    }
}

/// Updates the cached RTSS snapshot read by telemetry, trace, and MCP.
pub(crate) fn set_latest_rtss(snap: Option<RtssSample>) {
    if let Ok(mut g) = LATEST_RTSS.lock() {
        *g = snap;
    }
}

/// Returns the latest cached FPS and RTSS readings without triggering extra polls.
pub(crate) fn latest_fps_for_telemetry() -> (Option<FpsSnapshot>, Option<RtssSample>) {
    let fps = LATEST_FPS.lock().ok().and_then(|g| g.clone());
    let rtss = LATEST_RTSS.lock().ok().and_then(|g| g.clone());
    (fps, rtss)
}

/// Win32 shared-memory object name in the current user session (`Local\` namespace).
pub const TELEMETRY_SHM_NAME: &str = r"Local\AlcorTelemetryV1";
/// Total shared memory mapping size in bytes (`16 KiB`).
pub const TELEMETRY_SHM_SIZE: usize = 16 * 1024;
/// Byte offset where the UTF-8 JSON payload begins.
pub const TELEMETRY_JSON_OFFSET: usize = 256;
/// Maximum UTF-8 JSON payload length in bytes.
pub const TELEMETRY_MAX_JSON_LEN: usize = TELEMETRY_SHM_SIZE - TELEMETRY_JSON_OFFSET;

pub const FLAG_ONLINE: u32 = 1 << 0;
pub const FLAG_ON_AC_POWER: u32 = 1 << 1;
pub const FLAG_GAME_ACTIVE: u32 = 1 << 2;
pub const FLAG_FPS_ACTIVE: u32 = 1 << 3;
pub const FLAG_RTSS_SOURCE: u32 = 1 << 4;
pub const FLAG_BATTERY_PRESENT: u32 = 1 << 5;
pub const FLAG_NPU_PRESENT: u32 = 1 << 6;

/// Fixed 256-byte C-ABI header at offset `0` of `Local\AlcorTelemetryV1`.
///
/// Readers should implement standard SeqLock consistency:
/// 1. Read `seq1 = header.seq` (acquire). If `seq1 == 0` (offline) or `(seq1 & 1) != 0` (writing), retry/yield.
/// 2. Copy binary fields and/or `json_offset..json_offset + json_len`.
/// 3. Read `seq2 = header.seq` (acquire). Snapshot is consistent iff `seq1 == seq2`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AlcorTelemetryHeaderV1 {
    /// ASCII magic bytes `"ALCR"`.
    pub magic: [u8; 4],
    /// Protocol version (`1`).
    pub version: u32,
    /// SeqLock counter: even (>0) = consistent snapshot, odd = write in progress, 0 = offline.
    pub seq: u32,
    /// Bitfield (`FLAG_*`).
    pub flags: u32,
    /// Unix epoch timestamp in milliseconds.
    pub timestamp_ms: i64,
    /// System uptime in seconds.
    pub uptime_secs: u64,
    /// Active sampling cadence in milliseconds.
    pub sample_interval_ms: u32,
    /// Byte offset of UTF-8 JSON payload (`256`).
    pub json_offset: u32,
    /// Actual byte length of UTF-8 JSON payload (`<= 16128`).
    pub json_len: u32,
    pub logical_cores: u32,
    pub process_count: u32,
    pub thread_count: u32,
    pub handle_count: u32,
    /// Battery remaining minutes (`-1` if charging, full, or no battery).
    pub battery_remaining_mins: i32,
    pub cpu_percent: f32,
    /// CPU package temperature in Celsius (`NaN` if unavailable).
    pub cpu_temp_c: f32,
    /// CPU clock in MHz (`NaN` if unavailable).
    pub cpu_clock_mhz: f32,
    /// CPU package power in Watts (`NaN` if unavailable).
    pub cpu_power_w: f32,
    pub mem_percent: f32,
    pub mem_used_mb: f32,
    pub mem_total_mb: f32,
    /// Primary GPU utilization (0–100, `NaN` if absent).
    pub gpu_percent: f32,
    pub gpu_temp_c: f32,
    pub gpu_clock_mhz: f32,
    pub gpu_power_w: f32,
    /// Primary GPU fan RPM (`NaN` if unavailable).
    pub gpu_fan_rpm: f32,
    pub gpu_vram_used_mb: f32,
    pub gpu_vram_total_mb: f32,
    pub gpu_vram_percent: f32,
    /// Primary NPU utilization (0–100, `NaN` if absent).
    pub npu_percent: f32,
    /// Battery charge percentage (0–100, `NaN` if no battery).
    pub battery_percent: f32,
    /// Battery charge/discharge power in Watts (negative while discharging, `NaN` if unknown).
    pub battery_power_w: f32,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    /// Live FPS (`NaN` when no game/3D FPS is active).
    pub fps: f32,
    pub fps_1_low: f32,
    pub fps_01_low: f32,
    pub fps_avg: f32,
    pub frametime_ms: f32,
    pub _reserved: [u8; 68],
}

const _: () = assert!(std::mem::size_of::<AlcorTelemetryHeaderV1>() == TELEMETRY_JSON_OFFSET);

struct ShmMapping {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    seq: u32,
}

// SAFETY: Access is strictly serialized behind `SHM_STATE` Mutex.
unsafe impl Send for ShmMapping {}

impl ShmMapping {
    fn open(name: PCWSTR) -> Option<Self> {
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                TELEMETRY_SHM_SIZE as u32,
                name,
            )
            .ok()?;
            let view = MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, TELEMETRY_SHM_SIZE);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return None;
            }
            // Zero-initialize mapping before first write so readers see `seq == 0` (offline).
            std::ptr::write_bytes(view.Value as *mut u8, 0, TELEMETRY_SHM_SIZE);
            Some(Self {
                handle,
                view,
                seq: 0,
            })
        }
    }

    fn write_snapshot(&mut self, mut header: AlcorTelemetryHeaderV1, json_bytes: &[u8]) {
        let base = self.view.Value as *mut u8;
        if base.is_null() {
            return;
        }
        let next_even = self.seq.wrapping_add(2);
        let next_even = if next_even == 0 { 2 } else { next_even };
        let odd = next_even - 1;
        let payload: &[u8] = if json_bytes.len() <= TELEMETRY_MAX_JSON_LEN {
            json_bytes
        } else {
            // Never slice mid-UTF-8 / mid-JSON; publish a tiny valid JSON sentinel instead.
            br#"{"truncated":true}"#
        };
        let len = payload.len();
        header.json_offset = TELEMETRY_JSON_OFFSET as u32;
        header.json_len = len as u32;
        header.seq = odd;

        unsafe {
            let seq_off = std::mem::offset_of!(AlcorTelemetryHeaderV1, seq);
            let seq_ptr = base.add(seq_off) as *const AtomicU32;
            // 1. Begin SeqLock write (odd sequence number).
            (*seq_ptr).store(odd, Ordering::Release);
            fence(Ordering::SeqCst);

            // 2. Write header bytes around `seq` (without non-atomic overwrite of `seq`) + JSON payload.
            let hdr_bytes = (&header as *const AlcorTelemetryHeaderV1).cast::<u8>();
            if seq_off > 0 {
                std::ptr::copy_nonoverlapping(hdr_bytes, base, seq_off);
            }
            let after_seq = seq_off + std::mem::size_of::<u32>();
            if TELEMETRY_JSON_OFFSET > after_seq {
                std::ptr::copy_nonoverlapping(
                    hdr_bytes.add(after_seq),
                    base.add(after_seq),
                    TELEMETRY_JSON_OFFSET - after_seq,
                );
            }
            if len > 0 {
                std::ptr::copy_nonoverlapping(
                    payload.as_ptr(),
                    base.add(TELEMETRY_JSON_OFFSET),
                    len,
                );
            }

            // 3. Commit SeqLock write (even sequence number).
            fence(Ordering::Release);
            (*seq_ptr).store(next_even, Ordering::Release);
        }
        self.seq = next_even;
    }

    fn mark_offline(&mut self) {
        let base = self.view.Value as *mut u8;
        if base.is_null() {
            return;
        }
        unsafe {
            let flags_ptr =
                base.add(std::mem::offset_of!(AlcorTelemetryHeaderV1, flags)) as *const AtomicU32;
            let seq_ptr =
                base.add(std::mem::offset_of!(AlcorTelemetryHeaderV1, seq)) as *const AtomicU32;
            (*flags_ptr).store(0, Ordering::Release);
            (*seq_ptr).store(0, Ordering::Release);
        }
    }
}

impl Drop for ShmMapping {
    fn drop(&mut self) {
        self.mark_offline();
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
            }
            if !self.handle.is_invalid() && !self.handle.0.is_null() {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static SHM_STATE: Mutex<Option<ShmMapping>> = Mutex::new(None);

/// Enables or disables the `Local\AlcorTelemetryV1` shared memory interface.
/// Disabling marks the mapping offline and releases the kernel section immediately.
pub fn set_enabled(enabled: bool) {
    let prev = ENABLED.swap(enabled, Ordering::AcqRel);
    if !enabled {
        if let Ok(mut g) = SHM_STATE.lock() {
            *g = None;
        }
        if prev {
            log::info!("Local telemetry shared memory disabled and released");
        }
        return;
    }
    if let Ok(mut g) = SHM_STATE.lock()
        && g.is_none()
    {
        *g = ShmMapping::open(w!("Local\\AlcorTelemetryV1"));
        if g.is_some() {
            log::info!("Local telemetry shared memory active: {TELEMETRY_SHM_NAME}");
        } else {
            log::warn!("Failed to create local telemetry shared memory");
        }
    }
}

/// Closes and marks offline on application exit.
pub fn shutdown() {
    set_enabled(false);
}

fn opt_f32(v: Option<f32>) -> f32 {
    v.filter(|x| x.is_finite()).unwrap_or(f32::NAN)
}

fn build_header_and_json(
    snapshot: &Snapshot,
    fps: Option<&FpsSnapshot>,
    rtss: Option<&RtssSample>,
    sample_interval_ms: u32,
) -> (AlcorTelemetryHeaderV1, Vec<u8>) {
    let sys = &snapshot.system;
    let hw = &snapshot.hardware;

    let on_ac = alcor_core::qos::is_on_ac_power();
    let mem_used_mb = sys.mem_used as f32 / (1024.0 * 1024.0);
    let mem_total_mb = sys.mem_total as f32 / (1024.0 * 1024.0);
    let mem_percent = if sys.mem_total > 0 {
        (sys.mem_used as f64 / sys.mem_total as f64 * 100.0) as f32
    } else {
        0.0
    };

    let cpu_temp = hw.cpu_sensors.as_ref().and_then(|s| s.package_celsius);
    let cpu_power = hw
        .power
        .package
        .or(hw.power.cores)
        .or_else(|| hw.cpu_sensors.as_ref().and_then(|s| s.package_watts));
    let cpu_clock = hw.cpu_mhz.map(|m| m as f32);

    // Pick primary GPU (prefer discrete/active GPU with highest dedicated VRAM, fallback to first).
    let primary_gpu = hw
        .gpus
        .iter()
        .max_by_key(|g| g.info.dedicated_total)
        .or_else(|| hw.gpus.first());

    let (gpu_util, gpu_temp, gpu_clock, gpu_power, gpu_fan, vram_used_mb, vram_total_mb, vram_pct) =
        if let Some(g) = primary_gpu {
            let used = g.dedicated_used as f32 / (1024.0 * 1024.0);
            let total = g.info.dedicated_total as f32 / (1024.0 * 1024.0);
            let pct = if g.info.dedicated_total > 0 {
                (g.dedicated_used as f64 / g.info.dedicated_total as f64 * 100.0) as f32
            } else {
                f32::NAN
            };
            (
                g.util,
                opt_f32(g.temperature),
                opt_f32(g.clock_mhz),
                opt_f32(g.board_power),
                opt_f32(g.fan_rpm.map(|r| r as f32)),
                used,
                total,
                pct,
            )
        } else {
            (
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
            )
        };

    let primary_npu = hw.npus.first();
    let npu_pct = primary_npu
        .and_then(|n| n.util)
        .filter(|x| x.is_finite())
        .unwrap_or(f32::NAN);

    let primary_bat = hw.batteries.first();
    let (bat_pct, bat_power_w, bat_rem_mins) = if let Some(b) = primary_bat {
        (
            b.percent,
            b.rate.map(|mw| mw as f32 / 1000.0).unwrap_or(f32::NAN),
            b.remaining.map(|s| (s / 60) as i32).unwrap_or(-1),
        )
    } else {
        (f32::NAN, f32::NAN, -1)
    };

    let disk_read_bps: u64 = hw.disks.iter().filter_map(|d| d.read).sum();
    let disk_write_bps: u64 = hw.disks.iter().filter_map(|d| d.write).sum();
    let net_rx_bps: u64 = hw.nics.iter().map(|n| n.rx).sum();
    let net_tx_bps: u64 = hw.nics.iter().map(|n| n.tx).sum();

    let fps_active = rtss.is_some() || fps.is_some_and(|f| f.active);
    let (fps_val, low1_val, low01_val, avg_val, ft_val, api_str, fps_src) = if let Some(r) = rtss {
        (
            r.fps,
            r.low_1_fps,
            r.low_01_fps,
            r.avg_fps,
            r.frametime_ms,
            Some(r.api),
            "rtss",
        )
    } else if let Some(f) = fps.filter(|f| f.active) {
        (
            f.fps,
            f.fps_1_percent_low,
            f32::NAN,
            f32::NAN,
            f.frametime_ms,
            None,
            "etw",
        )
    } else {
        (
            f32::NAN,
            f32::NAN,
            f32::NAN,
            f32::NAN,
            f32::NAN,
            None,
            "none",
        )
    };

    let mut flags = FLAG_ONLINE;
    if on_ac {
        flags |= FLAG_ON_AC_POWER;
    }
    if fps_active {
        flags |= FLAG_FPS_ACTIVE | FLAG_GAME_ACTIVE;
    }
    if rtss.is_some() {
        flags |= FLAG_RTSS_SOURCE;
    }
    if primary_bat.is_some() {
        flags |= FLAG_BATTERY_PRESENT;
    }
    if primary_npu.is_some() {
        flags |= FLAG_NPU_PRESENT;
    }

    let gpus_json: Vec<_> = hw
        .gpus
        .iter()
        .take(4)
        .map(|g| {
            let used_mb = (g.dedicated_used as f64 / (1024.0 * 1024.0) * 10.0).round() / 10.0;
            let total_mb = (g.info.dedicated_total as f64 / (1024.0 * 1024.0) * 10.0).round() / 10.0;
            let pct = (g.info.dedicated_total > 0)
                .then(|| (g.dedicated_used as f64 / g.info.dedicated_total as f64 * 1000.0).round() / 10.0);
            json!({
                "name": g.info.name,
                "utilPercent": (g.util * 10.0).round() / 10.0,
                "tempC": g.temperature.map(|t| (t * 10.0).round() / 10.0),
                "clockMhz": g.clock_mhz.map(|c| c.round()),
                "powerW": g.board_power.map(|w| (w * 10.0).round() / 10.0),
                "fanRpm": g.fan_rpm,
                "vramUsedMb": used_mb,
                "vramTotalMb": total_mb,
                "vramPercent": pct,
            })
        })
        .collect();

    let disks_json: Vec<_> = hw
        .disks
        .iter()
        .take(4)
        .map(|d| {
            json!({
                "name": d.info.model,
                "activePercent": d.active.map(|a| (a * 10.0).round() / 10.0),
                "tempC": d.temperature.map(|t| (t * 10.0).round() / 10.0),
                "readBps": d.read,
                "writeBps": d.write,
            })
        })
        .collect();

    let primary_nic = hw
        .nics
        .iter()
        .max_by_key(|n| n.rx.saturating_add(n.tx))
        .or_else(|| hw.nics.first());

    let npus_json: Vec<_> = hw
        .npus
        .iter()
        .take(2)
        .map(|n| {
            json!({
                "name": n.name,
                "utilPercent": n.util.map(|u| (u * 10.0).round() / 10.0),
            })
        })
        .collect();

    let payload = json!({
        "version": 1,
        "timestampMs": snapshot.timestamp,
        "sampleIntervalMs": sample_interval_ms,
        "onAcPower": on_ac,
        "gameActive": fps_active,
        "system": {
            "uptimeSecs": sys.uptime_ms / 1000,
            "processes": sys.process_count,
            "threads": sys.thread_count,
            "handles": sys.handle_count,
        },
        "cpu": {
            "name": hw.cpu.name,
            "logicalCores": sys.logical_cpus,
            "utilPercent": (sys.cpu * 10.0).round() / 10.0,
            "tempC": cpu_temp.map(|t| (t * 10.0).round() / 10.0),
            "clockMhz": hw.cpu_mhz,
            "powerW": cpu_power.map(|w| (w * 10.0).round() / 10.0),
        },
        "memory": {
            "utilPercent": (mem_percent * 10.0).round() / 10.0,
            "usedMb": (mem_used_mb * 10.0).round() / 10.0,
            "totalMb": (mem_total_mb * 10.0).round() / 10.0,
        },
        "gpus": gpus_json,
        "npus": npus_json,
        "disk": {
            "readBps": disk_read_bps,
            "writeBps": disk_write_bps,
            "drives": disks_json,
        },
        "network": {
            "rxBps": net_rx_bps,
            "txBps": net_tx_bps,
            "activeAdapter": primary_nic.map(|n| json!({
                "name": n.info.name,
                "description": n.info.description,
                "linkMbps": n.info.link_speed / 1_000_000,
            })),
        },
        "battery": primary_bat.map(|b| json!({
            "percent": (b.percent * 10.0).round() / 10.0,
            "state": b.state,
            "pluggedIn": b.plugged_in,
            "powerW": b.rate.map(|mw| (mw as f64 / 100.0).round() / 10.0),
            "remainingMins": b.remaining.map(|s| s / 60),
        })),
        "fps": {
            "active": fps_active,
            "source": fps_src,
            "fps": fps_val.is_finite().then(|| (fps_val * 10.0).round() / 10.0),
            "low1": low1_val.is_finite().then(|| (low1_val * 10.0).round() / 10.0),
            "low01": low01_val.is_finite().then(|| (low01_val * 10.0).round() / 10.0),
            "avg": avg_val.is_finite().then(|| (avg_val * 10.0).round() / 10.0),
            "frametimeMs": ft_val.is_finite().then(|| (ft_val * 100.0).round() / 100.0),
            "api": api_str,
        }
    });
    let json_bytes = serde_json::to_vec(&payload).unwrap_or_default();

    let header = AlcorTelemetryHeaderV1 {
        magic: *b"ALCR",
        version: 1,
        seq: 0,
        flags,
        timestamp_ms: snapshot.timestamp,
        uptime_secs: sys.uptime_ms / 1000,
        sample_interval_ms,
        json_offset: TELEMETRY_JSON_OFFSET as u32,
        json_len: json_bytes.len().min(TELEMETRY_MAX_JSON_LEN) as u32,
        logical_cores: sys.logical_cpus,
        process_count: sys.process_count,
        thread_count: sys.thread_count,
        handle_count: sys.handle_count,
        battery_remaining_mins: bat_rem_mins,
        cpu_percent: sys.cpu,
        cpu_temp_c: opt_f32(cpu_temp),
        cpu_clock_mhz: opt_f32(cpu_clock),
        cpu_power_w: opt_f32(cpu_power),
        mem_percent,
        mem_used_mb,
        mem_total_mb,
        gpu_percent: gpu_util,
        gpu_temp_c: gpu_temp,
        gpu_clock_mhz: gpu_clock,
        gpu_power_w: gpu_power,
        gpu_fan_rpm: gpu_fan,
        gpu_vram_used_mb: vram_used_mb,
        gpu_vram_total_mb: vram_total_mb,
        gpu_vram_percent: vram_pct,
        npu_percent: npu_pct,
        battery_percent: bat_pct,
        battery_power_w: bat_power_w,
        disk_read_bps,
        disk_write_bps,
        net_rx_bps,
        net_tx_bps,
        fps: fps_val,
        fps_1_low: low1_val,
        fps_01_low: low01_val,
        fps_avg: avg_val,
        frametime_ms: ft_val,
        _reserved: [0u8; 68],
    };

    (header, json_bytes)
}

/// Publishes the latest snapshot into `Local\AlcorTelemetryV1`.
/// Returns immediately with a single atomic load when disabled.
pub fn publish(
    snapshot: &Snapshot,
    fps: Option<&FpsSnapshot>,
    rtss: Option<&RtssSample>,
    sample_interval_ms: u32,
) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let (header, json_bytes) = build_header_and_json(snapshot, fps, rtss, sample_interval_ms);
    if let Ok(mut g) = SHM_STATE.lock()
        && let Some(ref mut mapping) = *g
    {
        mapping.write_snapshot(header, &json_bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Memory::{FILE_MAP_READ, OpenFileMappingW};

    #[test]
    fn header_is_exact_256_bytes_and_json_contains_no_process_pii() {
        assert_eq!(std::mem::size_of::<AlcorTelemetryHeaderV1>(), 256);
        let mut snap = Snapshot::default();
        snap.timestamp = 1_760_000_000_000;
        snap.system.cpu = 27.5;
        snap.system.mem_total = 32 * 1024 * 1024 * 1024;
        snap.system.mem_used = 16 * 1024 * 1024 * 1024;
        snap.system.logical_cpus = 16;
        snap.processes.push(alcor_core::process::ProcessRow {
            pid: 9999,
            name: "secret-app.exe".into(),
            ..Default::default()
        });
        let (hdr, raw) = build_header_and_json(&snap, None, None, 1000);
        assert_eq!(&hdr.magic, b"ALCR");
        assert_eq!(hdr.version, 1);
        assert!((hdr.cpu_percent - 27.5).abs() < 0.01);
        assert!((hdr.mem_percent - 50.0).abs() < 0.01);
        let text = String::from_utf8(raw).unwrap();
        assert!(!text.contains("secret-app.exe"));
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["version"], 1);
        assert_eq!(parsed["cpu"]["logicalCores"], 16);
    }

    #[test]
    fn shared_memory_roundtrip_and_offline_cleanup() {
        let unique = format!("Local\\AlcorTelemetryTest_{}\0", std::process::id());
        let wide: Vec<u16> = unique.encode_utf16().collect();
        let mut mapping = ShmMapping::open(PCWSTR(wide.as_ptr())).expect("create test shm");

        let mut snap = Snapshot::default();
        snap.timestamp = 1_760_000_001_000;
        snap.system.cpu = 42.0;
        let fps = FpsSnapshot {
            active: true,
            target_pid: 1234,
            process_name: String::new(),
            fps: 144.0,
            fps_1_percent_low: 112.0,
            frametime_ms: 6.94,
        };
        let (hdr, json_bytes) = build_header_and_json(&snap, Some(&fps), None, 1000);
        mapping.write_snapshot(hdr, &json_bytes);

        unsafe {
            let h = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(wide.as_ptr())).expect("open");
            let v = MapViewOfFile(h, FILE_MAP_READ, 0, 0, TELEMETRY_SHM_SIZE);
            assert!(!v.Value.is_null());
            let read_hdr = std::ptr::read_volatile(v.Value as *const AlcorTelemetryHeaderV1);
            assert_eq!(&read_hdr.magic, b"ALCR");
            assert_eq!(read_hdr.seq, 2);
            assert_ne!(read_hdr.flags & FLAG_ONLINE, 0);
            assert_ne!(read_hdr.flags & FLAG_FPS_ACTIVE, 0);
            assert!((read_hdr.fps - 144.0).abs() < 0.01);
            let slice = std::slice::from_raw_parts(
                (v.Value as *const u8).add(read_hdr.json_offset as usize),
                read_hdr.json_len as usize,
            );
            let parsed: serde_json::Value = serde_json::from_slice(slice).unwrap();
            assert_eq!(parsed["fps"]["source"], "etw");
            assert_eq!(parsed["fps"]["fps"], 144.0);

            // Dropping mapping marks it offline cleanly.
            drop(mapping);
            let after = std::ptr::read_volatile(v.Value as *const AlcorTelemetryHeaderV1);
            assert_eq!(after.seq, 0);
            assert_eq!(after.flags, 0);
            let _ = UnmapViewOfFile(v);
            let _ = CloseHandle(h);
        }
    }
}
