use crate::audio::{qpc_now_us, WasapiAudioCapturer};
use crate::capability::{
    probe_hardware_encoder_admission, AdmissionResult, VideoCodec, UNSUPPORTED_GPU_MESSAGE,
};
use crate::capture::{CaptureStep, DxgiDuplicator};
use crate::encoder::HardwareVideoEncoder;
use crate::muxer::export_segments_to_mp4;
use crate::ring_buffer::{
    resolve_effective_buffer_mode, sweep_orphan_disk_segments, DualModeRingBuffer,
};
use crate::toast::{should_show_dc_toast, show_dc_power_toast, today_local_date_string, DcToastAction};
use crate::{
    resolve_effective_bitrate_mbps, resolve_replay_tmp_dir, BufferMode, HdrMode, ReplayConfig,
    ReplayMonitorTarget,
};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS,
};

/// High-resolution frame-pacing timer so 144Hz/165Hz/240Hz displays do not spin-drop
/// DXGI frames between target FPS slots (60fps/30fps), cutting DXGI/DWM wakeups 3x–4x.
struct PaceTimer(HANDLE);

impl PaceTimer {
    fn new() -> Self {
        let h = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .unwrap_or_default()
        };
        Self(h)
    }

    fn sleep_us(&self, us: u64) {
        if us < 1000 {
            return;
        }
        if !self.0.is_invalid() {
            // Relative negative due time in 100-nanosecond units.
            let due_time = -((us as i64) * 10);
            unsafe {
                if SetWaitableTimer(self.0, &due_time, 0, None, None, false).is_ok() {
                    let _ = WaitForSingleObject(self.0, ((us / 1000) as u32).saturating_add(25));
                    return;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_micros(us));
    }
}

impl Drop for PaceTimer {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum ReplayNotice {
    Started {
        backend: String,
        buffer_mode: BufferMode,
    },
    Stopped,
    Saved(PathBuf),
    /// Non-fatal export error (Replay capture session remains running).
    SaveError(String),
    Error(String),
    DcSuppressedToday(String),
}

pub struct ReplayController {
    active: Arc<AtomicBool>,
    exporting: Arc<AtomicBool>,
    session_gen: Arc<AtomicU64>,
    ring: Arc<Mutex<Option<DualModeRingBuffer>>>,
    stop_signal: Arc<AtomicBool>,
    stopped_emitted: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    active_meta: Arc<Mutex<Option<(VideoCodec, u32, u32, u32, u32)>>>,
    on_notice: Arc<dyn Fn(ReplayNotice) + Send + Sync>,
}

impl ReplayController {
    pub fn new<F>(tmp_dir: PathBuf, on_notice: F) -> Self
    where
        F: Fn(ReplayNotice) + Send + Sync + 'static,
    {
        // Cold-start sweep of orphan segments from abnormal shutdown
        sweep_orphan_disk_segments(&tmp_dir);

        Self {
            active: Arc::new(AtomicBool::new(false)),
            exporting: Arc::new(AtomicBool::new(false)),
            session_gen: Arc::new(AtomicU64::new(0)),
            ring: Arc::new(Mutex::new(None)),
            stop_signal: Arc::new(AtomicBool::new(false)),
            stopped_emitted: Arc::new(AtomicBool::new(false)),
            worker: None,
            active_meta: Arc::new(Mutex::new(None)),
            on_notice: Arc::new(on_notice),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn toggle(&mut self, cfg: &ReplayConfig) {
        if self.is_active() {
            self.stop();
        } else {
            self.start(cfg.clone());
        }
    }

    pub fn start(&mut self, cfg: ReplayConfig) {
        if self.is_active() {
            return;
        }

        // Per-session stop, generation & notice flags so rapid toggle can NEVER race or clobber a newer session.
        let prev_worker = self.worker.take();
        let my_gen = self.session_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stopped_emitted = Arc::new(AtomicBool::new(false));
        self.stop_signal = stop_flag.clone();
        self.stopped_emitted = stopped_emitted.clone();
        self.active.store(true, Ordering::Release);

        let active_flag = self.active.clone();
        let session_gen = self.session_gen.clone();
        let ring_arc = self.ring.clone();
        let meta_arc = self.active_meta.clone();
        let notice_cb = self.on_notice.clone();

        let handle = std::thread::Builder::new()
            .name("alcor-replay".to_string())
            .spawn(move || {
                // Ensure any previous worker finishes releasing IDXGIOutputDuplication before creating a new one
                if let Some(prev) = prev_worker {
                    let _ = prev.join();
                }
                let is_current = || session_gen.load(Ordering::Acquire) == my_gen;
                if stop_flag.load(Ordering::Acquire) || !is_current() {
                    if is_current() {
                        active_flag.store(false, Ordering::Release);
                    }
                    if !stopped_emitted.swap(true, Ordering::AcqRel) {
                        notice_cb(ReplayNotice::Stopped);
                    }
                    return;
                }

                let prefer_fg = cfg.target_monitor == ReplayMonitorTarget::ForegroundWindow;
                let admission = probe_hardware_encoder_admission(prefer_fg);
                let (target, codec, backend_label) = match admission {
                    AdmissionResult::Supported {
                        target,
                        codec,
                        backend_label,
                    } => (target, codec, backend_label),
                    AdmissionResult::Unsupported { adapter_name, reason } => {
                        if is_current() {
                            active_flag.store(false, Ordering::Release);
                        }
                        let msg = format!("{}: {}", adapter_name, reason);
                        notice_cb(ReplayNotice::Error(msg));
                        return;
                    }
                };

                if stop_flag.load(Ordering::Acquire) || !is_current() {
                    if is_current() {
                        active_flag.store(false, Ordering::Release);
                    }
                    if !stopped_emitted.swap(true, Ordering::AcqRel) {
                        notice_cb(ReplayNotice::Stopped);
                    }
                    return;
                }

                let native_pq = cfg.hdr_mode == HdrMode::Native10BitPq;
                let vendor = target.vendor;
                let mut duplicator = match DxgiDuplicator::new(
                    target,
                    native_pq,
                    cfg.resolution.max_height(),
                ) {
                    Ok(d) => d,
                    Err(e) => {
                        if is_current() {
                            active_flag.store(false, Ordering::Release);
                            *ring_arc.lock() = None;
                        }
                        notice_cb(ReplayNotice::Error(format!("DXGI 捕获初始化失败: {e}")));
                        return;
                    }
                };

                let mut eff_bitrate = resolve_effective_bitrate_mbps(
                    cfg.bitrate_mbps,
                    cfg.resolution,
                    Some(duplicator.out_height),
                    cfg.fps,
                    cfg.hdr_mode,
                );
                let replay_tmp_dir = resolve_replay_tmp_dir(&cfg.temp_dir);
                let eff_mode = resolve_effective_buffer_mode(
                    cfg.buffer_mode,
                    cfg.duration_secs,
                    eff_bitrate,
                    cfg.memory_budget_mb,
                );
                let ring = DualModeRingBuffer::new(
                    eff_mode,
                    cfg.duration_secs,
                    cfg.disk_segment_secs,
                    eff_bitrate,
                    replay_tmp_dir,
                );
                *ring_arc.lock() = Some(ring);

                let mut candidates = vec![codec];
                if !candidates.contains(&VideoCodec::Hevc) {
                    candidates.push(VideoCodec::Hevc);
                }
                if !candidates.contains(&VideoCodec::H264) {
                    candidates.push(VideoCodec::H264);
                }

                let mut chosen_codec = codec;
                let mut enc_opt = None;
                let mut last_enc_err = anyhow::anyhow!(UNSUPPORTED_GPU_MESSAGE);
                for cand in &candidates {
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    let is_10bit =
                        duplicator.is_hdr_display && native_pq && *cand != VideoCodec::H264;
                    match HardwareVideoEncoder::new(
                        &duplicator.device,
                        vendor,
                        *cand,
                        duplicator.out_width,
                        duplicator.out_height,
                        cfg.fps,
                        eff_bitrate,
                        is_10bit,
                    ) {
                        Ok(enc) => {
                            chosen_codec = *cand;
                            enc_opt = Some(enc);
                            break;
                        }
                        Err(e) => last_enc_err = e,
                    }
                }
                if stop_flag.load(Ordering::Acquire) || !is_current() {
                    drop(enc_opt);
                    drop(duplicator);
                    if is_current() {
                        active_flag.store(false, Ordering::Release);
                        *ring_arc.lock() = None;
                    }
                    if !stopped_emitted.swap(true, Ordering::AcqRel) {
                        notice_cb(ReplayNotice::Stopped);
                    }
                    return;
                }
                let mut encoder = match enc_opt {
                    Some(enc) => enc,
                    None => {
                        drop(duplicator);
                        if is_current() {
                            active_flag.store(false, Ordering::Release);
                            *ring_arc.lock() = None;
                        }
                        notice_cb(ReplayNotice::Error(format!(
                            "{}: {last_enc_err}",
                            UNSUPPORTED_GPU_MESSAGE
                        )));
                        return;
                    }
                };

                *meta_arc.lock() = Some((
                    chosen_codec,
                    duplicator.out_width,
                    duplicator.out_height,
                    cfg.fps,
                    eff_bitrate,
                ));

                let ring_audio = ring_arc.clone();
                let mut audio = WasapiAudioCapturer::start(cfg.capture_mic, move |chunk| {
                    if let Some(ref mut r) = *ring_audio.lock() {
                        r.push_audio(chunk);
                    }
                });

                notice_cb(ReplayNotice::Started {
                    backend: backend_label,
                    buffer_mode: eff_mode,
                });

                let frame_interval_us = 1_000_000u64 / cfg.fps.max(1) as u64;
                // 85% pacing threshold: avoids dropping 60Hz VSync frames due to minor jitter while
                // cleanly capping 144Hz/165Hz/240Hz monitors to the configured 30/60 FPS!
                let min_pace_us = (frame_interval_us * 85) / 100;
                let mut last_frame_qpc = qpc_now_us().saturating_sub(frame_interval_us);
                let mut has_encoded_first = false;

                let pace_timer = PaceTimer::new();
                while !stop_flag.load(Ordering::Acquire) {
                    // Sleep precisely until just before the next target FPS slot so high-refresh
                    // monitors (144Hz–240Hz) do not spin-acquire and drop intermediate DXGI frames.
                    if has_encoded_first {
                        let elapsed = qpc_now_us().saturating_sub(last_frame_qpc);
                        if elapsed + 1_500 < min_pace_us {
                            pace_timer.sleep_us(min_pace_us - elapsed - 1_000);
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                        }
                    }
                    let acquire_timeout_ms = if duplicator.has_pending_cursor_update() {
                        16
                    } else {
                        500
                    };
                    let step = duplicator.acquire_next_frame(acquire_timeout_ms, || {
                        if !has_encoded_first {
                            return true;
                        }
                        qpc_now_us().saturating_sub(last_frame_qpc) >= min_pace_us
                    });
                    match step {
                        Ok(CaptureStep::Frame(tex)) => {
                            let now_qpc = qpc_now_us();
                            let dur = if has_encoded_first {
                                now_qpc.saturating_sub(last_frame_qpc).max(frame_interval_us)
                            } else {
                                frame_interval_us
                            };
                            last_frame_qpc = now_qpc;
                            has_encoded_first = true;
                            if let Ok(pkts) = encoder.encode_texture(&tex, now_qpc, dur) {
                                if !pkts.is_empty() {
                                    if let Some(ref mut r) = *ring_arc.lock() {
                                        for pkt in pkts {
                                            r.push_video(pkt);
                                        }
                                    }
                                }
                            }
                        }
                        Ok(CaptureStep::StaticIdle) => {
                            // Zero-encoding idle sleep when screen has no updates or frame paced out
                        }
                        Ok(CaptureStep::Reconnected) => {
                            last_frame_qpc = qpc_now_us();
                            // If display resolution changed while Replay was running, rebuild encoder
                            if duplicator.out_width != encoder.width
                                || duplicator.out_height != encoder.height
                            {
                                eff_bitrate = resolve_effective_bitrate_mbps(
                                    cfg.bitrate_mbps,
                                    cfg.resolution,
                                    Some(duplicator.out_height),
                                    cfg.fps,
                                    cfg.hdr_mode,
                                );
                                let is_10bit = duplicator.is_hdr_display
                                    && native_pq
                                    && chosen_codec != VideoCodec::H264;
                                if let Ok(new_enc) = HardwareVideoEncoder::new(
                                    &duplicator.device,
                                    vendor,
                                    chosen_codec,
                                    duplicator.out_width,
                                    duplicator.out_height,
                                    cfg.fps,
                                    eff_bitrate,
                                    is_10bit,
                                ) {
                                    encoder = new_enc;
                                    *meta_arc.lock() = Some((
                                        chosen_codec,
                                        duplicator.out_width,
                                        duplicator.out_height,
                                        cfg.fps,
                                        eff_bitrate,
                                    ));
                                    if let Some(ref mut r) = *ring_arc.lock() {
                                        r.clear_all();
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!("Replay capture error: {e}");
                            std::thread::sleep(std::time::Duration::from_millis(120));
                        }
                    }
                }

                audio.stop();
                drop(encoder);
                drop(duplicator);
                // Only clear shared state if no newer session has replaced us!
                if is_current() {
                    active_flag.store(false, Ordering::Release);
                    *meta_arc.lock() = None;
                    *ring_arc.lock() = None;
                }
                if !stopped_emitted.swap(true, Ordering::AcqRel) {
                    notice_cb(ReplayNotice::Stopped);
                }
            })
            .ok();

        self.worker = handle;
    }

    /// Non-blocking stop: signals worker to exit immediately and updates UI state without
    /// ever blocking the backend command thread on COM/D3D11/WASAPI teardown.
    pub fn stop(&mut self) {
        let was_active = self.active.swap(false, Ordering::AcqRel);
        self.stop_signal.store(true, Ordering::Release);
        if was_active && !self.stopped_emitted.swap(true, Ordering::AcqRel) {
            (self.on_notice)(ReplayNotice::Stopped);
        }
    }

    /// Silent stop used for lid-close / display-off / system suspend auto-pause:
    /// releases DXGI, D3D11 (allowing dGPU to enter D3cold), NVENC and WASAPI completely
    /// without showing a "stopped" toast popup.
    pub fn stop_silent(&mut self) {
        self.active.store(false, Ordering::Release);
        self.stopped_emitted.store(true, Ordering::Release);
        self.stop_signal.store(true, Ordering::Release);
    }

    pub fn save_replay(&self, export_dir: &str) {
        if !self.is_active() {
            (self.on_notice)(ReplayNotice::SaveError("即时回放未开启".to_string()));
            return;
        }
        // Prevent rapid double-press from spawning overlapping muxers onto the same file.
        if self.exporting.swap(true, Ordering::AcqRel) {
            return;
        }

        let Some((codec, width, height, fps, bitrate_mbps)) = *self.active_meta.lock() else {
            self.exporting.store(false, Ordering::Release);
            return;
        };
        let sources = {
            let guard = self.ring.lock();
            let Some(ref r) = *guard else {
                self.exporting.store(false, Ordering::Release);
                return;
            };
            r.snapshot_sources_for_export()
        };

        let out_dir = crate::resolve_replay_export_dir(export_dir);
        let stem = unsafe {
            let st = GetLocalTime();
            format!(
                "Alcor {:04}.{:02}.{:02} - {:02}.{:02}.{:02}.DVR",
                st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
            )
        };
        let mut out_path = out_dir.join(format!("{stem}.mp4"));
        if out_path.exists() {
            for suffix in 2..=99u32 {
                let candidate = out_dir.join(format!("{stem} ({suffix}).mp4"));
                if !candidate.exists() {
                    out_path = candidate;
                    break;
                }
            }
        }
        let notice_cb = self.on_notice.clone();
        let exporting_flag = self.exporting.clone();

        if std::thread::Builder::new()
            .name("alcor-muxer".to_string())
            .spawn(move || {
                struct ExportGuard(Arc<AtomicBool>);
                impl Drop for ExportGuard {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _guard = ExportGuard(exporting_flag);
                argus_core::qos::apply_background_eco_qos();
                let segments: Vec<_> = sources
                    .into_iter()
                    .filter_map(crate::ring_buffer::ExportSource::materialize)
                    .collect();
                match export_segments_to_mp4(
                    &out_path,
                    &segments,
                    codec,
                    width,
                    height,
                    fps,
                    bitrate_mbps,
                ) {
                    Ok(()) => notice_cb(ReplayNotice::Saved(out_path)),
                    Err(e) => notice_cb(ReplayNotice::SaveError(format!("保存回放失败: {e}"))),
                }
            })
            .is_err()
        {
            self.exporting.store(false, Ordering::Release);
        }
    }

    pub fn on_switched_to_dc<F>(&self, cfg: &ReplayConfig, stop_callback: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        if !self.is_active() {
            return;
        }
        if !should_show_dc_toast(cfg.dc_toast_suppressed_date.as_deref()) {
            return;
        }
        let notice_cb = self.on_notice.clone();
        show_dc_power_toast(move |action| match action {
            DcToastAction::SuppressToday => {
                notice_cb(ReplayNotice::DcSuppressedToday(today_local_date_string()));
            }
            DcToastAction::DisableReplay => {
                stop_callback();
            }
        });
    }
}

impl Drop for ReplayController {
    fn drop(&mut self) {
        self.stop_silent();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}
