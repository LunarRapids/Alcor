use crate::audio::{AudioChunk, TARGET_CHANNELS, TARGET_SAMPLE_RATE};
use crate::capability::VideoCodec;
use crate::encoder::EncodedVideoPacket;
use crate::ring_buffer::ReplaySegment;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFSinkWriter, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING, MF_VERSION,
    MFAudioFormat_AAC, MFAudioFormat_Float, MFCreateAttributes, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Audio,
    MFMediaType_Video, MFNominalRange_16_235, MFSTARTUP_LITE, MFShutdown, MFStartup,
    MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoInterlace_Progressive,
    MFVideoPrimaries_BT709, MFVideoPrimaries_BT2020, MFVideoTransFunc_709, MFVideoTransFunc_2084,
    MFVideoTransferMatrix_BT709, MFVideoTransferMatrix_BT2020_10,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::PCWSTR;

struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    fn init_mta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            initialized: hr.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}

enum AudioPayload<'a> {
    Silence,
    StereoF32(&'a [f32]),
    OwnedStereoF32(Vec<f32>),
}

struct PlannedAudioSample<'a> {
    rel_us: u64,
    start_frame: u64,
    frames: usize,
    payload: AudioPayload<'a>,
}

/// Computes a single constant linear makeup gain across the entire clip so quiet WASAPI
/// loopback recordings (e.g. from Windows 11 audio drivers/APOs that attenuate loopback with
/// the master volume slider) are restored to normal playback loudness without clipping,
/// dynamic-range pumping, or amplifying silent recordings.
fn compute_clip_makeup_gain(ops: &[PlannedAudioSample<'_>]) -> f32 {
    let mut peak = 0.0f32;
    let mut sq_sum = 0.0f64;
    let mut active_samples = 0u64;
    for op in ops {
        let slice: &[f32] = match &op.payload {
            AudioPayload::StereoF32(s) => s,
            AudioPayload::OwnedStereoF32(v) => v.as_slice(),
            AudioPayload::Silence => continue,
        };
        for &s in slice {
            let a = s.abs();
            if a > peak {
                peak = a;
            }
            if a >= 0.001 {
                sq_sum += (a as f64) * (a as f64);
                active_samples += 1;
            }
        }
    }
    // Never amplify silent / noise-floor-only clips, and leave already-normal clips untouched.
    if peak < 0.003 || peak >= 0.50 || active_samples < 4_800 {
        return 1.0;
    }
    let active_rms = (sq_sum / active_samples as f64).sqrt() as f32;
    if active_rms <= 1e-4 || active_rms >= 0.14 {
        return 1.0;
    }
    let gain_for_rms = 0.16 / active_rms; // Target -16 dBFS active RMS
    let gain_peak_cap = 0.89 / peak; // Hard ceiling at -1.0 dBFS (zero clipping)
    let gain = gain_for_rms.min(gain_peak_cap).clamp(1.0, 12.0);
    if gain <= 1.08 { 1.0 } else { gain }
}

unsafe fn write_planned_audio_sample(
    writer: &IMFSinkWriter,
    stream_idx: u32,
    sample_rate: u32,
    channels: usize,
    op: &PlannedAudioSample<'_>,
    gain: f32,
) -> anyhow::Result<()> {
    if op.frames == 0 {
        return Ok(());
    }
    let sample_count = op.frames * channels;
    let byte_len = sample_count * 4;
    let buf = unsafe { MFCreateMemoryBuffer(byte_len as u32)? };
    let mut ptr = std::ptr::null_mut();
    let unit_gain = (gain - 1.0).abs() <= 1e-3;
    unsafe {
        buf.Lock(&mut ptr, None, None)?;
        match &op.payload {
            AudioPayload::StereoF32(pcm) => {
                if unit_gain {
                    std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, ptr, byte_len);
                } else {
                    let dst = std::slice::from_raw_parts_mut(ptr as *mut f32, sample_count);
                    for (d, &s) in dst.iter_mut().zip(pcm.iter()) {
                        *d = (s * gain).clamp(-0.98, 0.98);
                    }
                }
            }
            AudioPayload::OwnedStereoF32(pcm) => {
                if unit_gain {
                    std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, ptr, byte_len);
                } else {
                    let dst = std::slice::from_raw_parts_mut(ptr as *mut f32, sample_count);
                    for (d, &s) in dst.iter_mut().zip(pcm.iter()) {
                        *d = (s * gain).clamp(-0.98, 0.98);
                    }
                }
            }
            AudioPayload::Silence => {
                std::ptr::write_bytes(ptr, 0, byte_len);
            }
        }
        buf.Unlock()?;
        buf.SetCurrentLength(byte_len as u32)?;
    }

    let sample_time_100ns = ((op.start_frame as u128 * 10_000_000) / sample_rate as u128) as i64;
    let dur_100ns = ((op.frames as u128 * 10_000_000) / sample_rate as u128) as i64;

    let sample = unsafe { MFCreateSample()? };
    unsafe {
        sample.AddBuffer(&buf)?;
        sample.SetSampleTime(sample_time_100ns)?;
        sample.SetSampleDuration(dur_100ns)?;
        writer.WriteSample(stream_idx, &sample)?;
    }
    Ok(())
}

fn push_silence_ops(
    ops: &mut Vec<PlannedAudioSample<'_>>,
    sr: u32,
    written_frames: &mut u64,
    mut total_frames: u64,
) {
    // Emit in 100ms (4800-frame) chunks so MF AAC encoder processes smoothly without giant buffers.
    const CHUNK_FRAMES: u64 = 4800;
    while total_frames > 0 {
        let step = total_frames.min(CHUNK_FRAMES) as usize;
        let rel_us = ((*written_frames as u128 * 1_000_000) / sr as u128) as u64;
        ops.push(PlannedAudioSample {
            rel_us,
            start_frame: *written_frames,
            frames: step,
            payload: AudioPayload::Silence,
        });
        *written_frames = written_frames.saturating_add(step as u64);
        total_frames -= step as u64;
    }
}

/// Builds a strictly continuous, sample-counted 48kHz stereo audio schedule aligned to
/// `origin_qpc_us` (bridging gaps with silence and trimming overlaps) without cloning PCM buffers.
fn plan_audio_stream<'a>(
    audio_chunks: &[&'a AudioChunk],
    origin_qpc_us: u64,
    video_end_us: u64,
    sr: u32,
    ch_usize: usize,
) -> Vec<PlannedAudioSample<'a>> {
    let mut ops = Vec::with_capacity(audio_chunks.len() + 16);
    let mut written_frames: u64 = 0;
    let tolerance_frames: u64 = (sr as u64 * 20) / 1000;

    for chunk in audio_chunks {
        let chunk_ch = chunk.channels.max(1) as usize;
        let chunk_sr = chunk.sample_rate.max(1) as u64;
        let (total_frames, is_silent) = if !chunk.pcm_f32.is_empty() {
            (chunk.pcm_f32.len() / chunk_ch, false)
        } else if chunk.silent_frames > 0 {
            (chunk.silent_frames as usize, true)
        } else {
            continue;
        };
        if total_frames == 0 {
            continue;
        }
        let chunk_dur_us = ((total_frames as u64) * 1_000_000) / chunk_sr;
        let chunk_end_qpc = chunk.qpc_us.saturating_add(chunk_dur_us);
        if chunk_end_qpc <= origin_qpc_us {
            continue;
        }

        let mut start_frame = 0usize;
        let effective_qpc = if chunk.qpc_us < origin_qpc_us {
            let skip_us = origin_qpc_us - chunk.qpc_us;
            let skip_f = ((skip_us as u128 * chunk_sr as u128) / 1_000_000) as usize;
            if skip_f >= total_frames {
                continue;
            }
            start_frame = skip_f;
            origin_qpc_us
        } else {
            chunk.qpc_us
        };

        let rel_us = effective_qpc.saturating_sub(origin_qpc_us);
        let target_frame = ((rel_us as u128 * sr as u128) / 1_000_000) as u64;

        if target_frame > written_frames.saturating_add(tolerance_frames) {
            let gap = target_frame - written_frames;
            push_silence_ops(&mut ops, sr, &mut written_frames, gap);
        } else if written_frames > target_frame.saturating_add(tolerance_frames) {
            let overlap = (written_frames - target_frame) as usize;
            if start_frame + overlap >= total_frames {
                continue;
            }
            start_frame += overlap;
        }

        let rem_frames = total_frames - start_frame;
        if rem_frames == 0 {
            continue;
        }

        if is_silent {
            push_silence_ops(&mut ops, sr, &mut written_frames, rem_frames as u64);
        } else if chunk_ch == ch_usize {
            let slice = &chunk.pcm_f32[start_frame * ch_usize..];
            let sample_rel_us = ((written_frames as u128 * 1_000_000) / sr as u128) as u64;
            ops.push(PlannedAudioSample {
                rel_us: sample_rel_us,
                start_frame: written_frames,
                frames: rem_frames,
                payload: AudioPayload::StereoF32(slice),
            });
            written_frames = written_frames.saturating_add(rem_frames as u64);
        } else {
            let mut tmp = Vec::with_capacity(rem_frames * ch_usize);
            for f in start_frame..total_frames {
                let l = chunk.pcm_f32[f * chunk_ch];
                let r = if chunk_ch >= 2 {
                    chunk.pcm_f32[f * chunk_ch + 1]
                } else {
                    l
                };
                tmp.push(l);
                tmp.push(r);
            }
            let sample_rel_us = ((written_frames as u128 * 1_000_000) / sr as u128) as u64;
            ops.push(PlannedAudioSample {
                rel_us: sample_rel_us,
                start_frame: written_frames,
                frames: rem_frames,
                payload: AudioPayload::OwnedStereoF32(tmp),
            });
            written_frames = written_frames.saturating_add(rem_frames as u64);
        }
    }

    // Pad trailing silence if audio ended slightly earlier than video
    let video_end_frames = ((video_end_us as u128 * sr as u128) / 1_000_000) as u64;
    if video_end_frames > written_frames.saturating_add(tolerance_frames) {
        let pad = (video_end_frames - written_frames).min(sr as u64 * 10);
        push_silence_ops(&mut ops, sr, &mut written_frames, pad);
    }

    ops
}

/// Stateful sample-counted scheduler for live MP4 recording audio chunks.
/// Guarantees strictly monotonic `start_frame` values across chunks, bridges
/// silence gaps, trims overlaps, and stays pause-aware.
struct LiveAudioScheduler {
    sr: u32,
    channels: usize,
    written_frames: u64,
}

impl LiveAudioScheduler {
    fn new(sr: u32, channels: usize) -> Self {
        Self {
            sr: sr.max(1),
            channels: channels.max(1),
            written_frames: 0,
        }
    }

    fn schedule_chunk<'a>(
        &mut self,
        chunk: &'a AudioChunk,
        origin_qpc_us: u64,
        total_paused_us: u64,
    ) -> Vec<PlannedAudioSample<'a>> {
        let mut ops = Vec::with_capacity(4);
        let chunk_ch = chunk.channels.max(1) as usize;
        let chunk_sr = chunk.sample_rate.max(1) as u64;
        let (total_frames, is_silent) = if !chunk.pcm_f32.is_empty() {
            (chunk.pcm_f32.len() / chunk_ch, false)
        } else if chunk.silent_frames > 0 {
            (chunk.silent_frames as usize, true)
        } else {
            return ops;
        };
        if total_frames == 0 {
            return ops;
        }

        let eff_origin = origin_qpc_us.saturating_add(total_paused_us);
        let chunk_dur_us = ((total_frames as u64) * 1_000_000) / chunk_sr;
        let chunk_end_qpc = chunk.qpc_us.saturating_add(chunk_dur_us);
        if chunk_end_qpc <= eff_origin {
            return ops;
        }

        let mut start_frame = 0usize;
        let effective_qpc = if chunk.qpc_us < eff_origin {
            let skip_us = eff_origin - chunk.qpc_us;
            let skip_f = ((skip_us as u128 * chunk_sr as u128) / 1_000_000) as usize;
            if skip_f >= total_frames {
                return ops;
            }
            start_frame = skip_f;
            eff_origin
        } else {
            chunk.qpc_us
        };

        let rel_us = effective_qpc.saturating_sub(eff_origin);
        let target_frame = ((rel_us as u128 * self.sr as u128) / 1_000_000) as u64;
        let tolerance_frames = (self.sr as u64 * 20) / 1000;

        if target_frame > self.written_frames.saturating_add(tolerance_frames) {
            let raw_gap = target_frame - self.written_frames;
            let max_bridge = self.sr as u64 * 5;
            if raw_gap <= max_bridge {
                push_silence_ops(&mut ops, self.sr, &mut self.written_frames, raw_gap);
            } else {
                // Gap exceeds 5s (e.g. long pause/sleep): bridge up to 5s then snap cursor
                // directly to `target_frame` so subsequent 20ms chunks do NOT each trigger
                // another 5s silence block.
                push_silence_ops(&mut ops, self.sr, &mut self.written_frames, max_bridge);
                self.written_frames = target_frame;
            }
        } else if self.written_frames > target_frame.saturating_add(tolerance_frames) {
            let overlap = (self.written_frames - target_frame) as usize;
            if start_frame + overlap >= total_frames {
                return ops;
            }
            start_frame += overlap;
        }

        let rem_frames = total_frames - start_frame;
        if rem_frames == 0 {
            return ops;
        }

        if is_silent {
            push_silence_ops(
                &mut ops,
                self.sr,
                &mut self.written_frames,
                rem_frames as u64,
            );
        } else if chunk_ch == self.channels {
            let slice = &chunk.pcm_f32[start_frame * self.channels..];
            let sample_rel_us = ((self.written_frames as u128 * 1_000_000) / self.sr as u128) as u64;
            ops.push(PlannedAudioSample {
                rel_us: sample_rel_us,
                start_frame: self.written_frames,
                frames: rem_frames,
                payload: AudioPayload::StereoF32(slice),
            });
            self.written_frames = self.written_frames.saturating_add(rem_frames as u64);
        } else {
            let mut tmp = Vec::with_capacity(rem_frames * self.channels);
            for f in start_frame..total_frames {
                let l = chunk.pcm_f32[f * chunk_ch];
                let r = if chunk_ch >= 2 {
                    chunk.pcm_f32[f * chunk_ch + 1]
                } else {
                    l
                };
                tmp.push(l);
                tmp.push(r);
            }
            let sample_rel_us = ((self.written_frames as u128 * 1_000_000) / self.sr as u128) as u64;
            ops.push(PlannedAudioSample {
                rel_us: sample_rel_us,
                start_frame: self.written_frames,
                frames: rem_frames,
                payload: AudioPayload::OwnedStereoF32(tmp),
            });
            self.written_frames = self.written_frames.saturating_add(rem_frames as u64);
        }
        ops
    }

    fn pad_trailing(&mut self, video_end_us: u64) -> Vec<PlannedAudioSample<'static>> {
        let mut ops = Vec::new();
        let target_frames = ((video_end_us as u128 * self.sr as u128) / 1_000_000) as u64;
        let tolerance_frames = (self.sr as u64 * 20) / 1000;
        if target_frames > self.written_frames.saturating_add(tolerance_frames) {
            let pad = (target_frames - self.written_frames).min(self.sr as u64 * 3);
            push_silence_ops(&mut ops, self.sr, &mut self.written_frames, pad);
        }
        ops
    }
}

unsafe fn add_aac_audio_stream(writer: &IMFSinkWriter, sr: u32, ch: u32) -> Option<u32> {
    unsafe {
        let a_out = MFCreateMediaType().ok()?;
        a_out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
        a_out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).ok()?;
        a_out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sr).ok()?;
        a_out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, ch).ok()?;
        a_out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ok()?;
        a_out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24000).ok()?; // 192 kbps AAC

        let a_in = MFCreateMediaType().ok()?;
        a_in.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
        a_in.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).ok()?;
        a_in.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sr).ok()?;
        a_in.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, ch).ok()?;
        a_in.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32).ok()?;
        a_in.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, ch * 4).ok()?;
        a_in.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, sr * ch * 4).ok()?;

        let idx = writer.AddStream(&a_out).ok()?;
        writer.SetInputMediaType(idx, &a_in, None).ok()?;
        Some(idx)
    }
}

/// Exports buffered video+audio segments to a standard fast-start MP4 file via MF SinkWriter.
///
/// Video and audio samples (single or dual AAC tracks) are interleaved in chronological
/// timestamp order without cloning compressed packets or PCM buffers, with BT.709 (SDR) or
/// BT.2020 PQ (HDR10) color metadata and strictly monotonic gapless video timestamps.
#[allow(clippy::too_many_arguments)]
pub fn export_segments_to_mp4(
    output_path: &Path,
    segments: &[Arc<ReplaySegment>],
    codec: VideoCodec,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_mbps: u32,
    is_10bit_hdr: bool,
    sequence_header: Option<&[u8]>,
) -> anyhow::Result<()> {
    if segments.is_empty() {
        return Err(anyhow::anyhow!("Instant replay buffer is empty"));
    }

    // Borrow video packets & audio chunks directly from segments (zero megabyte cloning!).
    let mut all_video: Vec<&EncodedVideoPacket> = Vec::new();
    let mut audio_track0: Vec<&AudioChunk> = Vec::new();
    let mut audio_track1: Vec<&AudioChunk> = Vec::new();
    for seg in segments {
        all_video.extend(seg.video_packets.iter());
        for c in &seg.audio_chunks {
            if c.track == 1 {
                audio_track1.push(c);
            } else {
                audio_track0.push(c);
            }
        }
    }
    let Some(first_kf_idx) = all_video.iter().position(|p| p.is_keyframe) else {
        return Err(anyhow::anyhow!("No keyframe available in replay buffer"));
    };
    let slice_v = &all_video[first_kf_idx..];
    let origin_qpc_us = slice_v[0].qpc_us;
    audio_track0.sort_by_key(|c| c.qpc_us);
    audio_track1.sort_by_key(|c| c.qpc_us);

    // Precompute strictly monotonic, gapless video timestamps (`pts[i] + dur[i] == pts[i+1]`).
    let nominal_frame_us = (1_000_000u64 / fps.max(1) as u64).max(1_000);
    let mut mono_pts: Vec<u64> = Vec::with_capacity(slice_v.len());
    let mut prev_pts: Option<u64> = None;
    for pkt in slice_v {
        let raw_rel = pkt.qpc_us.saturating_sub(origin_qpc_us);
        let pts = match prev_pts {
            Some(prev) => raw_rel.max(prev.saturating_add(1_000)),
            None => 0,
        };
        mono_pts.push(pts);
        prev_pts = Some(pts);
    }
    let mut mono_durs: Vec<u64> = Vec::with_capacity(slice_v.len());
    let mut video_end_us = 0u64;
    for (i, pkt) in slice_v.iter().enumerate() {
        let rel_us = mono_pts[i];
        let dur_us = if let Some(&next_pts) = mono_pts.get(i + 1) {
            next_pts.saturating_sub(rel_us).max(1_000)
        } else {
            pkt.duration_us
                .clamp(1_000, nominal_frame_us.saturating_mul(2))
        };
        video_end_us = video_end_us.max(rel_us.saturating_add(dur_us));
        mono_durs.push(dur_us);
    }

    let sr = TARGET_SAMPLE_RATE;
    let ch = TARGET_CHANNELS as u32;
    let audio_ops_0 = if !audio_track0.is_empty() {
        plan_audio_stream(&audio_track0, origin_qpc_us, video_end_us, sr, ch as usize)
    } else {
        Vec::new()
    };
    let audio_ops_1 = if !audio_track1.is_empty() {
        plan_audio_stream(&audio_track1, origin_qpc_us, video_end_us, sr, ch as usize)
    } else {
        Vec::new()
    };
    let audio_gain_0 = if crate::audio::live_system_volume_pct() >= 90 {
        compute_clip_makeup_gain(&audio_ops_0)
    } else {
        1.0f32
    };
    let audio_gain_1 = 1.0f32;

    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Replay");
    let part_path = output_path.with_file_name(format!(".{stem}.{}.part.mp4", std::process::id()));
    let wide_url: Vec<u16> = part_path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let _com = ComGuard::init_mta();
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        let write_res: anyhow::Result<()> = (|| {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2)?;
            if let Some(ref a) = attrs {
                let _ = a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
                let _ = a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);
            }

            let writer: IMFSinkWriter =
                MFCreateSinkWriterFromURL(PCWSTR(wide_url.as_ptr()), None, attrs.as_ref())?;

            // Configure Video stream (direct compressed HEVC/AV1/H264 passthrough + accurate color tags)
            let video_subtype = match codec {
                VideoCodec::Av1 => MFVideoFormat_AV1,
                VideoCodec::Hevc => MFVideoFormat_HEVC,
                VideoCodec::H264 => MFVideoFormat_H264,
            };
            let v_type = MFCreateMediaType()?;
            v_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            v_type.SetGUID(&MF_MT_SUBTYPE, &video_subtype)?;
            v_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_mbps.saturating_mul(1_000_000))?;
            v_type.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | (height as u64))?;
            v_type.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1u64)?;
            v_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1u64)?;
            v_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            if is_10bit_hdr {
                let _ = v_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT2020.0 as u32);
                let _ = v_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_2084.0 as u32);
                let _ =
                    v_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT2020_10.0 as u32);
            } else {
                let _ = v_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                let _ = v_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                let _ = v_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
            }
            let _ = v_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
            if let Some(hdr) = sequence_header
                && !hdr.is_empty()
            {
                let _ = v_type.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, hdr);
            }

            let video_stream_idx = writer.AddStream(&v_type)?;
            writer.SetInputMediaType(video_stream_idx, &v_type, None)?;

            // Configure canonical 48kHz Stereo AAC stream(s) (Track 1 system/mixed, optional Track 2 mic)
            let audio_stream_idx_0 = if !audio_ops_0.is_empty() {
                add_aac_audio_stream(&writer, sr, ch)
            } else {
                None
            };
            let audio_stream_idx_1 = if !audio_ops_1.is_empty() {
                add_aac_audio_stream(&writer, sr, ch)
            } else {
                None
            };

            writer.BeginWriting()?;

            // Chronologically interleave video and all audio track samples so IMFSinkWriter writes
            // tightly interleaved MP4 chunks without buffering the entire video in RAM.
            let mut vi = 0usize;
            let mut a0 = 0usize;
            let mut a1 = 0usize;
            let ch_usize = ch as usize;
            loop {
                let next_v = (vi < slice_v.len()).then(|| mono_pts[vi]);
                let next_a0 = (audio_stream_idx_0.is_some() && a0 < audio_ops_0.len())
                    .then(|| audio_ops_0[a0].rel_us);
                let next_a1 = (audio_stream_idx_1.is_some() && a1 < audio_ops_1.len())
                    .then(|| audio_ops_1[a1].rel_us);
                let Some(min_ts) = [next_v, next_a0, next_a1].into_iter().flatten().min() else {
                    break;
                };
                if next_a0 == Some(min_ts) {
                    if let Some(a_idx) = audio_stream_idx_0 {
                        write_planned_audio_sample(
                            &writer,
                            a_idx,
                            sr,
                            ch_usize,
                            &audio_ops_0[a0],
                            audio_gain_0,
                        )?;
                    }
                    a0 += 1;
                } else if next_a1 == Some(min_ts) {
                    if let Some(a_idx) = audio_stream_idx_1 {
                        write_planned_audio_sample(
                            &writer,
                            a_idx,
                            sr,
                            ch_usize,
                            &audio_ops_1[a1],
                            audio_gain_1,
                        )?;
                    }
                    a1 += 1;
                } else {
                    let pkt = slice_v[vi];
                    let rel_us = mono_pts[vi];
                    let dur_us = mono_durs[vi];

                    let buf = MFCreateMemoryBuffer(pkt.data.len() as u32)?;
                    let mut ptr = std::ptr::null_mut();
                    buf.Lock(&mut ptr, None, None)?;
                    std::ptr::copy_nonoverlapping(pkt.data.as_ptr(), ptr, pkt.data.len());
                    buf.Unlock()?;
                    buf.SetCurrentLength(pkt.data.len() as u32)?;

                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buf)?;
                    sample.SetSampleTime((rel_us as i64) * 10)?;
                    sample.SetSampleDuration((dur_us as i64) * 10)?;
                    if pkt.is_keyframe {
                        let _ = sample.SetUINT32(
                            &windows::Win32::Media::MediaFoundation::MFSampleExtension_CleanPoint,
                            1,
                        );
                    }
                    writer.WriteSample(video_stream_idx, &sample)?;
                    vi += 1;
                }
            }

            writer.Finalize()?;
            Ok(())
        })();
        let _ = MFShutdown();
        if write_res.is_err() {
            let _ = std::fs::remove_file(&part_path);
        }
        write_res?;
    }
    if let Err(e) = std::fs::rename(&part_path, output_path) {
        let _ = std::fs::remove_file(&part_path);
        return Err(anyhow::anyhow!("rename exported mp4 failed: {e}"));
    }

    Ok(())
}

/// Minimum free space kept on the destination volume during live recording (1 GiB).
pub const RECORD_MIN_FREE_BYTES: u64 = 1_073_741_824;

/// Queries available free bytes on the volume hosting `dir` via Win32 `GetDiskFreeSpaceExW`.
pub fn available_disk_bytes(dir: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_avail),
            None,
            None,
        )
        .ok()?;
    }
    Some(free_avail)
}

enum LiveRecMsg {
    Video(EncodedVideoPacket),
    Audio(AudioChunk),
    Pause(u64),
    Resume(u64),
    Finish(mpsc::Sender<anyhow::Result<PathBuf>>),
}

/// Incremental streaming MP4 recorder using a dedicated Media Foundation `IMFSinkWriter`
/// thread. Writes directly to `.<stem>.part.mp4` and atomically renames to `<stem>.mp4` on
/// clean finalization, keeping RAM flat even for multi-hour 4K60 recordings.
pub struct LiveMp4Recorder {
    tx: Option<mpsc::SyncSender<LiveRecMsg>>,
    handle: Option<std::thread::JoinHandle<()>>,
    pub final_path: PathBuf,
    pub recorded_ms: Arc<AtomicU64>,
    pub bytes_written: Arc<AtomicU64>,
    pub disk_low: Arc<AtomicBool>,
    pub write_failed: Arc<AtomicBool>,
}

impl LiveMp4Recorder {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        final_path: PathBuf,
        codec: VideoCodec,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_mbps: u32,
        is_10bit_hdr: bool,
        sequence_header: Option<Vec<u8>>,
        audio_tracks: u8,
    ) -> anyhow::Result<Self> {
        if let Some(parent) = final_path.parent() {
            std::fs::create_dir_all(parent)?;
            if let Some(free) = available_disk_bytes(parent)
                && free < RECORD_MIN_FREE_BYTES
            {
                return Err(anyhow::anyhow!("disk_low"));
            }
        }
        let stem = final_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Record");
        let part_path = final_path.with_file_name(format!(".{stem}.part.mp4"));

        // Bounded queue caps RAM growth if disk I/O stalls temporarily.
        let (tx, rx) = mpsc::sync_channel::<LiveRecMsg>(512);
        let (init_tx, init_rx) = mpsc::channel::<anyhow::Result<()>>();
        let recorded_ms = Arc::new(AtomicU64::new(0));
        let bytes_written = Arc::new(AtomicU64::new(0));
        let disk_low = Arc::new(AtomicBool::new(false));
        let write_failed = Arc::new(AtomicBool::new(false));

        let rec_ms_c = recorded_ms.clone();
        let bytes_c = bytes_written.clone();
        let disk_low_c = disk_low.clone();
        let fail_c = write_failed.clone();
        let final_c = final_path.clone();
        let part_c = part_path.clone();

        let handle = std::thread::Builder::new()
            .name("alcor-rec-writer".into())
            .spawn(move || {
                alcor_core::qos::apply_background_eco_qos();
                let _com = ComGuard::init_mta();
                unsafe {
                    if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                        let _ = init_tx.send(Err(anyhow::anyhow!("MFStartup failed: {e}")));
                        return;
                    }
                    let writer_init: anyhow::Result<(IMFSinkWriter, u32, Option<u32>, Option<u32>)> = (|| {
                        let wide_url: Vec<u16> = part_c
                            .as_os_str()
                            .to_string_lossy()
                            .encode_utf16()
                            .chain(std::iter::once(0))
                            .collect();
                        let mut attrs: Option<IMFAttributes> = None;
                        MFCreateAttributes(&mut attrs, 2)?;
                        if let Some(ref a) = attrs {
                            let _ = a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
                            let _ = a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);
                        }
                        let writer: IMFSinkWriter = MFCreateSinkWriterFromURL(
                            PCWSTR(wide_url.as_ptr()),
                            None,
                            attrs.as_ref(),
                        )?;

                        let video_subtype = match codec {
                            VideoCodec::Av1 => MFVideoFormat_AV1,
                            VideoCodec::Hevc => MFVideoFormat_HEVC,
                            VideoCodec::H264 => MFVideoFormat_H264,
                        };
                        let v_type = MFCreateMediaType()?;
                        v_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                        v_type.SetGUID(&MF_MT_SUBTYPE, &video_subtype)?;
                        v_type.SetUINT32(
                            &MF_MT_AVG_BITRATE,
                            bitrate_mbps.saturating_mul(1_000_000),
                        )?;
                        v_type.SetUINT64(
                            &MF_MT_FRAME_SIZE,
                            ((width as u64) << 32) | (height as u64),
                        )?;
                        v_type.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1u64)?;
                        v_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1u64)?;
                        v_type.SetUINT32(
                            &MF_MT_INTERLACE_MODE,
                            MFVideoInterlace_Progressive.0 as u32,
                        )?;
                        if is_10bit_hdr {
                            let _ = v_type.SetUINT32(
                                &MF_MT_VIDEO_PRIMARIES,
                                MFVideoPrimaries_BT2020.0 as u32,
                            );
                            let _ = v_type.SetUINT32(
                                &MF_MT_TRANSFER_FUNCTION,
                                MFVideoTransFunc_2084.0 as u32,
                            );
                            let _ = v_type.SetUINT32(
                                &MF_MT_YUV_MATRIX,
                                MFVideoTransferMatrix_BT2020_10.0 as u32,
                            );
                        } else {
                            let _ = v_type.SetUINT32(
                                &MF_MT_VIDEO_PRIMARIES,
                                MFVideoPrimaries_BT709.0 as u32,
                            );
                            let _ = v_type.SetUINT32(
                                &MF_MT_TRANSFER_FUNCTION,
                                MFVideoTransFunc_709.0 as u32,
                            );
                            let _ = v_type.SetUINT32(
                                &MF_MT_YUV_MATRIX,
                                MFVideoTransferMatrix_BT709.0 as u32,
                            );
                        }
                        let _ = v_type.SetUINT32(
                            &MF_MT_VIDEO_NOMINAL_RANGE,
                            MFNominalRange_16_235.0 as u32,
                        );
                        if let Some(ref hdr) = sequence_header
                            && !hdr.is_empty()
                        {
                            let _ = v_type.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, hdr);
                        }
                        let video_stream_idx = writer.AddStream(&v_type)?;
                        writer.SetInputMediaType(video_stream_idx, &v_type, None)?;

                        let sr = TARGET_SAMPLE_RATE;
                        let ch = TARGET_CHANNELS as u32;
                        let audio_stream_idx_0 = if audio_tracks >= 1 {
                            add_aac_audio_stream(&writer, sr, ch)
                        } else {
                            None
                        };
                        let audio_stream_idx_1 = if audio_tracks >= 2 {
                            add_aac_audio_stream(&writer, sr, ch)
                        } else {
                            None
                        };

                        writer.BeginWriting()?;
                        Ok((writer, video_stream_idx, audio_stream_idx_0, audio_stream_idx_1))
                    })();

                    let (writer, video_idx, audio_idx_0, audio_idx_1) = match writer_init {
                        Ok(w) => {
                            let _ = init_tx.send(Ok(()));
                            w
                        }
                        Err(e) => {
                            let _ = std::fs::remove_file(&part_c);
                            let _ = MFShutdown();
                            let _ = init_tx.send(Err(e));
                            return;
                        }
                    };

                    let nominal_frame_us = (1_000_000u64 / fps.max(1) as u64).max(1_000);
                    let mut origin_qpc_us: Option<u64> = None;
                    let mut paused_since_qpc: Option<u64> = None;
                    let mut total_paused_us: u64 = 0;
                    let mut awaiting_keyframe = true;
                    let mut last_video_pts: Option<u64> = None;
                    let mut audio_sched_0 =
                        LiveAudioScheduler::new(TARGET_SAMPLE_RATE, TARGET_CHANNELS as usize);
                    let mut audio_sched_1 =
                        LiveAudioScheduler::new(TARGET_SAMPLE_RATE, TARGET_CHANNELS as usize);
                    let mut wrote_any_video = false;
                    let mut last_stat_check = std::time::Instant::now();
                    let mut last_disk_check = std::time::Instant::now();
            let mut audio_write_err_streak: u32 = 0;
                    let mut finish_reply: Option<mpsc::Sender<anyhow::Result<PathBuf>>> = None;

                    while let Ok(msg) = rx.recv() {
                        match msg {
                            LiveRecMsg::Pause(qpc) => {
                                if paused_since_qpc.is_none() {
                                    paused_since_qpc = Some(qpc);
                                }
                            }
                            LiveRecMsg::Resume(qpc) => {
                                if let Some(ps) = paused_since_qpc.take() {
                                    // Only accumulate paused duration once recording has anchored
                                    // its first keyframe; pausing before the first frame must not
                                    // shift future PTS negative / jam frames to 1ms intervals.
                                    if origin_qpc_us.is_some() {
                                        total_paused_us =
                                            total_paused_us.saturating_add(qpc.saturating_sub(ps));
                                    }
                                    awaiting_keyframe = true;
                                }
                            }
                            LiveRecMsg::Video(pkt) => {
                                if paused_since_qpc.is_some()
                                    || disk_low_c.load(Ordering::Relaxed)
                                    || fail_c.load(Ordering::Relaxed)
                                {
                                    continue;
                                }
                                if awaiting_keyframe {
                                    if !pkt.is_keyframe {
                                        continue;
                                    }
                                    awaiting_keyframe = false;
                                }
                                let origin = *origin_qpc_us.get_or_insert(pkt.qpc_us);
                                let raw_rel = pkt
                                    .qpc_us
                                    .saturating_sub(origin)
                                    .saturating_sub(total_paused_us);
                                let pts = match last_video_pts {
                                    Some(prev) => raw_rel.max(prev.saturating_add(1_000)),
                                    None => 0,
                                };
                                let dur = pkt
                                    .duration_us
                                    .clamp(1_000, nominal_frame_us.saturating_mul(2));
                                let write_ok = (|| -> anyhow::Result<()> {
                                    let buf = MFCreateMemoryBuffer(pkt.data.len() as u32)?;
                                    let mut ptr = std::ptr::null_mut();
                                    buf.Lock(&mut ptr, None, None)?;
                                    std::ptr::copy_nonoverlapping(
                                        pkt.data.as_ptr(),
                                        ptr,
                                        pkt.data.len(),
                                    );
                                    buf.Unlock()?;
                                    buf.SetCurrentLength(pkt.data.len() as u32)?;
                                    let sample = MFCreateSample()?;
                                    sample.AddBuffer(&buf)?;
                                    sample.SetSampleTime((pts as i64) * 10)?;
                                    sample.SetSampleDuration((dur as i64) * 10)?;
                                    if pkt.is_keyframe {
                                        let _ = sample.SetUINT32(
                                            &windows::Win32::Media::MediaFoundation::MFSampleExtension_CleanPoint,
                                            1,
                                        );
                                    }
                                    writer.WriteSample(video_idx, &sample)?;
                                    Ok(())
                                })();
                                if write_ok.is_err() {
                                    fail_c.store(true, Ordering::Release);
                                } else {
                                    last_video_pts = Some(pts);
                                    wrote_any_video = true;
                                    rec_ms_c.store(pts / 1_000, Ordering::Release);
                                }

                                if last_stat_check.elapsed() >= std::time::Duration::from_secs(1) {
                                    last_stat_check = std::time::Instant::now();
                                    if let Ok(md) = std::fs::metadata(&part_c) {
                                        bytes_c.store(md.len(), Ordering::Release);
                                    }
                                }
                                if last_disk_check.elapsed() >= std::time::Duration::from_secs(3) {
                                    last_disk_check = std::time::Instant::now();
                                    if let Some(parent) = part_c.parent()
                                        && let Some(free) = available_disk_bytes(parent)
                                        && free < RECORD_MIN_FREE_BYTES
                                    {
                                        disk_low_c.store(true, Ordering::Release);
                                    }
                                }
                            }
                            LiveRecMsg::Audio(chunk) => {
                                let (a_idx_opt, sched) = if chunk.track == 1 {
                                    (audio_idx_1, &mut audio_sched_1)
                                } else {
                                    (audio_idx_0, &mut audio_sched_0)
                                };
                                let Some(a_idx) = a_idx_opt else { continue };
                                let Some(origin) = origin_qpc_us else { continue };
                                if paused_since_qpc.is_some()
                                    || awaiting_keyframe
                                    || disk_low_c.load(Ordering::Relaxed)
                                    || fail_c.load(Ordering::Relaxed)
                                {
                                    continue;
                                }
                                let ops = sched.schedule_chunk(&chunk, origin, total_paused_us);
                                for op in &ops {
                                    if write_planned_audio_sample(
                                        &writer,
                                        a_idx,
                                        TARGET_SAMPLE_RATE,
                                        TARGET_CHANNELS as usize,
                                        op,
                                        1.0,
                                    )
                                    .is_err()
                                    {
                                        audio_write_err_streak =
                                            audio_write_err_streak.saturating_add(1);
                                        if audio_write_err_streak == 1 {
                                            log::warn!("LiveMp4Recorder audio sample write failed");
                                        }
                                        if audio_write_err_streak >= 8 {
                                            fail_c.store(true, Ordering::Release);
                                            break;
                                        }
                                    } else {
                                        audio_write_err_streak = 0;
                                    }
                                }
                            }
                            LiveRecMsg::Finish(reply) => {
                                if let Some(v_end) = last_video_pts {
                                    if let Some(a_idx) = audio_idx_0 {
                                        let tail_ops = audio_sched_0.pad_trailing(v_end);
                                        for op in &tail_ops {
                                            let _ = write_planned_audio_sample(
                                                &writer,
                                                a_idx,
                                                TARGET_SAMPLE_RATE,
                                                TARGET_CHANNELS as usize,
                                                op,
                                                1.0,
                                            );
                                        }
                                    }
                                    if let Some(a_idx) = audio_idx_1 {
                                        let tail_ops = audio_sched_1.pad_trailing(v_end);
                                        for op in &tail_ops {
                                            let _ = write_planned_audio_sample(
                                                &writer,
                                                a_idx,
                                                TARGET_SAMPLE_RATE,
                                                TARGET_CHANNELS as usize,
                                                op,
                                                1.0,
                                            );
                                        }
                                    }
                                }
                                finish_reply = Some(reply);
                                break;
                            }
                        }
                    }

                    let fin_res: anyhow::Result<PathBuf> = if fail_c.load(Ordering::Acquire) {
                        drop(writer);
                        let _ = MFShutdown();
                        let _ = std::fs::remove_file(&part_c);
                        Err(anyhow::anyhow!("write_failed"))
                    } else if wrote_any_video {
                        let fin = writer.Finalize();
                        drop(writer);
                        let _ = MFShutdown();
                        match fin {
                            Ok(()) => {
                                let mut target = final_c.clone();
                                if target.exists() {
                                    let stem = final_c
                                        .file_stem()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("Record");
                                    for suffix in 2..=99u32 {
                                        let cand = final_c
                                            .with_file_name(format!("{stem} ({suffix}).mp4"));
                                        if !cand.exists() {
                                            target = cand;
                                            break;
                                        }
                                    }
                                }
                                if let Err(e) = std::fs::rename(&part_c, &target) {
                                    let _ = std::fs::remove_file(&part_c);
                                    Err(anyhow::anyhow!("rename failed: {e}"))
                                } else {
                                    Ok(target)
                                }
                            }
                            Err(e) => {
                                let _ = std::fs::remove_file(&part_c);
                                Err(anyhow::anyhow!("finalize failed: {e}"))
                            }
                        }
                    } else {
                        drop(writer);
                        let _ = MFShutdown();
                        let _ = std::fs::remove_file(&part_c);
                        Err(anyhow::anyhow!("no_frames"))
                    };
                    if let Some(reply) = finish_reply {
                        let _ = reply.send(fin_res);
                    }
                }
            })
            .map_err(|e| anyhow::anyhow!("spawn writer failed: {e}"))?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx: Some(tx),
                handle: Some(handle),
                final_path,
                recorded_ms,
                bytes_written,
                disk_low,
                write_failed,
            }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                let _ = handle.join();
                Err(anyhow::anyhow!("writer init aborted"))
            }
        }
    }

    pub fn push_video(&self, pkt: EncodedVideoPacket) {
        if let Some(ref tx) = self.tx {
            let _ = tx.try_send(LiveRecMsg::Video(pkt));
        }
    }

    pub fn push_audio(&self, chunk: AudioChunk) {
        if let Some(ref tx) = self.tx {
            let _ = tx.try_send(LiveRecMsg::Audio(chunk));
        }
    }

    pub fn pause(&self, qpc_us: u64) {
        if let Some(ref tx) = self.tx {
            let _ = tx.send(LiveRecMsg::Pause(qpc_us));
        }
    }

    pub fn resume(&self, qpc_us: u64) {
        if let Some(ref tx) = self.tx {
            let _ = tx.send(LiveRecMsg::Resume(qpc_us));
        }
    }

    pub fn finish(mut self) -> anyhow::Result<PathBuf> {
        let (rtx, rrx) = mpsc::channel();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(LiveRecMsg::Finish(rtx));
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        rrx.recv().unwrap_or_else(|_| Err(anyhow::anyhow!("writer dropped")))
    }
}

impl Drop for LiveMp4Recorder {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let (rtx, _rrx) = mpsc::channel();
            let _ = tx.send(LiveRecMsg::Finish(rtx));
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_op(samples: Vec<f32>) -> PlannedAudioSample<'static> {
        let frames = samples.len() / 2;
        PlannedAudioSample {
            rel_us: 0,
            start_frame: 0,
            frames,
            payload: AudioPayload::OwnedStereoF32(samples),
        }
    }

    #[test]
    fn clip_makeup_gain_restores_quiet_audio_without_clipping_or_boosting_silence() {
        // Quiet software-attenuated clip (~0.025 RMS, 0.08 peak) -> restored cleanly without clipping
        let mut quiet = vec![0.025f32; 9_600];
        quiet[0] = 0.08;
        let g_quiet = compute_clip_makeup_gain(&[make_op(quiet)]);
        assert!(
            g_quiet > 5.0 && g_quiet <= 12.0,
            "expected strong restoration, got {g_quiet}"
        );
        assert!(0.08 * g_quiet <= 0.895, "must not exceed -1 dBFS ceiling");

        // Normal full-scale game clip -> untouched (1.0)
        let normal = vec![0.25f32; 9_600];
        assert!((compute_clip_makeup_gain(&[make_op(normal)]) - 1.0).abs() < 1e-4);

        // Silent / noise-floor-only clip -> untouched (1.0)
        let silent = vec![0.0004f32; 9_600];
        assert!((compute_clip_makeup_gain(&[make_op(silent)]) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn live_audio_scheduler_advances_start_frame_monotonically_with_gaps_and_pause() {
        let mut sched = LiveAudioScheduler::new(48_000, 2);
        let origin = 1_000_000u64;
        // 20ms stereo chunk (960 frames) at t=0
        let c1 = AudioChunk {
            qpc_us: origin,
            sample_rate: 48_000,
            channels: 2,
            track: 0,
            pcm_f32: vec![0.25f32; 960 * 2],
            silent_frames: 0,
        };
        let ops1 = sched.schedule_chunk(&c1, origin, 0);
        assert_eq!(ops1.len(), 1);
        assert_eq!(ops1[0].start_frame, 0);
        assert_eq!(ops1[0].frames, 960);

        // Next contiguous chunk at t=20ms -> start_frame must be 960, NOT 0!
        let c2 = AudioChunk {
            qpc_us: origin + 20_000,
            sample_rate: 48_000,
            channels: 2,
            track: 0,
            pcm_f32: vec![0.25f32; 960 * 2],
            silent_frames: 0,
        };
        let ops2 = sched.schedule_chunk(&c2, origin, 0);
        assert_eq!(ops2.len(), 1);
        assert_eq!(ops2[0].start_frame, 960);
        assert_eq!(ops2[0].frames, 960);

        // 100ms gap at t=140ms -> bridges 100ms silence then emits audio at frame 6720
        let c3 = AudioChunk {
            qpc_us: origin + 140_000,
            sample_rate: 48_000,
            channels: 2,
            track: 0,
            pcm_f32: vec![0.25f32; 960 * 2],
            silent_frames: 0,
        };
        let ops3 = sched.schedule_chunk(&c3, origin, 0);
        assert!(ops3.len() >= 2, "expected silence bridge + audio chunk");
        assert_eq!(ops3[0].start_frame, 1920);
        let last = ops3.last().unwrap();
        assert_eq!(last.start_frame, 6720);
        assert_eq!(last.frames, 960);

        // Pause of 500ms: chunk at origin + 660ms with total_paused=500ms -> rel=160ms (frame 7680)
        let c4 = AudioChunk {
            qpc_us: origin + 660_000,
            sample_rate: 48_000,
            channels: 2,
            track: 0,
            pcm_f32: vec![0.25f32; 960 * 2],
            silent_frames: 0,
        };
        let ops4 = sched.schedule_chunk(&c4, origin, 500_000);
        assert_eq!(ops4.len(), 1);
        assert_eq!(ops4[0].start_frame, 7680);
    }
}
