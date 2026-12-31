pub mod audio;
pub mod capability;
pub mod capture;
pub mod controller;
pub mod encoder;
pub mod muxer;
pub mod ring_buffer;
pub mod toast;

use alcor_app::settings::AlcorReplaySettings;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayMonitorTarget {
    Primary,
    Device(String),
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
    pub record_hotkey_toggle: String,
    pub record_hotkey_pause: String,
    pub mic_mute_hotkey: String,
    pub export_dir: String,
    pub temp_dir: String,
    pub duration_secs: u32,
    pub resolution: ReplayResolution,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub hdr_mode: HdrMode,
    pub capture_system_audio: bool,
    pub system_audio_device_id: String,
    pub system_audio_volume_pct: u16,
    pub capture_mic: bool,
    pub mic_device_id: String,
    pub mic_gain_pct: u16,
    pub mic_noise_gate_enabled: bool,
    pub mic_noise_gate_pct: u8,
    pub mic_ducking_enabled: bool,
    pub mic_ducking_target_pct: u8,
    pub dual_audio_tracks: bool,
    pub capture_cursor: bool,
    pub record_indicator: bool,
    pub buffer_mode: BufferMode,
    pub memory_budget_mb: u32,
    pub disk_segment_secs: u8,
    pub target_monitor: ReplayMonitorTarget,
    pub organize_by_app: bool,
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
        let target_monitor = match s.target_monitor.trim().strip_prefix("device:") {
            Some(dev) if !dev.trim().is_empty() => ReplayMonitorTarget::Device(dev.trim().into()),
            _ => ReplayMonitorTarget::Primary,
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
            record_hotkey_toggle: s.record_hotkey_toggle.clone(),
            record_hotkey_pause: s.record_hotkey_pause.clone(),
            mic_mute_hotkey: s.mic_mute_hotkey.clone(),
            export_dir: s.export_dir.clone(),
            temp_dir: s.temp_dir.clone(),
            duration_secs: s.duration_secs.clamp(15, 600),
            resolution,
            fps: s.fps.clamp(15, 120),
            // 0 = Auto Recommended bitrate computed from resolution, FPS and HDR mode.
            bitrate_mbps: if s.bitrate_mbps == 0 {
                0
            } else {
                s.bitrate_mbps.clamp(4, 200)
            },
            hdr_mode,
            capture_system_audio: s.capture_system_audio,
            system_audio_device_id: s.system_audio_device_id.clone(),
            system_audio_volume_pct: s.system_audio_volume_pct.min(150),
            capture_mic: s.capture_mic,
            mic_device_id: s.mic_device_id.clone(),
            mic_gain_pct: s.mic_gain_pct.min(200),
            mic_noise_gate_enabled: s.mic_noise_gate_enabled,
            mic_noise_gate_pct: s.mic_noise_gate_pct.clamp(10, 80),
            mic_ducking_enabled: s.mic_ducking_enabled,
            mic_ducking_target_pct: s.mic_ducking_target_pct.clamp(10, 80),
            dual_audio_tracks: s.dual_audio_tracks,
            capture_cursor: s.capture_cursor,
            record_indicator: s.record_indicator,
            buffer_mode,
            memory_budget_mb: s.memory_budget_mb.clamp(256, 8192),
            disk_segment_secs: s.disk_segment_secs.clamp(2, 10),
            target_monitor,
            organize_by_app: s.organize_by_app,
            dc_toast_suppressed_date: s.dc_toast_suppressed_date.clone(),
        }
    }
}

/// Returns the primary display's true physical vertical pixel height (immune to Windows DPI
/// scaling via `EnumDisplaySettingsW`), falling back to `GetSystemMetrics` or 1080.
pub fn primary_monitor_height() -> u32 {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Gdi::{
            DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CYSCREEN};
        unsafe {
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm).as_bool()
                && dm.dmPelsHeight >= 480
            {
                return dm.dmPelsHeight;
            }
            let h = GetSystemMetrics(SM_CYSCREEN);
            if h >= 480 {
                return h as u32;
            }
        }
    }
    1080
}

/// Computes a balanced hardware-encoder bitrate (Mbps) aligned with NVIDIA App (ShadowPlay)
/// visual quality and file-size targets for AV1 / HEVC / H.264 from target vertical resolution,
/// frame rate, and whether native 10-bit HDR PQ encoding is enabled.
/// Paired with Peak-Constrained VBR (1.5x peak headroom), high-motion 3D scenes stay crisp
/// while keeping 5-minute replay files compact.
pub fn recommended_bitrate_mbps(height: u32, fps: u32, native_hdr: bool) -> u32 {
    let base: u32 = if height >= 2000 {
        if fps >= 100 {
            72
        } else if fps >= 50 {
            48
        } else {
            30
        }
    } else if height >= 1350 {
        if fps >= 100 {
            42
        } else if fps >= 50 {
            28
        } else {
            18
        }
    } else if height >= 980 {
        if fps >= 100 {
            28
        } else if fps >= 50 {
            18
        } else {
            12
        }
    } else if fps >= 100 {
        16
    } else if fps >= 50 {
        10
    } else {
        6
    };
    let adjusted = if native_hdr {
        ((base as f32) * 1.15).round() as u32
    } else {
        base
    };
    adjusted.clamp(4, 200)
}

/// Resolves the effective replay bitrate in Mbps (`0` => auto-recommended for resolution/fps/HDR).
/// Never assumes upscaling beyond the native monitor height when `actual_height` is `None`.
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
    let eff_height = actual_height.unwrap_or_else(|| {
        let native_h = primary_monitor_height();
        resolution
            .max_height()
            .map(|cap| cap.min(native_h))
            .unwrap_or(native_h)
    });
    recommended_bitrate_mbps(eff_height, fps, hdr_mode == HdrMode::Native10BitPq)
}

pub fn resolve_replay_tmp_dir(custom: &str) -> PathBuf {
    let resolved = alcor_app::settings::ensure_portable_replay_dir(
        custom,
        alcor_app::settings::default_replay_cache_dir(),
    );
    PathBuf::from(resolved)
}

pub fn resolve_replay_export_dir(custom: &str) -> PathBuf {
    let resolved = alcor_app::settings::ensure_portable_replay_dir(
        custom,
        alcor_app::settings::default_replay_export_dir(),
    );
    PathBuf::from(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::{
        AdmissionResult, VideoCodec, get_adapter_by_index, probe_hardware_encoder_admission,
    };
    use crate::encoder::HardwareVideoEncoder;
    use crate::muxer::export_segments_to_mp4;
    use crate::ring_buffer::DualModeRingBuffer;
    use std::time::Instant;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Multithread,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
    use windows::core::Interface;

    #[test]
    fn auto_bitrate_tracks_resolution_fps_and_hdr() {
        // NVIDIA App-aligned compact high-quality SDR tiers
        assert_eq!(recommended_bitrate_mbps(720, 30, false), 6);
        assert_eq!(recommended_bitrate_mbps(720, 60, false), 10);
        assert_eq!(recommended_bitrate_mbps(1080, 30, false), 12);
        assert_eq!(recommended_bitrate_mbps(1080, 60, false), 18);
        assert_eq!(recommended_bitrate_mbps(1080, 120, false), 28);
        assert_eq!(recommended_bitrate_mbps(1440, 60, false), 28);
        assert_eq!(recommended_bitrate_mbps(2160, 60, false), 48);
        assert_eq!(recommended_bitrate_mbps(2160, 120, false), 72);
        // Native 10-bit PQ HDR gets +15% boost
        assert_eq!(recommended_bitrate_mbps(1080, 60, true), 21);
        assert_eq!(recommended_bitrate_mbps(2160, 60, true), 55);

        // Configured 0 = auto mode, switches dynamically with actual height / fps / HDR
        assert_eq!(
            resolve_effective_bitrate_mbps(
                0,
                ReplayResolution::Fhd1080,
                Some(1080),
                60,
                HdrMode::AutoToneMapSdr
            ),
            18
        );
        assert_eq!(
            resolve_effective_bitrate_mbps(
                0,
                ReplayResolution::Uhd2160,
                Some(2160),
                60,
                HdrMode::Native10BitPq
            ),
            55
        );
        // Non-zero manual bitrate overrides auto
        assert_eq!(
            resolve_effective_bitrate_mbps(
                64,
                ReplayResolution::Uhd2160,
                Some(2160),
                120,
                HdrMode::Native10BitPq
            ),
            64
        );
    }

    #[test]
    fn offscreen_hw_encode_1080p60_monotonic_and_zero_drop() {
        let AdmissionResult::Supported {
            target,
            codec,
            backend_label,
        } = probe_hardware_encoder_admission(false)
        else {
            // Skip cleanly on headless CI runners without a hardware encoder.
            return;
        };

        let adapter = get_adapter_by_index(target.adapter_index).unwrap();
        let (device, _context) = unsafe {
            let mut dev = None;
            let mut ctx = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
            .unwrap();
            let dev = dev.unwrap();
            if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            (dev, ctx.unwrap())
        };

        let width = 1920u32;
        let height = 1080u32;
        let fps = 60u32;
        let bitrate = 22u32;

        let mut pool = Vec::new();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        for _ in 0..12 {
            let mut tex = None;
            unsafe {
                device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap();
            }
            pool.push(tex.unwrap());
        }

        let mut candidates = vec![codec];
        if !candidates.contains(&VideoCodec::Hevc) {
            candidates.push(VideoCodec::Hevc);
        }
        if !candidates.contains(&VideoCodec::H264) {
            candidates.push(VideoCodec::H264);
        }
        let mut chosen = codec;
        let mut encoder = None;
        for cand in candidates {
            if let Ok(enc) = HardwareVideoEncoder::new(
                &device,
                target.vendor,
                cand,
                width,
                height,
                fps,
                bitrate,
                false,
            ) {
                chosen = cand;
                encoder = Some(enc);
                break;
            }
        }
        let encoder = encoder.expect("HardwareVideoEncoder should initialize on supported GPU");

        let tmp_dir =
            std::env::temp_dir().join(format!("alcor-replay-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let mut ring =
            DualModeRingBuffer::new(BufferMode::DiskSegments, 15, 2, bitrate, tmp_dir.clone());

        let total_frames = 180u64; // 3 seconds @ 60fps
        let frame_us = 1_000_000u64 / fps as u64;
        let mut latencies_us = Vec::with_capacity(total_frames as usize);
        let mut all_packets = Vec::with_capacity(total_frames as usize);

        // Push matching 48kHz stereo audio chunks (100ms each) to exercise chronological A/V
        // interleaving and AAC muxing end-to-end.
        for s in 0..30u64 {
            let chunk_qpc = 1_000_000 + s * 100_000;
            let pcm = vec![0.01f32; 4800 * 2];
            ring.push_audio(crate::audio::AudioChunk {
                qpc_us: chunk_qpc,
                sample_rate: crate::audio::TARGET_SAMPLE_RATE,
                channels: crate::audio::TARGET_CHANNELS,
                track: 0,
                pcm_f32: pcm,
                silent_frames: 0,
            });
        }

        let wall_start = Instant::now();
        for i in 0..total_frames {
            let tex = &pool[(i as usize) % pool.len()];
            let qpc_us = 1_000_000 + (i * 1_000_000) / fps as u64;
            let t0 = Instant::now();
            let pkts = encoder
                .encode_texture(tex, qpc_us, frame_us)
                .expect("encode_texture should succeed");
            latencies_us.push(t0.elapsed().as_micros() as u64);
            for p in pkts {
                all_packets.push(p.clone());
                ring.push_video(p);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
        for p in encoder.drain_ready_packets(1_000_000 + total_frames * frame_us, frame_us) {
            all_packets.push(p.clone());
            ring.push_video(p);
        }
        let total_wall_ms = wall_start.elapsed().as_millis();

        latencies_us.sort_unstable();
        let p50_us = latencies_us[latencies_us.len() / 2];
        let p95_us = latencies_us[(latencies_us.len() * 95) / 100];
        let max_us = *latencies_us.last().unwrap_or(&0);
        let keyframes = all_packets.iter().filter(|p| p.is_keyframe).count();

        let mut inversions = 0usize;
        for w in all_packets.windows(2) {
            if w[1].qpc_us <= w[0].qpc_us {
                inversions += 1;
            }
        }

        println!(
            "[HW ENCODE TEST] backend={backend_label} chosen={chosen:?} in={total_frames} out={} keyframes={keyframes} inversions={inversions} wall={total_wall_ms}ms latency_us(p50={p50_us}, p95={p95_us}, max={max_us})",
            all_packets.len()
        );

        assert!(
            all_packets.len() >= (total_frames as usize - 4),
            "expected near-zero frame loss, got {} of {total_frames}",
            all_packets.len()
        );
        assert_eq!(
            inversions, 0,
            "PTS must be strictly monotonic (zero B-frame inversion)"
        );
        assert!(keyframes >= 1, "expected at least 1 keyframe");

        // Export to MP4 via async DiskSegments ring snapshot
        let mp4_path = tmp_dir.join("test_out.mp4");
        let segs = ring.snapshot_for_export();
        let seq_hdr = encoder.sequence_header();
        export_segments_to_mp4(
            &mp4_path,
            &segs,
            chosen,
            width,
            height,
            fps,
            bitrate,
            false,
            seq_hdr.as_deref(),
        )
        .expect("MP4 export should succeed");
        let mp4_bytes = std::fs::read(&mp4_path).expect("exported MP4 should exist");
        assert!(
            mp4_bytes.len() > 8192,
            "exported MP4 unexpectedly tiny: {}",
            mp4_bytes.len()
        );
        assert!(
            mp4_bytes.windows(4).any(|w| w == b"ftyp"),
            "MP4 missing ftyp box"
        );
        assert!(
            mp4_bytes.windows(4).any(|w| w == b"moov"),
            "MP4 missing moov box"
        );
        println!(
            "[MP4 EXPORT TEST] wrote {} bytes to {}",
            mp4_bytes.len(),
            mp4_path.display()
        );

        drop(ring);
        drop(encoder);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
