use crate::audio::{WasapiAudioCapturer, qpc_now_us};
use crate::capability::{
    AdmissionResult, UNSUPPORTED_GPU_MESSAGE, VideoCodec, probe_hardware_encoder_admission,
    probe_hardware_encoder_admission_for_device,
};
use crate::capture::{CaptureStep, DxgiDuplicator};
use crate::encoder::HardwareVideoEncoder;
use crate::muxer::export_segments_to_mp4;
use crate::ring_buffer::{
    DualModeRingBuffer, resolve_effective_buffer_mode, sweep_orphan_disk_segments,
};
use crate::toast::{
    DcToastAction, should_show_dc_toast, show_dc_power_toast, today_local_date_string,
};
use crate::{
    BufferMode, HdrMode, ReplayConfig, ReplayMonitorTarget, resolve_effective_bitrate_mbps,
    resolve_replay_tmp_dir,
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
        if self.avrt_handle != 0 {
            if let Some(ref lib) = self._avrt {
                type RevertFn = unsafe extern "system" fn(isize) -> i32;
                if let Ok(func) =
                    unsafe { lib.get::<RevertFn>(b"AvRevertMmThreadCharacteristics\0") }
                {
                    unsafe {
                        let _ = func(self.avrt_handle);
                    }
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
        /// True when restarted silently due to live config change (skip "Started" toast popup).
        silent: bool,
    },
    Stopped,
    Saved(PathBuf),
    /// Non-fatal export error (Replay capture session remains running).
    SaveError(String),
    Error(String),
    DcSuppressedToday(String),
}

#[derive(Clone)]
struct ActiveStreamMeta {
    codec: VideoCodec,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_mbps: u32,
    is_10bit_hdr: bool,
    sequence_header: Option<Vec<u8>>,
}

pub struct ReplayController {
    active: Arc<AtomicBool>,
    exporting: Arc<AtomicBool>,
    force_kf_on_next: Arc<AtomicBool>,
    session_gen: Arc<AtomicU64>,
    ring: Arc<Mutex<Option<DualModeRingBuffer>>>,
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
        // Cold-start sweep of orphan segments from abnormal shutdown
        sweep_orphan_disk_segments(&tmp_dir);

        Self {
            active: Arc::new(AtomicBool::new(false)),
            exporting: Arc::new(AtomicBool::new(false)),
            force_kf_on_next: Arc::new(AtomicBool::new(false)),
            session_gen: Arc::new(AtomicU64::new(0)),
            ring: Arc::new(Mutex::new(None)),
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

    /// Returns the GDI device name (e.g. `\\.\DISPLAY1`) of the display currently being captured.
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

    /// Seamlessly restarts an active Instant Replay session with updated recording parameters
    /// (FPS, resolution, bitrate, HDR, duration, mic, buffer mode, monitor) without emitting a
    /// spurious "stopped" or "started" popup.
    pub fn restart_with_config(&mut self, cfg: ReplayConfig, preserve_device: bool) {
        if !self.is_active() {
            return;
        }
        let prev_device = if preserve_device {
            self.captured_device_name()
        } else {
            None
        };
        self.stop_silent();
        self.start_inner(cfg, true, prev_device);
    }

    /// Switches an active Instant Replay session to capture a specific display device
    /// (e.g. after the user confirms switching to a newly selected primary display).
    pub fn switch_to_device(&mut self, cfg: ReplayConfig, device_name: String) {
        if !self.is_active() {
            return;
        }
        self.stop_silent();
        self.start_inner(cfg, true, Some(device_name));
    }

    pub fn start(&mut self, cfg: ReplayConfig) {
        self.start_inner(cfg, false, None);
    }

    fn start_inner(
        &mut self,
        cfg: ReplayConfig,
        silent_start: bool,
        forced_device: Option<String>,
    ) {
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
        self.force_kf_on_next.store(false, Ordering::Release);

        let active_flag = self.active.clone();
        let force_kf = self.force_kf_on_next.clone();
        let session_gen = self.session_gen.clone();
        let ring_arc = self.ring.clone();
        let meta_arc = self.active_meta.clone();
        let captured_dev_arc = self.captured_device.clone();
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
                let admission = if let Some(ref dev) = forced_device {
                    probe_hardware_encoder_admission_for_device(dev)
                } else {
                    probe_hardware_encoder_admission(prefer_fg)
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
                        if is_current() {
                            active_flag.store(false, Ordering::Release);
                            *captured_dev_arc.lock() = None;
                        }
                        let msg = format!("{}: {}", adapter_name, reason);
                        notice_cb(ReplayNotice::Error(msg));
                        return;
                    }
                };
                let target_device_name = target.device_name.clone();

                if stop_flag.load(Ordering::Acquire) || !is_current() {
                    if is_current() {
                        active_flag.store(false, Ordering::Release);
                    }
                    if !stopped_emitted.swap(true, Ordering::AcqRel) {
                        notice_cb(ReplayNotice::Stopped);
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

                *meta_arc.lock() = Some(ActiveStreamMeta {
                    codec: chosen_codec,
                    width: duplicator.out_width,
                    height: duplicator.out_height,
                    fps: cfg.fps,
                    bitrate_mbps: eff_bitrate,
                    is_10bit_hdr: chosen_10bit,
                    sequence_header: encoder.sequence_header(),
                });
                *captured_dev_arc.lock() = if target_device_name.is_empty() {
                    None
                } else {
                    Some(target_device_name)
                };

                let ring_audio = ring_arc.clone();
                let mut audio = WasapiAudioCapturer::start(cfg.capture_mic, move |chunk| {
                    if let Some(ref mut r) = *ring_audio.lock() {
                        r.push_audio(chunk);
                    }
                });

                notice_cb(ReplayNotice::Started {
                    backend: backend_label,
                    buffer_mode: eff_mode,
                    silent: silent_start,
                });

                let target_fps = cfg.fps.clamp(15, 120) as u64;
                let frame_interval_us = 1_000_000u64 / target_fps;
                // Wait up to half a frame slot when DXGI has no immediate frame yet (aligns
                // cleanly to 60Hz VBlank without adding latency on 120/144/165/240Hz displays).
                let active_wait_ms = ((frame_interval_us / 2) / 1_000).clamp(3, 8) as u32;
                // After ~0.5s of a completely static screen, drop into zero-GPU idle wait
                // with a lightweight 1fps cached-surface heartbeat.
                let static_idle_threshold = (target_fps / 2).max(15) as u32;

                let keyframe_interval_us = (cfg.disk_segment_secs.clamp(2, 5) as u64) * 1_000_000;
                let mut cadence_origin_us = qpc_now_us();
                let mut cadence_frame_idx: u64 = 0;
                let mut last_encoded_qpc: u64 = 0;
                let mut last_keyframe_qpc: u64 = 0;
                let mut seq_header_captured = encoder.sequence_header().is_some();
                let mut idle_slots: u32 = 0;
                // Counts consecutive real desktop/cursor updates so 1Hz clocks or blinking text
                // carets on an otherwise static desktop return immediately to zero-GPU idle
                // instead of encoding 30 duplicate CFR frames per second.
                let mut consecutive_active_frames: u32 = 0;
                let mut in_static_idle = false;

                let push_packets =
                    |ring_arc: &Arc<Mutex<Option<DualModeRingBuffer>>>,
                     meta_arc: &Arc<Mutex<Option<ActiveStreamMeta>>>,
                     encoder: &HardwareVideoEncoder,
                     seq_header_captured: &mut bool,
                     last_keyframe_qpc: &mut u64,
                     pkts: Vec<crate::encoder::EncodedVideoPacket>| {
                        if pkts.is_empty() {
                            return;
                        }
                        if !*seq_header_captured && let Some(hdr) = encoder.sequence_header() {
                            if let Some(ref mut m) = *meta_arc.lock() {
                                m.sequence_header = Some(hdr);
                            }
                            *seq_header_captured = true;
                        }
                        if let Some(ref mut r) = *ring_arc.lock() {
                            for pkt in pkts {
                                if pkt.is_keyframe {
                                    *last_keyframe_qpc = (*last_keyframe_qpc).max(pkt.qpc_us);
                                }
                                r.push_video(pkt);
                            }
                        }
                    };

                let rebuild_on_reconnect =
                    |duplicator: &DxgiDuplicator,
                     encoder: &mut HardwareVideoEncoder,
                     eff_bitrate: &mut u32,
                     seq_header_captured: &mut bool,
                     last_keyframe_qpc: &mut u64| {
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
                            return;
                        }
                        *eff_bitrate = next_br;
                        if let Ok(new_enc) = HardwareVideoEncoder::new(
                            &duplicator.device,
                            vendor,
                            chosen_codec,
                            duplicator.out_width,
                            duplicator.out_height,
                            cfg.fps,
                            next_br,
                            is_10bit,
                        ) {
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
                                sequence_header: hdr,
                            });
                            if let Some(ref mut r) = *ring_arc.lock() {
                                r.clear_all();
                            }
                        }
                    };

                let pace_timer = PaceTimer::new();
                while !stop_flag.load(Ordering::Acquire) {
                    if in_static_idle {
                        // Drain any trailing async packets before sleeping.
                        let trailing = encoder.drain_ready_packets(
                            last_encoded_qpc.max(qpc_now_us()),
                            frame_interval_us,
                        );
                        push_packets(
                            &ring_arc,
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
                                if let Ok(pkts) =
                                    encoder.encode_texture(&texture, now, frame_interval_us)
                                {
                                    push_packets(
                                        &ring_arc,
                                        &meta_arc,
                                        &encoder,
                                        &mut seq_header_captured,
                                        &mut last_keyframe_qpc,
                                        pkts,
                                    );
                                }
                            }
                            Ok(CaptureStep::StaticIdle) => {
                                let now = qpc_now_us();
                                // Ultra-low-power static keepalive: 2s on AC, 4s on battery DC,
                                // with periodic forced IDR keyframes so ring segments stay crisp
                                // while cutting idle GPU video-engine wakeups 2x-4x.
                                let keepalive_us = if alcor_core::qos::is_on_ac_power() {
                                    2_000_000u64
                                } else {
                                    4_000_000u64
                                };
                                let forced_cut_kf = force_kf.load(Ordering::Acquire);
                                if forced_cut_kf
                                    || now.saturating_sub(last_encoded_qpc) >= keepalive_us
                                {
                                    if let Some(cached) = duplicator.last_surface() {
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
                                        if let Ok(pkts) = encoder.encode_texture(&cached, now, dur)
                                        {
                                            push_packets(
                                                &ring_arc,
                                                &meta_arc,
                                                &encoder,
                                                &mut seq_header_captured,
                                                &mut last_keyframe_qpc,
                                                pkts,
                                            );
                                        }
                                    }
                                }
                            }
                            Ok(CaptureStep::Reconnected) => {
                                in_static_idle = false;
                                idle_slots = 0;
                                consecutive_active_frames = 0;
                                cadence_origin_us = qpc_now_us();
                                cadence_frame_idx = 0;
                                rebuild_on_reconnect(
                                    &duplicator,
                                    &mut encoder,
                                    &mut eff_bitrate,
                                    &mut seq_header_captured,
                                    &mut last_keyframe_qpc,
                                );
                            }
                            Err(e) => {
                                log::warn!("Replay capture error: {e}");
                                std::thread::sleep(std::time::Duration::from_millis(100));
                            }
                        }
                        continue;
                    }

                    // Active motion / gaming mode: phase-locked exact rational CFR pacing.
                    let mut target_slot_us =
                        cadence_origin_us + (cadence_frame_idx * 1_000_000) / target_fps;
                    let now = qpc_now_us();
                    if now + 450 < target_slot_us {
                        pace_timer.sleep_us(target_slot_us - now);
                        if stop_flag.load(Ordering::Acquire) {
                            break;
                        }
                    } else if now > target_slot_us.saturating_add(frame_interval_us * 2) {
                        // Recover cleanly after an OS stall or UAC switch without burst-catching up.
                        cadence_origin_us = now;
                        cadence_frame_idx = 0;
                        target_slot_us = now;
                    }

                    // Step 1: non-blocking grab of the freshest DXGI desktop frame already presented
                    // (ideal for 120/144/165/240Hz displays: DXGI coalesces intermediate frames for free).
                    let mut step = duplicator.acquire_next_frame(0);
                    let mut waited_for_vblank = false;
                    if matches!(step, Ok(CaptureStep::StaticIdle)) {
                        // Step 2: if no frame arrived yet (e.g. 60Hz VBlank is 1–4ms ahead),
                        // wait up to half a frame slot for DWM to flip.
                        waited_for_vblank = true;
                        step = duplicator.acquire_next_frame(active_wait_ms);
                    }

                    match step {
                        Ok(CaptureStep::Frame { texture, .. }) => {
                            let arrived = qpc_now_us();
                            if waited_for_vblank && arrived > target_slot_us {
                                // Soft VSync phase lock: nudge cadence gently toward DWM VBlank
                                // so subsequent slots wake right after VBlank instead of waiting.
                                let nudge =
                                    ((arrived - target_slot_us) / 2).min(frame_interval_us / 2);
                                cadence_origin_us = cadence_origin_us.saturating_add(nudge);
                            }
                            // Snap tiny timer jitter (<=2.5ms) onto the exact rational slot
                            // so MP4 frame intervals remain rock-steady without A/V drift.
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
                            if let Ok(pkts) = encoder.encode_texture(&texture, frame_qpc, dur) {
                                push_packets(
                                    &ring_arc,
                                    &meta_arc,
                                    &encoder,
                                    &mut seq_header_captured,
                                    &mut last_keyframe_qpc,
                                    pkts,
                                );
                            }
                        }
                        Ok(CaptureStep::StaticIdle) => {
                            idle_slots = idle_slots.saturating_add(1);
                            cadence_frame_idx = cadence_frame_idx.saturating_add(1);
                            // Isolated 1-2 frame updates (blinking caret / 1Hz clock) drop straight
                            // back to zero-GPU static idle after 2 quiet slots with ZERO CFR
                            // duplicate encodes (30x lower idle NVENC power).
                            let sustained_motion = consecutive_active_frames >= 3;
                            if (!sustained_motion && idle_slots >= 2)
                                || idle_slots >= static_idle_threshold
                            {
                                in_static_idle = true;
                                consecutive_active_frames = 0;
                            } else if sustained_motion
                                && let Some(cached) = duplicator.last_surface()
                            {
                                // Keep active-motion streams strictly CFR during momentary game
                                // FPS dips by repeating the cached NV12 surface at the exact slot
                                // timestamp (zero VP Blt cost; HW encoder emits a tiny ~300B P-skip).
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
                            rebuild_on_reconnect(
                                &duplicator,
                                &mut encoder,
                                &mut eff_bitrate,
                                &mut seq_header_captured,
                                &mut last_keyframe_qpc,
                            );
                        }
                        Err(e) => {
                            log::warn!("Replay capture error: {e}");
                            std::thread::sleep(std::time::Duration::from_millis(100));
                        }
                    }
                }

                // Drain any final async packets before teardown.
                let final_pkts = encoder
                    .drain_ready_packets(last_encoded_qpc.max(qpc_now_us()), frame_interval_us);
                push_packets(
                    &ring_arc,
                    &meta_arc,
                    &encoder,
                    &mut seq_header_captured,
                    &mut last_keyframe_qpc,
                    final_pkts,
                );

                audio.stop();
                drop(encoder);
                drop(duplicator);
                // Only clear shared state if no newer session has replaced us!
                if is_current() {
                    active_flag.store(false, Ordering::Release);
                    *meta_arc.lock() = None;
                    *captured_dev_arc.lock() = None;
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
        *self.captured_device.lock() = None;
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
        *self.captured_device.lock() = None;
        *self.active_meta.lock() = None;
        *self.ring.lock() = None;
    }

    pub fn save_replay(&self, export_dir: &str) {
        self.save_replay_with_archive(export_dir, false);
    }

    pub fn save_replay_with_archive(&self, export_dir: &str, organize_by_app: bool) {
        if !self.is_active() {
            (self.on_notice)(ReplayNotice::SaveError("即时回放未开启".to_string()));
            return;
        }
        // Prevent rapid double-press from spawning overlapping muxers onto the same file.
        if self.exporting.swap(true, Ordering::AcqRel) {
            return;
        }

        let Some(meta) = self.active_meta.lock().clone() else {
            self.exporting.store(false, Ordering::Release);
            return;
        };
        let sources = {
            let mut guard = self.ring.lock();
            let Some(ref mut r) = *guard else {
                self.exporting.store(false, Ordering::Release);
                return;
            };
            let taken = r.take_sources_for_export();
            if !taken.is_empty() {
                // Force an immediate IDR keyframe for the next post-cut-point frame so
                // subsequent saves start cleanly right after this cut point.
                self.force_kf_on_next.store(true, Ordering::Release);
            }
            taken
        };
        if sources.is_empty() {
            self.exporting.store(false, Ordering::Release);
            (self.on_notice)(ReplayNotice::SaveError("暂无新的回放画面".to_string()));
            return;
        }

        let base_dir = crate::resolve_replay_export_dir(export_dir);
        let out_dir =
            alcor_app::settings::resolve_app_archive_dir(&base_dir, organize_by_app, None);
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
                alcor_core::qos::apply_background_eco_qos();
                let segments: Vec<_> = sources
                    .into_iter()
                    .filter_map(crate::ring_buffer::ExportSource::materialize)
                    .collect();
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
