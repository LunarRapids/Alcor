use crate::audio::{AudioCaptureConfig, WasapiAudioCapturer, qpc_now_us, set_live_audio_params};
use crate::capability::{
    AdmissionResult, UNSUPPORTED_GPU_MESSAGE, VideoCodec, probe_hardware_encoder_admission,
    probe_hardware_encoder_admission_for_device,
};
use crate::capture::{CaptureStep, DxgiDuplicator};
use crate::encoder::HardwareVideoEncoder;
use crate::muxer::{LiveMp4Recorder, export_segments_to_mp4};
use crate::ring_buffer::{
    DualModeRingBuffer, resolve_effective_buffer_mode, sweep_orphan_disk_segments,
};
use crate::toast::{
    DcToastAction, should_show_dc_toast, show_dc_power_toast, today_local_date_string,
};
use crate::{
    BufferMode, HdrMode, ReplayConfig, ReplayMonitorTarget, resolve_effective_bitrate_mbps,
    resolve_replay_export_dir, resolve_replay_tmp_dir,
};
use libloading::Library;
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread,
    SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_ABOVE_NORMAL, TIMER_ALL_ACCESS,
    WaitForSingleObject,
};

/// Raises capture thread priority and registers with Windows MMCSS ("Capture") while active
/// so demanding 3D games never preempt frame pacing. Zero power impact while sleeping.
struct CapturePriorityGuard {
    _avrt: Option<Library>,
    avrt_handle: isize,
}

impl CapturePriorityGuard {
    fn enter() -> Self {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
        let mut avrt_handle = 0isize;
        let avrt = unsafe { Library::new("avrt.dll").ok() };
        if let Some(ref lib) = avrt {
            type SetCharFn = unsafe extern "system" fn(*const u16, *mut u32) -> isize;
            if let Ok(func) = unsafe { lib.get::<SetCharFn>(b"AvSetMmThreadCharacteristicsW\0") } {
                let name: Vec<u16> = "Capture\0".encode_utf16().collect();
                let mut task_idx = 0u32;
                let h = unsafe { func(name.as_ptr(), &mut task_idx) };
                if h != 0 {
                    avrt_handle = h;
                }
            }
        }
        Self {
            _avrt: avrt,
            avrt_handle,
        }
    }
}

impl Drop for CapturePriorityGuard {
    fn drop(&mut self) {
        if self.avrt_handle != 0
            && let Some(ref lib) = self._avrt
        {
            type RevertFn = unsafe extern "system" fn(isize) -> i32;
            if let Ok(func) = unsafe { lib.get::<RevertFn>(b"AvRevertMmThreadCharacteristics\0") } {
                unsafe {
                    let _ = func(self.avrt_handle);
                }
            }
        }
    }
}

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
        if us < 400 {
            return;
        }
        if !self.0.is_invalid() {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordStopReason {
    Manual,
    DisplayModeChanged,
    DisplaySwitched,
    DiskLow,
}

#[derive(Debug, Clone)]
pub enum ReplayNotice {
    Started {
        backend: String,
        buffer_mode: BufferMode,
        silent: bool,
    },
    Stopped,
    SavingReplay,
    Saved(PathBuf),
    /// Non-fatal export error (Replay capture session remains running).
    SaveError(String),
    Error(String),
    DcSuppressedToday(String),
    /// Manual screen recording lifecycle notifications.
    RecordStarted,
    RecordPaused,
    RecordResumed,
    RecordSaving,
    RecordSaved {
        path: PathBuf,
        reason: RecordStopReason,
    },
    RecordError(String),
}

#[derive(Clone)]
struct ActiveStreamMeta {
    codec: VideoCodec,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_mbps: u32,
    is_10bit_hdr: bool,
    audio_tracks: u8,
    sequence_header: Option<Vec<u8>>,
}

#[derive(Clone)]
struct PendingRecordSpec {
    out_path: PathBuf,
}

fn build_timestamped_mp4_path(export_dir: &str, organize_by_app: bool, prefix: &str) -> PathBuf {
    let base_dir = resolve_replay_export_dir(export_dir);
    let out_dir = alcor_app::settings::resolve_app_archive_dir(&base_dir, organize_by_app, None);
    let stem = unsafe {
        let st = GetLocalTime();
        format!(
            "{prefix}_{:04}{:02}{:02}_{:02}{:02}{:02}",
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
    out_path
}

fn finish_recorder_async(
    recorder: LiveMp4Recorder,
    reason: RecordStopReason,
    notice_cb: Arc<dyn Fn(ReplayNotice) + Send + Sync>,
    record_saving: Arc<AtomicBool>,
) {
    record_saving.store(true, Ordering::Release);
    notice_cb(ReplayNotice::RecordSaving);
    let rs_thread = record_saving.clone();
    let cb_thread = notice_cb.clone();
    let spawned = std::thread::Builder::new()
        .name("alcor-rec-finalize".into())
        .spawn(move || {
            struct Guard(Arc<AtomicBool>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _g = Guard(rs_thread);
            match recorder.finish() {
                Ok(path) => cb_thread(ReplayNotice::RecordSaved { path, reason }),
                Err(e) => {
                    log::warn!("Recording finalize failed: {e}");
                    let key = if e.to_string().contains("no_frames") {
                        "no_frames"
                    } else {
                        "write_failed"
                    };
                    cb_thread(ReplayNotice::RecordError(key.into()));
                }
            }
        })
        .is_ok();
    if !spawned {
        record_saving.store(false, Ordering::Release);
        notice_cb(ReplayNotice::RecordError("write_failed".into()));
    }
}

pub struct ReplayController {
    /// True while Instant Replay logical mode is enabled.
    active: Arc<AtomicBool>,
    /// True while Manual Screen Recording logical mode is enabled.
    record_active: Arc<AtomicBool>,
    /// True while Manual Screen Recording is paused.
    record_paused: Arc<AtomicBool>,
    /// True while the shared capture+encoder worker thread is running.
    pipeline_running: Arc<AtomicBool>,
    exporting: Arc<AtomicBool>,
    record_saving: Arc<AtomicBool>,
    force_kf_on_next: Arc<AtomicBool>,
    session_gen: Arc<AtomicU64>,
    ring: Arc<Mutex<Option<DualModeRingBuffer>>>,
    recorder: Arc<Mutex<Option<LiveMp4Recorder>>>,
    pending_record: Arc<Mutex<Option<PendingRecordSpec>>>,
    record_elapsed_ms: Arc<AtomicU64>,
    record_bytes: Arc<AtomicU64>,
    stop_signal: Arc<AtomicBool>,
    stopped_emitted: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    active_meta: Arc<Mutex<Option<ActiveStreamMeta>>>,
    captured_device: Arc<Mutex<Option<String>>>,
    on_notice: Arc<dyn Fn(ReplayNotice) + Send + Sync>,
}

impl ReplayController {
    pub fn new<F>(tmp_dir: PathBuf, on_notice: F) -> Self
    where
        F: Fn(ReplayNotice) + Send + Sync + 'static,
    {
        sweep_orphan_disk_segments(&tmp_dir);

        Self {
            active: Arc::new(AtomicBool::new(false)),
            record_active: Arc::new(AtomicBool::new(false)),
            record_paused: Arc::new(AtomicBool::new(false)),
            pipeline_running: Arc::new(AtomicBool::new(false)),
            exporting: Arc::new(AtomicBool::new(false)),
            record_saving: Arc::new(AtomicBool::new(false)),
            force_kf_on_next: Arc::new(AtomicBool::new(false)),
            session_gen: Arc::new(AtomicU64::new(0)),
            ring: Arc::new(Mutex::new(None)),
            recorder: Arc::new(Mutex::new(None)),
            pending_record: Arc::new(Mutex::new(None)),
            record_elapsed_ms: Arc::new(AtomicU64::new(0)),
            record_bytes: Arc::new(AtomicU64::new(0)),
            stop_signal: Arc::new(AtomicBool::new(false)),
            stopped_emitted: Arc::new(AtomicBool::new(false)),
            worker: None,
            active_meta: Arc::new(Mutex::new(None)),
            captured_device: Arc::new(Mutex::new(None)),
            on_notice: Arc::new(on_notice),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn is_recording(&self) -> bool {
        self.record_active.load(Ordering::Acquire)
    }

    pub fn is_record_paused(&self) -> bool {
        self.record_active.load(Ordering::Acquire) && self.record_paused.load(Ordering::Acquire)
    }

    pub fn is_saving_replay(&self) -> bool {
        self.exporting.load(Ordering::Acquire)
    }

    pub fn is_saving_record(&self) -> bool {
        self.record_saving.load(Ordering::Acquire)
    }

    /// Returns `(elapsed_ms, bytes_written)` for the current live recording session.
    pub fn record_progress(&self) -> (u64, u64) {
        if !self.is_recording() {
            return (0, 0);
        }
        if let Some(ref rec) = *self.recorder.lock() {
            return (
                rec.recorded_ms.load(Ordering::Relaxed),
                rec.bytes_written.load(Ordering::Relaxed),
            );
        }
        (
            self.record_elapsed_ms.load(Ordering::Relaxed),
            self.record_bytes.load(Ordering::Relaxed),
        )
    }

    pub fn captured_device_name(&self) -> Option<String> {
        self.captured_device.lock().clone()
    }

    pub fn toggle(&mut self, cfg: &ReplayConfig) {
        if self.is_active() {
            self.stop();
        } else {
            self.start(cfg.clone());
        }
    }

    /// Restarts an active Instant Replay session with updated parameters.
    /// Never disrupts an active manual screen recording.
    pub fn restart_with_config(&mut self, cfg: ReplayConfig, preserve_device: bool) {
        if !self.is_active() || self.is_recording() {
            return;
        }
        let prev_device = if preserve_device {
            self.captured_device_name()
        } else {
            None
        };
        self.stop_silent();
        self.start_inner(cfg, true, prev_device, true, false);
    }

    /// Switches an active Instant Replay session to capture a specific display device.
    /// If manual recording is active, caller should stop recording first per Scheme 1.
    pub fn switch_to_device(&mut self, cfg: ReplayConfig, device_name: String) {
        if !self.is_active() || self.is_recording() {
            return;
        }
        self.stop_silent();
        self.start_inner(cfg, true, Some(device_name), true, false);
    }

    pub fn start(&mut self, cfg: ReplayConfig) {
        if self.is_active() {
            return;
        }
        // Close Stop/Start TOCTOU: if an old worker is draining (`stop_signal == true`),
        // join it first so we never attach a new ring buffer to a dying pipeline.
        if self.stop_signal.load(Ordering::Acquire)
            && let Some(h) = self.worker.take()
        {
            let _ = h.join();
        }
        // Single-encoder fan-out: if Manual Recording is already running, attach the ring buffer
        // directly to the live encoder stream without restarting capture or duplicating GPU load.
        if self.pipeline_running.load(Ordering::Acquire)
            && !self.stop_signal.load(Ordering::Acquire)
        {
            let eff_bitrate = self
                .active_meta
                .lock()
                .as_ref()
                .map(|m| m.bitrate_mbps)
                .unwrap_or_else(|| {
                    resolve_effective_bitrate_mbps(
                        cfg.bitrate_mbps,
                        cfg.resolution,
                        None,
                        cfg.fps,
                        cfg.hdr_mode,
                    )
                });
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
            *self.ring.lock() = Some(ring);
            self.active.store(true, Ordering::Release);
            self.stopped_emitted.store(false, Ordering::Release);
            self.force_kf_on_next.store(true, Ordering::Release);
            (self.on_notice)(ReplayNotice::Started {
                backend: String::new(),
                buffer_mode: eff_mode,
                silent: false,
            });
            return;
        }
        self.start_inner(cfg, false, None, true, false);
    }

    /// Starts continuous manual screen recording (streaming directly to MP4 via `LiveMp4Recorder`).
    /// Reuses the active Instant Replay hardware encoder when already running.
    pub fn start_recording(&mut self, cfg: ReplayConfig) {
        if self.is_recording() {
            return;
        }
        let out_path = build_timestamped_mp4_path(&cfg.export_dir, cfg.organize_by_app, "Alcor_Record");
        self.record_elapsed_ms.store(0, Ordering::Release);
        self.record_bytes.store(0, Ordering::Release);
        self.record_paused.store(false, Ordering::Release);

        // Close Stop/StartRecording TOCTOU: join any draining worker before starting a new pipeline.
        if self.stop_signal.load(Ordering::Acquire)
            && let Some(h) = self.worker.take()
        {
            let _ = h.join();
        }

        if self.pipeline_running.load(Ordering::Acquire)
            && !self.stop_signal.load(Ordering::Acquire)
        {
            // Attach LiveMp4Recorder onto the existing running encoder stream immediately!
            let meta_opt = self.active_meta.lock().clone();
            if let Some(meta) = meta_opt {
                match LiveMp4Recorder::start(
                    out_path,
                    meta.codec,
                    meta.width,
                    meta.height,
                    meta.fps,
                    meta.bitrate_mbps,
                    meta.is_10bit_hdr,
                    meta.sequence_header,
                    meta.audio_tracks,
                ) {
                    Ok(rec) => {
                        *self.recorder.lock() = Some(rec);
                        self.record_active.store(true, Ordering::Release);
                        self.force_kf_on_next.store(true, Ordering::Release);
                        (self.on_notice)(ReplayNotice::RecordStarted);
                    }
                    Err(e) => {
                        log::warn!("LiveMp4Recorder start failed: {e}");
                        let key = if e.to_string().contains("disk_low") {
                            "disk_low"
                        } else {
                            "dir_unwritable"
                        };
                        (self.on_notice)(ReplayNotice::RecordError(key.into()));
                    }
                }
            } else {
                // Worker is mid-initialization: hand off PendingRecordSpec to attach as soon as ready.
                *self.pending_record.lock() = Some(PendingRecordSpec { out_path });
                self.record_active.store(true, Ordering::Release);
            }
            return;
        }

        *self.pending_record.lock() = Some(PendingRecordSpec { out_path });
        self.start_inner(cfg, true, None, false, true);
    }

    pub fn toggle_record_pause(&mut self) {
        if !self.is_recording() {
            return;
        }
        let now_paused = !self.record_paused.load(Ordering::Acquire);
        self.record_paused.store(now_paused, Ordering::Release);
        let qpc = qpc_now_us();
        if let Some(ref rec) = *self.recorder.lock() {
            if now_paused {
                rec.pause(qpc);
            } else {
                rec.resume(qpc);
                self.force_kf_on_next.store(true, Ordering::Release);
            }
        }
        if now_paused {
            (self.on_notice)(ReplayNotice::RecordPaused);
        } else {
            (self.on_notice)(ReplayNotice::RecordResumed);
        }
    }

    pub fn stop_recording(&mut self, reason: RecordStopReason) {
        let was_rec = self.record_active.swap(false, Ordering::AcqRel);
        self.record_paused.store(false, Ordering::Release);
        let had_pending = self.pending_record.lock().take().is_some();
        let rec_opt = self.recorder.lock().take();
        if !self.active.load(Ordering::Acquire) {
            self.stop_signal.store(true, Ordering::Release);
            *self.captured_device.lock() = None;
        }
        if let Some(rec) = rec_opt {
            finish_recorder_async(
                rec,
                reason,
                self.on_notice.clone(),
                self.record_saving.clone(),
            );
        } else if was_rec && !had_pending {
            (self.on_notice)(ReplayNotice::RecordError("no_frames".into()));
        }
    }

    fn start_inner(
        &mut self,
        cfg: ReplayConfig,
        silent_replay_start: bool,
        forced_device: Option<String>,
        want_replay: bool,
        want_record: bool,
    ) {
        let prev_worker = self.worker.take();
        let my_gen = self.session_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stopped_emitted = Arc::new(AtomicBool::new(false));
        self.stop_signal = stop_flag.clone();
        self.stopped_emitted = stopped_emitted.clone();
        self.pipeline_running.store(true, Ordering::Release);
        if want_replay {
            self.active.store(true, Ordering::Release);
        }
        if want_record {
            self.record_active.store(true, Ordering::Release);
            self.record_paused.store(false, Ordering::Release);
        }
        self.force_kf_on_next.store(false, Ordering::Release);

        let active_flag = self.active.clone();
        let record_flag = self.record_active.clone();
        let record_paused_flag = self.record_paused.clone();
        let pipeline_flag = self.pipeline_running.clone();
        let record_saving_flag = self.record_saving.clone();
        let force_kf = self.force_kf_on_next.clone();
        let session_gen = self.session_gen.clone();
        let ring_arc = self.ring.clone();
        let recorder_arc = self.recorder.clone();
        let pending_rec_arc = self.pending_record.clone();
        let meta_arc = self.active_meta.clone();
        let captured_dev_arc = self.captured_device.clone();
        let notice_cb = self.on_notice.clone();

        let handle = std::thread::Builder::new()
            .name("alcor-capture".to_string())
            .spawn(move || {
                if let Some(prev) = prev_worker {
                    let _ = prev.join();
                }
                let is_current = || session_gen.load(Ordering::Acquire) == my_gen;
                let fail_start = |reason_code: &str| {
                    let was_rec = record_flag.swap(false, Ordering::AcqRel);
                    let was_rep = active_flag.swap(false, Ordering::AcqRel);
                    record_paused_flag.store(false, Ordering::Release);
                    *pending_rec_arc.lock() = None;
                    if is_current() {
                        pipeline_flag.store(false, Ordering::Release);
                        *captured_dev_arc.lock() = None;
                        *ring_arc.lock() = None;
                    }
                    if was_rec {
                        notice_cb(ReplayNotice::RecordError(reason_code.to_string()));
                    }
                    if was_rep {
                        notice_cb(ReplayNotice::Error(reason_code.to_string()));
                    }
                };

                if stop_flag.load(Ordering::Acquire) || !is_current() {
                    if is_current() {
                        pipeline_flag.store(false, Ordering::Release);
                        active_flag.store(false, Ordering::Release);
                        record_flag.store(false, Ordering::Release);
                    }
                    return;
                }

                // Target monitor selection: Primary by default, or specific physical display device.
                let admission = if let Some(ref dev) = forced_device {
                    probe_hardware_encoder_admission_for_device(dev)
                } else {
                    match &cfg.target_monitor {
                        ReplayMonitorTarget::Device(dev) => {
                            match probe_hardware_encoder_admission_for_device(dev) {
                                ok @ AdmissionResult::Supported { .. } => ok,
                                AdmissionResult::Unsupported { .. } => {
                                    // Disconnected/removed custom display falls back to primary.
                                    probe_hardware_encoder_admission(false)
                                }
                            }
                        }
                        ReplayMonitorTarget::Primary => probe_hardware_encoder_admission(false),
                    }
                };

                let (target, codec, backend_label) = match admission {
                    AdmissionResult::Supported {
                        target,
                        codec,
                        backend_label,
                    } => (target, codec, backend_label),
                    AdmissionResult::Unsupported {
                        adapter_name,
                        reason,
                    } => {
                        log::warn!("Hardware encoder unsupported ({adapter_name}): {reason}");
                        fail_start("unsupported_gpu");
                        return;
                    }
                };
                let target_device_name = target.device_name.clone();

                if stop_flag.load(Ordering::Acquire) || !is_current() {
                    if is_current() {
                        pipeline_flag.store(false, Ordering::Release);
                        active_flag.store(false, Ordering::Release);
                        record_flag.store(false, Ordering::Release);
                    }
                    return;
                }

                let _priority_guard = CapturePriorityGuard::enter();
                let native_pq = cfg.hdr_mode == HdrMode::Native10BitPq;
                let vendor = target.vendor;
                let mut duplicator = match DxgiDuplicator::new(
                    target,
                    native_pq,
                    cfg.resolution.max_height(),
                    cfg.fps,
                    cfg.capture_cursor,
                ) {
                    Ok(d) => d,
                    Err(e) => {
                        log::warn!("DXGI capture init failed: {e}");
                        fail_start("capture_init_failed");
                        return;
                    }
                };

                let actual_hdr_mode = if duplicator.is_hdr_display && native_pq {
                    HdrMode::Native10BitPq
                } else {
                    HdrMode::AutoToneMapSdr
                };
                let mut eff_bitrate = resolve_effective_bitrate_mbps(
                    cfg.bitrate_mbps,
                    cfg.resolution,
                    Some(duplicator.out_width.min(duplicator.out_height)),
                    cfg.fps,
                    actual_hdr_mode,
                );
                let replay_tmp_dir = resolve_replay_tmp_dir(&cfg.temp_dir);
                let eff_mode = resolve_effective_buffer_mode(
                    cfg.buffer_mode,
                    cfg.duration_secs,
                    eff_bitrate,
                    cfg.memory_budget_mb,
                );
                if active_flag.load(Ordering::Acquire) {
                    let ring = DualModeRingBuffer::new(
                        eff_mode,
                        cfg.duration_secs,
                        cfg.disk_segment_secs,
                        eff_bitrate,
                        replay_tmp_dir,
                    );
                    *ring_arc.lock() = Some(ring);
                }

                let mut candidates = vec![codec];
                if !candidates.contains(&VideoCodec::Hevc) {
                    candidates.push(VideoCodec::Hevc);
                }
                if !candidates.contains(&VideoCodec::H264) {
                    candidates.push(VideoCodec::H264);
                }

                let mut chosen_codec = codec;
                let mut chosen_10bit = false;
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
                            chosen_10bit = is_10bit;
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
                        pipeline_flag.store(false, Ordering::Release);
                        active_flag.store(false, Ordering::Release);
                        record_flag.store(false, Ordering::Release);
                        *ring_arc.lock() = None;
                    }
                    return;
                }
                let mut encoder = match enc_opt {
                    Some(enc) => enc,
                    None => {
                        drop(duplicator);
                        log::warn!("Hardware encoder init failed: {last_enc_err}");
                        fail_start("unsupported_gpu");
                        return;
                    }
                };

                let audio_tracks: u8 = if cfg.capture_system_audio && cfg.capture_mic && cfg.dual_audio_tracks {
                    2
                } else if cfg.capture_system_audio || cfg.capture_mic {
                    1
                } else {
                    0
                };
                set_live_audio_params(
                    cfg.system_audio_volume_pct,
                    cfg.mic_gain_pct,
                    cfg.mic_noise_gate_enabled,
                    cfg.mic_noise_gate_pct,
                    cfg.mic_ducking_enabled && audio_tracks < 2,
                    cfg.mic_ducking_target_pct,
                );
                let initial_meta = ActiveStreamMeta {
                    codec: chosen_codec,
                    width: duplicator.out_width,
                    height: duplicator.out_height,
                    fps: cfg.fps,
                    bitrate_mbps: eff_bitrate,
                    is_10bit_hdr: chosen_10bit,
                    audio_tracks,
                    sequence_header: encoder.sequence_header(),
                };
                *meta_arc.lock() = Some(initial_meta.clone());
                *captured_dev_arc.lock() = if target_device_name.is_empty() {
                    None
                } else {
                    Some(target_device_name)
                };

                // Attach pending LiveMp4Recorder if manual recording requested this launch.
                if let Some(pending) = pending_rec_arc.lock().take() {
                    match LiveMp4Recorder::start(
                        pending.out_path,
                        initial_meta.codec,
                        initial_meta.width,
                        initial_meta.height,
                        initial_meta.fps,
                        initial_meta.bitrate_mbps,
                        initial_meta.is_10bit_hdr,
                        initial_meta.sequence_header.clone(),
                        audio_tracks,
                    ) {
                        Ok(rec) => {
                            *recorder_arc.lock() = Some(rec);
                            encoder.force_keyframe();
                            notice_cb(ReplayNotice::RecordStarted);
                        }
                        Err(e) => {
                            log::warn!("LiveMp4Recorder start failed: {e}");
                            record_flag.store(false, Ordering::Release);
                            let key = if e.to_string().contains("disk_low") {
                                "disk_low"
                            } else {
                                "dir_unwritable"
                            };
                            notice_cb(ReplayNotice::RecordError(key.into()));
                            if !active_flag.load(Ordering::Acquire) {
                                drop(encoder);
                                drop(duplicator);
                                if is_current() {
                                    pipeline_flag.store(false, Ordering::Release);
                                    *meta_arc.lock() = None;
                                    *captured_dev_arc.lock() = None;
                                }
                                return;
                            }
                        }
                    }
                }

                let ring_audio = ring_arc.clone();
                let rec_audio = recorder_arc.clone();
                let active_audio = active_flag.clone();
                let rec_active_audio = record_flag.clone();
                let rec_paused_audio = record_paused_flag.clone();
                let mut audio = WasapiAudioCapturer::start(
                    AudioCaptureConfig {
                        capture_system: cfg.capture_system_audio,
                        system_device_id: cfg.system_audio_device_id.clone(),
                        capture_mic: cfg.capture_mic,
                        mic_device_id: cfg.mic_device_id.clone(),
                        dual_audio_tracks: audio_tracks == 2,
                    },
                    move |chunk| {
                        // Never push audio during Windows Lock Screen (prevents A/V desync).
                        if alcor_core::qos::is_session_locked() {
                            return;
                        }
                        let need_replay = active_audio.load(Ordering::Relaxed);
                        let need_rec = rec_active_audio.load(Ordering::Relaxed)
                            && !rec_paused_audio.load(Ordering::Relaxed);
                        if need_replay && need_rec {
                            if let Some(ref rec) = *rec_audio.lock() {
                                rec.push_audio(chunk.clone());
                            }
                            if let Some(ref mut r) = *ring_audio.lock() {
                                r.push_audio(chunk);
                            }
                        } else if need_rec {
                            if let Some(ref rec) = *rec_audio.lock() {
                                rec.push_audio(chunk);
                            }
                        } else if need_replay
                            && let Some(ref mut r) = *ring_audio.lock()
                        {
                            r.push_audio(chunk);
                        }
                    },
                );

                if active_flag.load(Ordering::Acquire) {
                    notice_cb(ReplayNotice::Started {
                        backend: backend_label,
                        buffer_mode: eff_mode,
                        silent: silent_replay_start,
                    });
                }

                let target_fps = cfg.fps.clamp(15, 120) as u64;
                let frame_interval_us = 1_000_000u64 / target_fps;
                let active_wait_ms = ((frame_interval_us / 2) / 1_000).clamp(3, 8) as u32;
                // Drop into zero-GPU static idle quickly (~4 frames) to avoid burning iGPU
                // media engine utilization encoding duplicate static desktop frames.
                let static_idle_threshold: u32 = 4;
                let keyframe_interval_us = (cfg.disk_segment_secs.clamp(2, 5) as u64) * 1_000_000;
                let mut cadence_origin_us = qpc_now_us();
                let mut cadence_frame_idx: u64 = 0;
                let mut last_encoded_qpc: u64 = 0;
                let mut last_keyframe_qpc: u64 = 0;
                let mut seq_header_captured = encoder.sequence_header().is_some();
                let mut idle_slots: u32 = 0;
                let mut consecutive_active_frames: u32 = 0;
                let mut consecutive_capture_errors: u32 = 0;
                let mut lock_paused_recorder = false;
                let mut in_static_idle = false;

                let push_packets = |ring_arc: &Arc<Mutex<Option<DualModeRingBuffer>>>,
                                    recorder_arc: &Arc<Mutex<Option<LiveMp4Recorder>>>,
                                    meta_arc: &Arc<Mutex<Option<ActiveStreamMeta>>>,
                                    encoder: &HardwareVideoEncoder,
                                    seq_header_captured: &mut bool,
                                    last_keyframe_qpc: &mut u64,
                                    pkts: Vec<crate::encoder::EncodedVideoPacket>| {
                    if pkts.is_empty() {
                        return;
                    }
                    if !*seq_header_captured
                        && let Some(hdr) = encoder.sequence_header()
                    {
                        if let Some(ref mut m) = *meta_arc.lock() {
                            m.sequence_header = Some(hdr);
                        }
                        *seq_header_captured = true;
                    }
                    let need_replay = active_flag.load(Ordering::Relaxed);
                    let need_rec = record_flag.load(Ordering::Relaxed)
                        && !record_paused_flag.load(Ordering::Relaxed);
                    for pkt in pkts {
                        if pkt.is_keyframe {
                            *last_keyframe_qpc = (*last_keyframe_qpc).max(pkt.qpc_us);
                        }
                        if need_replay && need_rec {
                            if let Some(ref rec) = *recorder_arc.lock() {
                                rec.push_video(pkt.clone());
                            }
                            if let Some(ref mut r) = *ring_arc.lock() {
                                r.push_video(pkt);
                            }
                        } else if need_rec {
                            if let Some(ref rec) = *recorder_arc.lock() {
                                rec.push_video(pkt);
                            }
                        } else if need_replay
                            && let Some(ref mut r) = *ring_arc.lock()
                        {
                            r.push_video(pkt);
                        }
                    }
                };

                // Returns true when the worker should stop completely (manual recording stopped
                // per Scheme B on display mode change and Instant Replay is not active, OR encoder
                // rebuild failed and cannot continue).
                let rebuild_on_reconnect = |duplicator: &DxgiDuplicator,
                                            encoder: &mut HardwareVideoEncoder,
                                            eff_bitrate: &mut u32,
                                            seq_header_captured: &mut bool,
                                            last_keyframe_qpc: &mut u64|
                 -> bool {
                    let is_10bit = duplicator.is_hdr_display
                        && native_pq
                        && chosen_codec != VideoCodec::H264;
                    let hdr_for_br = if is_10bit {
                        HdrMode::Native10BitPq
                    } else {
                        HdrMode::AutoToneMapSdr
                    };
                    let next_br = resolve_effective_bitrate_mbps(
                        cfg.bitrate_mbps,
                        cfg.resolution,
                        Some(duplicator.out_width.min(duplicator.out_height)),
                        cfg.fps,
                        hdr_for_br,
                    );
                    if duplicator.out_width == encoder.width
                        && duplicator.out_height == encoder.height
                        && is_10bit == encoder.is_10bit
                        && next_br == encoder.bitrate_mbps
                    {
                        return false;
                    }

                    // Scheme B: resolution/orientation/HDR changed — conservatively finalize & stop
                    // manual recording immediately so no recorded footage is ever lost.
                    if record_flag.swap(false, Ordering::AcqRel) {
                        record_paused_flag.store(false, Ordering::Release);
                        if let Some(rec) = recorder_arc.lock().take() {
                            finish_recorder_async(
                                rec,
                                RecordStopReason::DisplayModeChanged,
                                notice_cb.clone(),
                                record_saving_flag.clone(),
                            );
                        }
                        if !active_flag.load(Ordering::Acquire) {
                            return true;
                        }
                    }

                    *eff_bitrate = next_br;
                    match HardwareVideoEncoder::new(
                        &duplicator.device,
                        vendor,
                        chosen_codec,
                        duplicator.out_width,
                        duplicator.out_height,
                        cfg.fps,
                        next_br,
                        is_10bit,
                    ) {
                        Ok(new_enc) => {
                            let hdr = new_enc.sequence_header();
                            *seq_header_captured = hdr.is_some();
                            *last_keyframe_qpc = 0;
                            *encoder = new_enc;
                            *meta_arc.lock() = Some(ActiveStreamMeta {
                                codec: chosen_codec,
                                width: duplicator.out_width,
                                height: duplicator.out_height,
                                fps: cfg.fps,
                                bitrate_mbps: next_br,
                                is_10bit_hdr: is_10bit,
                                audio_tracks,
                                sequence_header: hdr,
                            });
                            if let Some(ref mut r) = *ring_arc.lock() {
                                r.clear_all();
                            }
                            false
                        }
                        Err(e) => {
                            log::warn!("HardwareVideoEncoder rebuild after mode change failed: {e}");
                            notice_cb(ReplayNotice::Error("encode_failed".into()));
                            true
                        }
                    }
                };

                let mut consecutive_encode_errors: u32 = 0;
                let pace_timer = PaceTimer::new();
                while !stop_flag.load(Ordering::Acquire) {
                    // Close any startup TOCTOU window if start_recording queued a pending_record
                    // right as the worker was publishing active_meta.
                    if record_flag.load(Ordering::Acquire) && recorder_arc.lock().is_none()
                        && let Some(pending) = pending_rec_arc.lock().take()
                        && let Some(meta) = meta_arc.lock().clone()
                    {
                        match LiveMp4Recorder::start(
                            pending.out_path,
                            meta.codec,
                            meta.width,
                            meta.height,
                            meta.fps,
                            meta.bitrate_mbps,
                            meta.is_10bit_hdr,
                            meta.sequence_header,
                            meta.audio_tracks,
                        ) {
                            Ok(rec) => {
                                *recorder_arc.lock() = Some(rec);
                                encoder.force_keyframe();
                                notice_cb(ReplayNotice::RecordStarted);
                            }
                            Err(e) => {
                                log::warn!("LiveMp4Recorder late attach failed: {e}");
                                record_flag.store(false, Ordering::Release);
                                let key = if e.to_string().contains("disk_low") {
                                    "disk_low"
                                } else {
                                    "dir_unwritable"
                                };
                                notice_cb(ReplayNotice::RecordError(key.into()));
                            }
                        }
                    }

                    // Pause cleanly during Windows Lock Screen (Win+L) or display-off without
                    // 10 Hz DXGI spin or audio/video PTS desync on unlock/wake.
                    if alcor_core::qos::is_session_locked() || !alcor_core::qos::is_display_on() {
                        if !lock_paused_recorder {
                            lock_paused_recorder = true;
                            if let Some(ref rec) = *recorder_arc.lock()
                                && !record_paused_flag.load(Ordering::Acquire)
                            {
                                rec.pause(qpc_now_us());
                            }
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        cadence_origin_us = qpc_now_us();
                        cadence_frame_idx = 0;
                        continue;
                    } else if lock_paused_recorder {
                        lock_paused_recorder = false;
                        if let Some(ref rec) = *recorder_arc.lock()
                            && !record_paused_flag.load(Ordering::Acquire)
                        {
                            rec.resume(qpc_now_us());
                            force_kf.store(true, Ordering::Release);
                        }
                    }

                    // Check disk-space / write-error guardrail on active manual recorder.
                    let rec_abort = {
                        let guard = recorder_arc.lock();
                        if let Some(ref rec) = *guard {
                            if rec.disk_low.load(Ordering::Acquire) {
                                Some(true)
                            } else if rec.write_failed.load(Ordering::Acquire) {
                                Some(false)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };
                    if let Some(is_disk_low) = rec_abort {
                        record_flag.store(false, Ordering::Release);
                        record_paused_flag.store(false, Ordering::Release);
                        if let Some(rec) = recorder_arc.lock().take() {
                            if is_disk_low {
                                finish_recorder_async(
                                    rec,
                                    RecordStopReason::DiskLow,
                                    notice_cb.clone(),
                                    record_saving_flag.clone(),
                                );
                            } else {
                                // Explicitly surface write failure instead of a false green saved toast.
                                let cb = notice_cb.clone();
                                let rs = record_saving_flag.clone();
                                rs.store(true, Ordering::Release);
                                let _ = std::thread::Builder::new()
                                    .name("alcor-rec-abort".into())
                                    .spawn(move || {
                                        let _ = rec.finish();
                                        rs.store(false, Ordering::Release);
                                        cb(ReplayNotice::RecordError("write_failed".into()));
                                    });
                            }
                        }
                        if !active_flag.load(Ordering::Acquire) {
                            break;
                        }
                    }

                    // Exit cleanly if both logical modes have been turned off.
                    let replay_on = active_flag.load(Ordering::Acquire);
                    let rec_on = record_flag.load(Ordering::Acquire);
                    if !replay_on && !rec_on {
                        break;
                    }

                    // Zero-GPU sleep while manual recording is paused and Instant Replay is OFF.
                    if !replay_on && rec_on && record_paused_flag.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(60));
                        cadence_origin_us = qpc_now_us();
                        cadence_frame_idx = 0;
                        continue;
                    }

                    if in_static_idle {
                        let trailing = encoder.drain_ready_packets(
                            last_encoded_qpc.max(qpc_now_us()),
                            frame_interval_us,
                        );
                        push_packets(
                            &ring_arc,
                            &recorder_arc,
                            &meta_arc,
                            &encoder,
                            &mut seq_header_captured,
                            &mut last_keyframe_qpc,
                            trailing,
                        );

                        let idle_wait_ms = if alcor_core::qos::is_on_ac_power() {
                            500
                        } else {
                            1000
                        };
                        match duplicator.acquire_next_frame(idle_wait_ms) {
                            Ok(CaptureStep::Frame { texture, .. }) => {
                            consecutive_capture_errors = 0;
                                let now = qpc_now_us().max(last_encoded_qpc.saturating_add(1_000));
                                in_static_idle = false;
                                idle_slots = 0;
                                consecutive_active_frames = 1;
                                cadence_origin_us = now;
                                cadence_frame_idx = 1;
                                if force_kf.swap(false, Ordering::AcqRel)
                                    || now.saturating_sub(last_keyframe_qpc) >= 2_000_000
                                {
                                    encoder.force_keyframe();
                                }
                                last_encoded_qpc = now;
                                match encoder.encode_texture(&texture, now, frame_interval_us) {
                                    Ok(pkts) => {
                                        consecutive_encode_errors = 0;
                                        push_packets(
                                            &ring_arc,
                                            &recorder_arc,
                                            &meta_arc,
                                            &encoder,
                                            &mut seq_header_captured,
                                            &mut last_keyframe_qpc,
                                            pkts,
                                        );
                                    }
                                    Err(e) => {
                                        consecutive_encode_errors =
                                            consecutive_encode_errors.saturating_add(1);
                                        let dev_lost = unsafe {
                                            duplicator.device.GetDeviceRemovedReason().is_err()
                                        };
                                        if dev_lost || consecutive_encode_errors >= 5 {
                                            log::warn!("Hardware encode fatal error (device_lost={dev_lost}): {e}");
                                            if active_flag.load(Ordering::Acquire) {
                                                notice_cb(ReplayNotice::Error("encode_failed".into()));
                                            }
                                            if record_flag.load(Ordering::Acquire) {
                                                notice_cb(ReplayNotice::RecordError("encode_failed".into()));
                                            }
                                            break;
                                        }
                                    }
                                }
                            }
                            Ok(CaptureStep::StaticIdle) => {
                                let now = qpc_now_us();
                                let keepalive_us = if alcor_core::qos::is_on_ac_power() {
                                    2_000_000u64
                                } else {
                                    4_000_000u64
                                };
                                let forced_cut_kf = force_kf.load(Ordering::Acquire);
                                let need_keepalive = forced_cut_kf
                                    || now.saturating_sub(last_encoded_qpc) >= keepalive_us;
                                if need_keepalive
                                    && let Some(cached) = duplicator.last_surface()
                                {
                                    let forced = force_kf.swap(false, Ordering::AcqRel);
                                    let dur = now
                                        .saturating_sub(last_encoded_qpc)
                                        .clamp(frame_interval_us, keepalive_us);
                                    if forced
                                        || now.saturating_sub(last_keyframe_qpc)
                                            >= keyframe_interval_us.max(keepalive_us)
                                    {
                                        encoder.force_keyframe();
                                    }
                                    last_encoded_qpc = now;
                                    if let Ok(pkts) = encoder.encode_texture(&cached, now, dur) {
                                        push_packets(
                                            &ring_arc,
                                            &recorder_arc,
                                            &meta_arc,
                                            &encoder,
                                            &mut seq_header_captured,
                                            &mut last_keyframe_qpc,
                                            pkts,
                                        );
                                    }
                                }
                            }
                            Ok(CaptureStep::Reconnected) => {
                                in_static_idle = false;
                                idle_slots = 0;
                                consecutive_active_frames = 0;
                                cadence_origin_us = qpc_now_us();
                                cadence_frame_idx = 0;
                                if rebuild_on_reconnect(
                                    &duplicator,
                                    &mut encoder,
                                    &mut eff_bitrate,
                                    &mut seq_header_captured,
                                    &mut last_keyframe_qpc,
                                ) {
                                    break;
                                }
                            }
                            Err(e) => {
                                consecutive_capture_errors =
                                    consecutive_capture_errors.saturating_add(1);
                                if consecutive_capture_errors == 1
                                    || consecutive_capture_errors % 20 == 0
                                {
                                    log::warn!(
                                        "Idle capture error (#{consecutive_capture_errors}): {e}"
                                    );
                                }
                                if unsafe { duplicator.device.GetDeviceRemovedReason().is_err() } {
                                    log::warn!("DXGI device removed during idle capture; stopping session cleanly");
                                    if active_flag.load(Ordering::Acquire) {
                                        notice_cb(ReplayNotice::Error("capture_failed".into()));
                                    }
                                    if record_flag.load(Ordering::Acquire) {
                                        notice_cb(ReplayNotice::RecordError("capture_failed".into()));
                                    }
                                    break;
                                }
                                let backoff_ms = match consecutive_capture_errors {
                                    1..=2 => 100,
                                    3..=5 => 250,
                                    6..=10 => 500,
                                    _ => 1000,
                                };
                                std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                            }
                        }
                        continue;
                    }

                    let mut target_slot_us =
                        cadence_origin_us + (cadence_frame_idx * 1_000_000) / target_fps;
                    let now = qpc_now_us();
                    if now + 450 < target_slot_us {
                        pace_timer.sleep_us(target_slot_us - now);
                        if stop_flag.load(Ordering::Acquire) {
                            break;
                        }
                    } else if now > target_slot_us.saturating_add(frame_interval_us * 2) {
                        cadence_origin_us = now;
                        cadence_frame_idx = 0;
                        target_slot_us = now;
                    }

                    let mut step = duplicator.acquire_next_frame(0);
                    let mut waited_for_vblank = false;
                    if matches!(step, Ok(CaptureStep::StaticIdle)) {
                        waited_for_vblank = true;
                        step = duplicator.acquire_next_frame(active_wait_ms);
                    }

                    match step {
                        Ok(CaptureStep::Frame { texture, .. }) => {
                            consecutive_capture_errors = 0;
                            let arrived = qpc_now_us();
                            if waited_for_vblank && arrived > target_slot_us {
                                let nudge =
                                    ((arrived - target_slot_us) / 2).min(frame_interval_us / 2);
                                cadence_origin_us = cadence_origin_us.saturating_add(nudge);
                            }
                            let snapped = if arrived.abs_diff(target_slot_us) <= 2_500 {
                                target_slot_us
                            } else {
                                arrived
                            };
                            let frame_qpc = snapped.max(last_encoded_qpc.saturating_add(1_000));
                            let dur = if last_encoded_qpc > 0 {
                                frame_qpc
                                    .saturating_sub(last_encoded_qpc)
                                    .clamp(frame_interval_us / 2, frame_interval_us * 2)
                            } else {
                                frame_interval_us
                            };
                            if force_kf.swap(false, Ordering::AcqRel)
                                || (last_keyframe_qpc > 0
                                    && frame_qpc.saturating_sub(last_keyframe_qpc)
                                        >= keyframe_interval_us)
                            {
                                encoder.force_keyframe();
                            }
                            last_encoded_qpc = frame_qpc;
                            idle_slots = 0;
                            consecutive_active_frames = consecutive_active_frames.saturating_add(1);
                            cadence_frame_idx = cadence_frame_idx.saturating_add(1);
                            match encoder.encode_texture(&texture, frame_qpc, dur) {
                                Ok(pkts) => {
                                    consecutive_encode_errors = 0;
                                    push_packets(
                                        &ring_arc,
                                        &recorder_arc,
                                        &meta_arc,
                                        &encoder,
                                        &mut seq_header_captured,
                                        &mut last_keyframe_qpc,
                                        pkts,
                                    );
                                }
                                Err(e) => {
                                    consecutive_encode_errors =
                                        consecutive_encode_errors.saturating_add(1);
                                    let dev_lost = unsafe {
                                        duplicator.device.GetDeviceRemovedReason().is_err()
                                    };
                                    if dev_lost || consecutive_encode_errors >= 5 {
                                        log::warn!("Hardware encode fatal error (device_lost={dev_lost}): {e}");
                                        if active_flag.load(Ordering::Acquire) {
                                            notice_cb(ReplayNotice::Error("encode_failed".into()));
                                        }
                                        if record_flag.load(Ordering::Acquire) {
                                            notice_cb(ReplayNotice::RecordError("encode_failed".into()));
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                        Ok(CaptureStep::StaticIdle) => {
                            idle_slots = idle_slots.saturating_add(1);
                            cadence_frame_idx = cadence_frame_idx.saturating_add(1);
                            let sustained_motion = consecutive_active_frames >= 3;
                            if (!sustained_motion && idle_slots >= 2)
                                || idle_slots >= static_idle_threshold
                            {
                                in_static_idle = true;
                                consecutive_active_frames = 0;
                            } else if sustained_motion
                                && let Some(cached) = duplicator.last_surface()
                            {
                                let frame_qpc =
                                    target_slot_us.max(last_encoded_qpc.saturating_add(1_000));
                                if force_kf.swap(false, Ordering::AcqRel) {
                                    encoder.force_keyframe();
                                }
                                last_encoded_qpc = frame_qpc;
                                if let Ok(pkts) =
                                    encoder.encode_texture(&cached, frame_qpc, frame_interval_us)
                                {
                                    push_packets(
                                        &ring_arc,
                                        &recorder_arc,
                                        &meta_arc,
                                        &encoder,
                                        &mut seq_header_captured,
                                        &mut last_keyframe_qpc,
                                        pkts,
                                    );
                                }
                            }
                        }
                        Ok(CaptureStep::Reconnected) => {
                            cadence_origin_us = qpc_now_us();
                            cadence_frame_idx = 0;
                            idle_slots = 0;
                            consecutive_active_frames = 0;
                            if rebuild_on_reconnect(
                                &duplicator,
                                &mut encoder,
                                &mut eff_bitrate,
                                &mut seq_header_captured,
                                &mut last_keyframe_qpc,
                            ) {
                                break;
                            }
                        }
                        Err(e) => {
                            consecutive_capture_errors = consecutive_capture_errors.saturating_add(1);
                            if consecutive_capture_errors == 1
                                || consecutive_capture_errors % 20 == 0
                            {
                                log::warn!("Capture error (#{consecutive_capture_errors}): {e}");
                            }
                            if unsafe { duplicator.device.GetDeviceRemovedReason().is_err() } {
                                log::warn!("DXGI device removed during active capture; stopping session cleanly");
                                if active_flag.load(Ordering::Acquire) {
                                    notice_cb(ReplayNotice::Error("capture_failed".into()));
                                }
                                if record_flag.load(Ordering::Acquire) {
                                    notice_cb(ReplayNotice::RecordError("capture_failed".into()));
                                }
                                break;
                            }
                            let backoff_ms = match consecutive_capture_errors {
                                1..=2 => 100,
                                3..=5 => 250,
                                6..=10 => 500,
                                _ => 1000,
                            };
                            std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                        }
                    }
                }

                // Drain trailing packets before teardown.
                let final_pkts = encoder
                    .drain_ready_packets(last_encoded_qpc.max(qpc_now_us()), frame_interval_us);
                push_packets(
                    &ring_arc,
                    &recorder_arc,
                    &meta_arc,
                    &encoder,
                    &mut seq_header_captured,
                    &mut last_keyframe_qpc,
                    final_pkts,
                );

                // Finalize any still-open manual recorder safely on unexpected exit.
                if let Some(rec) = recorder_arc.lock().take() {
                    record_flag.store(false, Ordering::Release);
                    record_paused_flag.store(false, Ordering::Release);
                    finish_recorder_async(
                        rec,
                        RecordStopReason::Manual,
                        notice_cb.clone(),
                        record_saving_flag.clone(),
                    );
                }

                audio.stop();
                drop(encoder);
                drop(duplicator);
                if is_current() {
                    pipeline_flag.store(false, Ordering::Release);
                    let was_replay = active_flag.swap(false, Ordering::AcqRel);
                    record_flag.store(false, Ordering::Release);
                    record_paused_flag.store(false, Ordering::Release);
                    *meta_arc.lock() = None;
                    *captured_dev_arc.lock() = None;
                    *ring_arc.lock() = None;
                    if was_replay && !stopped_emitted.swap(true, Ordering::AcqRel) {
                        notice_cb(ReplayNotice::Stopped);
                    }
                }
            })
            .ok();

        self.worker = handle;
    }

    /// Stops Instant Replay without disturbing an active Manual Recording.
    pub fn stop(&mut self) {
        let was_active = self.active.swap(false, Ordering::AcqRel);
        *self.ring.lock() = None;
        if !self.record_active.load(Ordering::Acquire) {
            self.stop_signal.store(true, Ordering::Release);
            *self.captured_device.lock() = None;
        }
        if was_active && !self.stopped_emitted.swap(true, Ordering::AcqRel) {
            (self.on_notice)(ReplayNotice::Stopped);
        }
    }

    /// Silent stop for Instant Replay (lid-close / display-off / sleep / live restart).
    pub fn stop_silent(&mut self) {
        self.active.store(false, Ordering::Release);
        self.stopped_emitted.store(true, Ordering::Release);
        *self.ring.lock() = None;
        if !self.record_active.load(Ordering::Acquire) {
            self.stop_signal.store(true, Ordering::Release);
            *self.captured_device.lock() = None;
            *self.active_meta.lock() = None;
        }
    }

    /// Stops both Replay and Manual Recording cleanly (used on shutdown/lid-close),
    /// synchronously finalizing any open manual recording so the MP4 is never left truncated.
    pub fn shutdown_all(&mut self) {
        let was_rec = self.record_active.swap(false, Ordering::AcqRel);
        self.record_paused.store(false, Ordering::Release);
        let _ = self.pending_record.lock().take();
        let rec_opt = self.recorder.lock().take();
        self.stop_silent();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        // Finalize any recorder that was open (or taken above) synchronously before process exit.
        let rec_to_finish = rec_opt.or_else(|| self.recorder.lock().take());
        if let Some(rec) = rec_to_finish {
            let _ = rec.finish();
        } else {
            let _ = was_rec;
        }
    }

    pub fn save_replay(&self, export_dir: &str) {
        self.save_replay_with_archive(export_dir, false);
    }

    pub fn save_replay_with_archive(&self, export_dir: &str, organize_by_app: bool) {
        if !self.is_active() {
            (self.on_notice)(ReplayNotice::SaveError("replay_not_running".to_string()));
            return;
        }
        // Silently ignore duplicate presses while already exporting (no flicker, no duplicate file).
        if self.exporting.swap(true, Ordering::AcqRel) {
            return;
        }

        let Some(meta) = self.active_meta.lock().clone() else {
            self.exporting.store(false, Ordering::Release);
            (self.on_notice)(ReplayNotice::SaveError("no_frames".to_string()));
            return;
        };
        let out_path = build_timestamped_mp4_path(export_dir, organize_by_app, "Alcor_Replay");
        // Validate output directory writability & minimum free disk space BEFORE draining
        // the replay ring buffer so an export failure never destroys the user's buffered footage.
        if let Some(parent) = out_path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                self.exporting.store(false, Ordering::Release);
                (self.on_notice)(ReplayNotice::SaveError("dir_unwritable".to_string()));
                return;
            }
            if let Some(free) = crate::muxer::available_disk_bytes(parent)
                && free < 64 * 1024 * 1024
            {
                self.exporting.store(false, Ordering::Release);
                (self.on_notice)(ReplayNotice::SaveError("disk_low".to_string()));
                return;
            }
            let probe = parent.join(format!(".alcor_probe_{}.tmp", std::process::id()));
            if std::fs::write(&probe, b"").is_err() {
                self.exporting.store(false, Ordering::Release);
                (self.on_notice)(ReplayNotice::SaveError("dir_unwritable".to_string()));
                return;
            }
            let _ = std::fs::remove_file(&probe);
        }

        let sources = {
            let mut guard = self.ring.lock();
            let Some(ref mut r) = *guard else {
                self.exporting.store(false, Ordering::Release);
                (self.on_notice)(ReplayNotice::SaveError("no_frames".to_string()));
                return;
            };
            let taken = r.take_sources_for_export();
            if !taken.is_empty() {
                self.force_kf_on_next.store(true, Ordering::Release);
            }
            taken
        };
        if sources.is_empty() {
            self.exporting.store(false, Ordering::Release);
            (self.on_notice)(ReplayNotice::SaveError("no_frames".to_string()));
            return;
        }

        // Immediate feedback (<50ms) so the user knows save was triggered and won't mash the hotkey.
        (self.on_notice)(ReplayNotice::SavingReplay);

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
                alcor_core::qos::apply_background_eco_qos();
                let mut segments = Vec::with_capacity(sources.len());
                let mut missing_segment = false;
                for src in sources {
                    if let Some(seg) = src.materialize() {
                        segments.push(seg);
                    } else {
                        missing_segment = true;
                    }
                }
                if missing_segment || segments.is_empty() {
                    log::warn!("Export replay aborted: missing or unreadable disk segment");
                    notice_cb(ReplayNotice::SaveError("write_failed".to_string()));
                    return;
                }
                match export_segments_to_mp4(
                    &out_path,
                    &segments,
                    meta.codec,
                    meta.width,
                    meta.height,
                    meta.fps,
                    meta.bitrate_mbps,
                    meta.is_10bit_hdr,
                    meta.sequence_header.as_deref(),
                ) {
                    Ok(()) => notice_cb(ReplayNotice::Saved(out_path)),
                    Err(e) => {
                        log::warn!("Export replay failed: {e}");
                        notice_cb(ReplayNotice::SaveError("write_failed".to_string()));
                    }
                }
            })
            .is_err()
        {
            self.exporting.store(false, Ordering::Release);
            (self.on_notice)(ReplayNotice::SaveError("write_failed".to_string()));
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
            DcToastAction::DisableReplay => stop_callback(),
            DcToastAction::SuppressToday => {
                notice_cb(ReplayNotice::DcSuppressedToday(today_local_date_string()));
            }
        });
    }
}

impl Drop for ReplayController {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}
