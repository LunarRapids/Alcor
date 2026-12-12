pub mod audio;
pub mod capability;
pub mod capture;
pub mod controller;
pub mod encoder;
pub mod muxer;
pub mod ring_buffer;
pub mod toast;

use argus_app::settings::AlcorReplaySettings;
use std::path::PathBuf;

pub const AUMID: &str = "local.alcor.app";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrMode {
    AutoToneMapSdr,
    Native10BitPq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferMode {
    Auto,
    MemoryRing,
    DiskSegments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayMonitorTarget {
    ForegroundWindow,
    Primary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayResolution {
    Native,
    Uhd2160,
    Qhd1440,
    Fhd1080,
    Hd720,
}

impl ReplayResolution {
    pub fn max_height(self) -> Option<u32> {
        match self {
            Self::Native => None,
            Self::Uhd2160 => Some(2160),
            Self::Qhd1440 => Some(1440),
            Self::Fhd1080 => Some(1080),
            Self::Hd720 => Some(720),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReplayConfig {
    pub hotkey_toggle: String,
    pub hotkey_save: String,
    pub export_dir: String,
    pub temp_dir: String,
    pub duration_secs: u32,
    pub resolution: ReplayResolution,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub hdr_mode: HdrMode,
    pub capture_mic: bool,
    pub buffer_mode: BufferMode,
    pub memory_budget_mb: u32,
    pub disk_segment_secs: u8,
    pub target_monitor: ReplayMonitorTarget,
    pub dc_toast_suppressed_date: Option<String>,
}

impl From<&AlcorReplaySettings> for ReplayConfig {
    fn from(s: &AlcorReplaySettings) -> Self {
        let hdr_mode = match s.hdr_mode.as_str() {
            "native10BitPq" => HdrMode::Native10BitPq,
            _ => HdrMode::AutoToneMapSdr,
        };
        let buffer_mode = match s.buffer_mode.as_str() {
            "memoryRing" => BufferMode::MemoryRing,
            "diskSegments" => BufferMode::DiskSegments,
            _ => BufferMode::Auto,
        };
        let target_monitor = match s.target_monitor.as_str() {
            "primary" => ReplayMonitorTarget::Primary,
            _ => ReplayMonitorTarget::ForegroundWindow,
        };
        let resolution = match s.resolution.as_str() {
            "2160p" => ReplayResolution::Uhd2160,
            "1440p" => ReplayResolution::Qhd1440,
            "1080p" => ReplayResolution::Fhd1080,
            "720p" => ReplayResolution::Hd720,
            _ => ReplayResolution::Native,
        };
        Self {
            hotkey_toggle: s.hotkey_toggle.clone(),
            hotkey_save: s.hotkey_save.clone(),
            export_dir: s.export_dir.clone(),
            temp_dir: s.temp_dir.clone(),
            duration_secs: s.duration_secs.clamp(10, 1800),
            resolution,
            fps: s.fps.clamp(15, 120),
            // 0 = Auto Recommended bitrate computed from resolution, FPS and HDR mode.
            bitrate_mbps: if s.bitrate_mbps == 0 {
                0
            } else {
                s.bitrate_mbps.clamp(4, 200)
            },
            hdr_mode,
            capture_mic: s.capture_mic,
            buffer_mode,
            memory_budget_mb: s.memory_budget_mb.clamp(256, 8192),
            disk_segment_secs: s.disk_segment_secs.clamp(2, 10),
            target_monitor,
            dc_toast_suppressed_date: s.dc_toast_suppressed_date.clone(),
        }
    }
}

/// Returns the primary display's vertical pixel height (falls back to 1080).
pub fn primary_monitor_height() -> u32 {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CYSCREEN};
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        if h >= 480 {
            return h as u32;
        }
    }
    1080
}

/// Computes an optimal hardware-encoder bitrate (Mbps) from target vertical resolution,
/// frame rate, and whether native 10-bit HDR PQ encoding is enabled.
pub fn recommended_bitrate_mbps(height: u32, fps: u32, native_hdr: bool) -> u32 {
    let base: u32 = if height >= 2000 {
        if fps >= 100 {
            100
        } else if fps >= 50 {
            65
        } else {
            40
        }
    } else if height >= 1350 {
        if fps >= 100 {
            56
        } else if fps >= 50 {
            36
        } else {
            24
        }
    } else if height >= 980 {
        if fps >= 100 {
            36
        } else if fps >= 50 {
            22
        } else {
            14
        }
    } else if fps >= 100 {
        20
    } else if fps >= 50 {
        12
    } else {
        8
    };
    let adjusted = if native_hdr {
        ((base as f32) * 1.2).round() as u32
    } else {
        base
    };
    adjusted.clamp(4, 200)
}

/// Resolves the effective replay bitrate in Mbps (`0` => recommended for resolution/fps/HDR).
pub fn resolve_effective_bitrate_mbps(
    configured_mbps: u32,
    resolution: ReplayResolution,
    actual_height: Option<u32>,
    fps: u32,
    hdr_mode: HdrMode,
) -> u32 {
    if configured_mbps > 0 {
        return configured_mbps.clamp(4, 200);
    }
    let eff_height = actual_height
        .or_else(|| resolution.max_height())
        .unwrap_or_else(primary_monitor_height);
    recommended_bitrate_mbps(eff_height, fps, hdr_mode == HdrMode::Native10BitPq)
}

pub fn resolve_replay_tmp_dir(custom: &str) -> PathBuf {
    let resolved = argus_app::settings::ensure_portable_replay_dir(
        custom,
        argus_app::settings::default_replay_cache_dir(),
    );
    PathBuf::from(resolved)
}

pub fn resolve_replay_export_dir(custom: &str) -> PathBuf {
    let resolved = argus_app::settings::ensure_portable_replay_dir(
        custom,
        argus_app::settings::default_videos_dir(),
    );
    PathBuf::from(resolved)
}
