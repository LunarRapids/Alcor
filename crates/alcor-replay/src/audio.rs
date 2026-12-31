use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE, ENDPOINT_HARDWARE_SUPPORT_VOLUME,
    IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{GUID, HSTRING};

/// `PKEY_Device_FriendlyName` `{a45c254e-df1c-4efd-8020-67d146a850e0}`, pid `14`.
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// Canonical audio stream format fed to Media Foundation AAC encoder (guaranteed supported
/// on every Windows 10/11 PC regardless of 5.1/7.1 spatial sound or 96/192 kHz DACs).
pub const TARGET_SAMPLE_RATE: u32 = 48_000;
pub const TARGET_CHANNELS: u16 = 2;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// Live lock-free audio parameters updated in real time from UI sliders and hotkeys
/// without restarting active recording or instant replay sessions.
static LIVE_SYS_VOL_PCT: AtomicU32 = AtomicU32::new(100);
static LIVE_MIC_GAIN_PCT: AtomicU32 = AtomicU32::new(100);
static LIVE_NOISE_GATE_ON: AtomicBool = AtomicBool::new(false);
static LIVE_NOISE_GATE_PCT: AtomicU32 = AtomicU32::new(35);
static LIVE_DUCKING_ON: AtomicBool = AtomicBool::new(false);
static LIVE_DUCKING_TARGET_PCT: AtomicU32 = AtomicU32::new(30);
static LIVE_MIC_MUTED: AtomicBool = AtomicBool::new(false);

pub fn set_live_audio_params(
    sys_vol_pct: u16,
    mic_gain_pct: u16,
    noise_gate_on: bool,
    noise_gate_pct: u8,
    ducking_on: bool,
    ducking_target_pct: u8,
) {
    LIVE_SYS_VOL_PCT.store(u32::from(sys_vol_pct.min(150)), Ordering::Relaxed);
    LIVE_MIC_GAIN_PCT.store(u32::from(mic_gain_pct.min(200)), Ordering::Relaxed);
    LIVE_NOISE_GATE_ON.store(noise_gate_on, Ordering::Relaxed);
    LIVE_NOISE_GATE_PCT.store(u32::from(noise_gate_pct.clamp(10, 80)), Ordering::Relaxed);
    LIVE_DUCKING_ON.store(ducking_on, Ordering::Relaxed);
    LIVE_DUCKING_TARGET_PCT.store(u32::from(ducking_target_pct.clamp(10, 80)), Ordering::Relaxed);
}

pub(crate) fn live_system_volume_pct() -> u16 {
    LIVE_SYS_VOL_PCT.load(Ordering::Relaxed).min(150) as u16
}

pub fn is_mic_record_muted() -> bool {
    LIVE_MIC_MUTED.load(Ordering::Acquire)
}

pub fn set_mic_record_muted(muted: bool) {
    LIVE_MIC_MUTED.store(muted, Ordering::Release);
}

pub fn toggle_mic_record_muted() -> bool {
    let prev = LIVE_MIC_MUTED.fetch_xor(true, Ordering::AcqRel);
    !prev
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioEndpointInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone)]
pub struct AudioCaptureConfig {
    pub capture_system: bool,
    pub system_device_id: String,
    pub capture_mic: bool,
    pub mic_device_id: String,
    pub dual_audio_tracks: bool,
}

/// Lists active Windows audio render (output) endpoints on demand (zero background polling).
pub fn list_render_devices() -> Vec<AudioEndpointInfo> {
    list_audio_endpoints(true)
}

/// Lists active Windows audio capture (microphone) endpoints on demand (zero background polling).
pub fn list_capture_devices() -> Vec<AudioEndpointInfo> {
    list_audio_endpoints(false)
}

fn list_audio_endpoints(is_render: bool) -> Vec<AudioEndpointInfo> {
    let _com = ComGuard::init_mta();
    let mut out = Vec::new();
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };
        let default_id = if is_render {
            query_default_render_id(&enumerator)
        } else {
            query_default_mic_id(&enumerator)
        };
        let flow = if is_render { eRender } else { eCapture };
        let Ok(coll) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return out;
        };
        let count = coll.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = coll.Item(i) else { continue };
            let Some(id) = get_device_id(&dev) else { continue };
            let name = get_device_friendly_name(&dev).unwrap_or_else(|| id.clone());
            let is_default = default_id
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case(&id));
            out.push(AudioEndpointInfo {
                id,
                name,
                is_default,
            });
        }
    }
    out.sort_by(|a, b| b.is_default.cmp(&a.is_default).then_with(|| a.name.cmp(&b.name)));
    out
}

unsafe fn get_device_friendly_name(dev: &IMMDevice) -> Option<String> {
    let store = unsafe { dev.OpenPropertyStore(STGM_READ) }.ok()?;
    let prop = unsafe { store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) }.ok()?;
    let pwstr = unsafe { PropVariantToStringAlloc(&prop) }.ok()?;
    let name = unsafe { pwstr.to_string().ok() };
    unsafe { CoTaskMemFree(Some(pwstr.0 as *const _)) };
    name.filter(|s| !s.trim().is_empty())
}

#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub qpc_us: u64,
    pub sample_rate: u32,
    pub channels: u16,
    /// Track index: `0` = primary/mixed/system track, `1` = independent microphone track (dual-track MP4).
    pub track: u8,
    /// Interleaved float32 stereo 48kHz PCM samples (empty when `silent_frames > 0`)
    pub pcm_f32: Vec<f32>,
    /// Non-zero when this chunk represents pure silence without allocating a zero-filled Vec
    pub silent_frames: u32,
}

pub fn qpc_now_us() -> u64 {
    unsafe {
        let mut freq = 0i64;
        let mut counter = 0i64;
        let _ = QueryPerformanceFrequency(&mut freq);
        let _ = QueryPerformanceCounter(&mut counter);
        if freq <= 0 {
            return 0;
        }
        ((counter as u128 * 1_000_000) / freq as u128) as u64
    }
}

pub struct WasapiAudioCapturer {
    stop_flag: Arc<AtomicBool>,
    stop_event_raw: isize,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl WasapiAudioCapturer {
    pub fn start<F>(cfg: AudioCaptureConfig, on_chunk: F) -> Self
    where
        F: Fn(AudioChunk) + Send + Sync + 'static,
    {
        if !cfg.capture_system && !cfg.capture_mic {
            return Self {
                stop_flag: Arc::new(AtomicBool::new(true)),
                stop_event_raw: 0,
                handle: None,
            };
        }
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = stop_flag.clone();
        let on_chunk = Arc::new(on_chunk);
        let stop_event_raw = unsafe {
            CreateEventW(None, true, false, None)
                .map(|h| h.0 as isize)
                .unwrap_or(0)
        };

        // Raise WASAPI capture thread priority slightly so heavy 3D game CPU loads
        // never starve audio wakeups or cause loopback ring buffer dropouts.
        let handle = std::thread::Builder::new()
            .name("alcor-wasapi".to_string())
            .spawn(move || {
                unsafe {
                    use windows::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
                    };
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                }
                if cfg.capture_system {
                    run_wasapi_supervisor(stop_clone, stop_event_raw, cfg, on_chunk);
                } else {
                    run_mic_only_supervisor(stop_clone, stop_event_raw, cfg.mic_device_id, on_chunk);
                }
            })
            .ok();

        Self {
            stop_flag,
            stop_event_raw,
            handle,
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if self.stop_event_raw != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(self.stop_event_raw as *mut _));
            }
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        if self.stop_event_raw != 0 {
            let raw = std::mem::replace(&mut self.stop_event_raw, 0);
            unsafe {
                let _ = CloseHandle(HANDLE(raw as *mut _));
            }
        }
    }
}

impl Drop for WasapiAudioCapturer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// RAII guard ensuring `CoUninitialize()` ALWAYS executes AFTER every COM interface
/// local variable in the function scope has been dropped (Rust LIFO drop order).
struct ComGuard(bool);

impl ComGuard {
    fn init_mta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

unsafe fn get_device_id(dev: &IMMDevice) -> Option<String> {
    let pwstr = unsafe { dev.GetId() }.ok()?;
    let id = unsafe { pwstr.to_string().ok() };
    unsafe { CoTaskMemFree(Some(pwstr.0 as *const _)) };
    id
}

unsafe fn query_default_render_device(
    enumerator: &IMMDeviceEnumerator,
) -> Option<(IMMDevice, String)> {
    // Games, browsers, and media players follow `eMultimedia`; fall back to `eConsole`.
    let dev = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
    }
    .ok()?;
    let id = unsafe { get_device_id(&dev) }.unwrap_or_default();
    Some((dev, id))
}

unsafe fn query_default_render_id(enumerator: &IMMDeviceEnumerator) -> Option<String> {
    unsafe { query_default_render_device(enumerator) }.map(|(_, id)| id)
}

unsafe fn query_render_device(
    enumerator: &IMMDeviceEnumerator,
    preferred_id: &str,
) -> Option<(IMMDevice, String, bool)> {
    let pref = preferred_id.trim();
    if !pref.is_empty() {
        let wide = HSTRING::from(pref);
        if let Ok(dev) = unsafe { enumerator.GetDevice(&wide) } {
            let id = unsafe { get_device_id(&dev) }.unwrap_or_else(|| pref.to_string());
            return Some((dev, id, true));
        }
    }
    let (dev, id) = unsafe { query_default_render_device(enumerator) }?;
    Some((dev, id, false))
}

unsafe fn query_default_mic_device(
    enumerator: &IMMDeviceEnumerator,
) -> Option<(IMMDevice, String)> {
    // Prefer `eConsole` before `eCommunications` so Bluetooth headsets are not forced
    // into low-bitrate HFP hands-free telephony mode when recording starts.
    let dev = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications))
    }
    .ok()?;
    let id = unsafe { get_device_id(&dev) }.unwrap_or_default();
    Some((dev, id))
}

unsafe fn query_default_mic_id(enumerator: &IMMDeviceEnumerator) -> Option<String> {
    unsafe { query_default_mic_device(enumerator) }.map(|(_, id)| id)
}

unsafe fn query_mic_device(
    enumerator: &IMMDeviceEnumerator,
    preferred_id: &str,
) -> Option<(IMMDevice, String, bool)> {
    let pref = preferred_id.trim();
    if !pref.is_empty() {
        let wide = HSTRING::from(pref);
        if let Ok(dev) = unsafe { enumerator.GetDevice(&wide) } {
            let id = unsafe { get_device_id(&dev) }.unwrap_or_else(|| pref.to_string());
            return Some((dev, id, true));
        }
    }
    let (dev, id) = unsafe { query_default_mic_device(enumerator) }?;
    Some((dev, id, false))
}

/// Lightweight stateful zero-allocation DSP processor for microphone noise gate,
/// live gain/mute, and smooth system-audio voice ducking.
struct AudioDspState {
    gate_gain: f32,
    gate_hold_frames: u32,
    duck_gain: f32,
    duck_hold_frames: u32,
    voice_env: f32,
}

impl Default for AudioDspState {
    fn default() -> Self {
        Self {
            gate_gain: 0.0,
            gate_hold_frames: 0,
            duck_gain: 1.0,
            duck_hold_frames: 0,
            voice_env: 0.0,
        }
    }
}

impl AudioDspState {
    /// Processes a stereo 48 kHz microphone buffer in-place with mute, noise gate, and gain.
    /// Returns `true` if any audible non-zero sample remains.
    fn process_mic_stereo(
        &mut self,
        mic: &mut [f32],
        muted: bool,
        gain: f32,
        gate_on: bool,
        gate_pct: u8,
    ) -> bool {
        if muted || gain <= 1e-4 || mic.is_empty() {
            for s in mic.iter_mut() {
                *s = 0.0;
            }
            self.voice_env *= 0.85;
            self.gate_hold_frames = 0;
            return false;
        }
        // Map 10..80% smoothly onto an RMS/peak envelope threshold (~0.002 .. 0.055)
        let norm = (f32::from(gate_pct.clamp(10, 80)) - 10.0) / 70.0;
        let open_thresh = 0.002 + norm * norm * 0.052;
        let close_thresh = open_thresh * 0.65;
        let hold_limit = (TARGET_SAMPLE_RATE as u32 * 140) / 1000;
        let attack_step = 1.0 / ((TARGET_SAMPLE_RATE as f32) * 0.006);
        let release_step = 1.0 / ((TARGET_SAMPLE_RATE as f32) * 0.14);

        let mut any_audible = false;
        for frame in mic.chunks_exact_mut(2) {
            let amp = frame[0].abs().max(frame[1].abs());
            if amp > self.voice_env {
                self.voice_env += (amp - self.voice_env) * 0.12;
            } else {
                self.voice_env += (amp - self.voice_env) * 0.0025;
            }

            let g = if gate_on {
                if self.voice_env >= open_thresh {
                    self.gate_hold_frames = hold_limit;
                    self.gate_gain = (self.gate_gain + attack_step).min(1.0);
                } else if self.gate_hold_frames > 0 && self.voice_env >= close_thresh {
                    self.gate_hold_frames -= 1;
                    self.gate_gain = (self.gate_gain + attack_step).min(1.0);
                } else if self.gate_hold_frames > 0 {
                    self.gate_hold_frames -= 1;
                } else {
                    self.gate_gain = (self.gate_gain - release_step).max(0.0);
                }
                self.gate_gain
            } else {
                self.gate_gain = 1.0;
                1.0
            };

            let l = soft_limit(frame[0] * g * gain);
            let r = soft_limit(frame[1] * g * gain);
            frame[0] = l;
            frame[1] = r;
            if l.abs() > 1e-5 || r.abs() > 1e-5 {
                any_audible = true;
            }
        }
        any_audible
    }

    /// Mixes system audio (`dst`) with already-processed mic samples (`mic`), applying
    /// system volume scaling, optional smooth voice ducking, and soft limiting.
    fn mix_into_system(
        &mut self,
        dst: &mut [f32],
        mic: &[f32],
        sys_vol: f32,
        duck_on: bool,
        duck_target_pct: u8,
    ) {
        let target = (f32::from(duck_target_pct.clamp(10, 80)) / 100.0).clamp(0.10, 0.80);
        let duck_hold_limit = (TARGET_SAMPLE_RATE as u32 * 260) / 1000;
        let duck_attack = 1.0 / ((TARGET_SAMPLE_RATE as f32) * 0.045);
        let duck_release = 1.0 / ((TARGET_SAMPLE_RATE as f32) * 0.40);
        let voice_thresh = 0.014f32;

        let frames = dst.len() / 2;
        for f in 0..frames {
            let idx = f * 2;
            let ml = mic.get(idx).copied().unwrap_or(0.0);
            let mr = mic.get(idx + 1).copied().unwrap_or(0.0);

            let d_gain = if duck_on {
                let m_amp = ml.abs().max(mr.abs());
                if m_amp >= voice_thresh {
                    self.duck_hold_frames = duck_hold_limit;
                    self.duck_gain = (self.duck_gain - duck_attack).max(target);
                } else if self.duck_hold_frames > 0 {
                    self.duck_hold_frames -= 1;
                } else {
                    self.duck_gain = (self.duck_gain + duck_release).min(1.0);
                }
                self.duck_gain
            } else {
                self.duck_gain = 1.0;
                1.0
            };

            let s_scale = sys_vol * d_gain;
            dst[idx] = soft_limit(dst[idx] * s_scale + ml);
            dst[idx + 1] = soft_limit(dst[idx + 1] * s_scale + mr);
        }
    }
}

fn pull_processed_mic(
    samples_needed: usize,
    mic_ring: &Arc<Mutex<Vec<f32>>>,
    dsp: &mut AudioDspState,
    scratch: &mut Vec<f32>,
) -> bool {
    let muted = LIVE_MIC_MUTED.load(Ordering::Relaxed);
    let gain = (LIVE_MIC_GAIN_PCT.load(Ordering::Relaxed) as f32) / 100.0;
    let gate_on = LIVE_NOISE_GATE_ON.load(Ordering::Relaxed);
    let gate_pct = LIVE_NOISE_GATE_PCT.load(Ordering::Relaxed) as u8;

    scratch.clear();
    let has_raw = {
        let mut guard = mic_ring.lock();
        let take = samples_needed.min(guard.len());
        if muted || gain <= 1e-4 {
            if take > 0 {
                guard.drain(0..take);
            }
            false
        } else if take > 0 {
            scratch.resize(samples_needed, 0.0);
            scratch[..take].copy_from_slice(&guard[..take]);
            guard.drain(0..take);
            true
        } else {
            false
        }
    };
    if !has_raw {
        dsp.process_mic_stereo(&mut [], true, 0.0, false, 35);
        return false;
    }
    dsp.process_mic_stereo(scratch, false, gain, gate_on, gate_pct)
}

/// Supervises WASAPI loopback so switching headphones/speakers/Bluetooth/HDMI mid-session
/// reconnects within milliseconds and keeps a continuous 48kHz stereo timeline with zero audio loss.
fn run_wasapi_supervisor(
    stop: Arc<AtomicBool>,
    stop_event_raw: isize,
    cfg: AudioCaptureConfig,
    on_chunk: Arc<dyn Fn(AudioChunk) + Send + Sync>,
) {
    let _com = ComGuard::init_mta();
    let mic_ring: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let mic_stop = stop.clone();
    let mic_dev_id = cfg.mic_device_id.clone();
    let mic_handle = if cfg.capture_mic {
        let mic_ring_c = mic_ring.clone();
        std::thread::Builder::new()
            .name("alcor-mic".to_string())
            .spawn(move || {
                run_mic_capture(mic_stop, stop_event_raw, mic_dev_id, mic_ring_c);
            })
            .ok()
    } else {
        None
    };

    let mut last_audio_qpc_us = qpc_now_us();
    let mut dsp = AudioDspState::default();
    let mut mic_scratch = Vec::with_capacity(4096);
    let stop_handle = HANDLE(stop_event_raw as *mut _);

    while !stop.load(Ordering::Acquire) {
        let switched_cleanly = run_wasapi_session(
            &stop,
            stop_event_raw,
            &cfg,
            &mic_ring,
            &mut dsp,
            &mut mic_scratch,
            &on_chunk,
            &mut last_audio_qpc_us,
        );
        if stop.load(Ordering::Acquire) {
            break;
        }
        // Keep the audio timeline continuously bridged even while a new USB/Bluetooth
        // endpoint finishes initializing so export never sees an unbridged discontinuity,
        // leaving a 40ms cushion so the new device's first real packet lands without overlap.
        let now_qpc = qpc_now_us();
        let bridge_to = now_qpc.saturating_sub(40_000);
        if bridge_to > last_audio_qpc_us.saturating_add(40_000) {
            emit_silence_gap(
                &mut last_audio_qpc_us,
                bridge_to,
                cfg.capture_mic,
                cfg.dual_audio_tracks,
                &mic_ring,
                &mut dsp,
                &mut mic_scratch,
                &on_chunk,
            );
        }
        // Fast handoff (20ms) on clean endpoint switch; short 150ms retry if device is settling.
        let backoff_ms = if switched_cleanly { 20 } else { 150 };
        if stop_event_raw != 0 {
            let res = unsafe { WaitForSingleObject(stop_handle, backoff_ms) };
            if res == WAIT_OBJECT_0 {
                break;
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(backoff_ms as u64));
        }
    }

    if let Some(h) = mic_handle {
        let _ = h.join();
    }
}

/// Emits 48 kHz stereo audio solely from the microphone when system audio is disabled.
fn run_mic_only_supervisor(
    stop: Arc<AtomicBool>,
    stop_event_raw: isize,
    mic_device_id: String,
    on_chunk: Arc<dyn Fn(AudioChunk) + Send + Sync>,
) {
    let _com = ComGuard::init_mta();
    let mic_ring: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let mic_stop = stop.clone();
    let mic_ring_c = mic_ring.clone();
    let mic_handle = std::thread::Builder::new()
        .name("alcor-mic".to_string())
        .spawn(move || {
            run_mic_capture(mic_stop, stop_event_raw, mic_device_id, mic_ring_c);
        })
        .ok();

    let stop_handle = HANDLE(stop_event_raw as *mut _);
    let mut cursor_qpc = qpc_now_us();
    let mut dsp = AudioDspState::default();
    let mut mic_scratch = Vec::with_capacity(4096);
    while !stop.load(Ordering::Acquire) {
        let dormant = alcor_core::qos::is_session_locked() || !alcor_core::qos::is_display_on();
        let wait_ms = if dormant { 200 } else { 20 };
        if stop_event_raw != 0 {
            if unsafe { WaitForSingleObject(stop_handle, wait_ms) } == WAIT_OBJECT_0 {
                break;
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms as u64));
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        let now = qpc_now_us();
        if alcor_core::qos::is_session_locked() || !alcor_core::qos::is_display_on() {
            cursor_qpc = now;
            mic_ring.lock().clear();
            continue;
        }
        let elapsed_us = now.saturating_sub(cursor_qpc);
        if elapsed_us > 2_000_000 {
            // Resync cleanly after sleep/lock/stall without huge PCM allocations.
            cursor_qpc = now;
            mic_ring.lock().clear();
            continue;
        }
        let step_us = elapsed_us.min(500_000);
        let frames = ((step_us as u128 * TARGET_SAMPLE_RATE as u128) / 1_000_000) as usize;
        if frames < 240 {
            continue;
        }
        let samples_needed = frames * TARGET_CHANNELS as usize;
        let audible = pull_processed_mic(samples_needed, &mic_ring, &mut dsp, &mut mic_scratch);
        if audible {
            on_chunk(AudioChunk {
                qpc_us: cursor_qpc,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: TARGET_CHANNELS,
                track: 0,
                pcm_f32: mic_scratch.clone(),
                silent_frames: 0,
            });
        } else {
            on_chunk(AudioChunk {
                qpc_us: cursor_qpc,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: TARGET_CHANNELS,
                track: 0,
                pcm_f32: Vec::new(),
                silent_frames: frames as u32,
            });
        }
        let actual_us = ((frames as u64) * 1_000_000) / (TARGET_SAMPLE_RATE as u64);
        cursor_qpc = cursor_qpc.saturating_add(actual_us.max(1));
    }

    if let Some(h) = mic_handle {
        let _ = h.join();
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_silence_gap(
    from_qpc_us: &mut u64,
    to_qpc_us: u64,
    capture_mic: bool,
    dual_tracks: bool,
    mic_ring: &Arc<Mutex<Vec<f32>>>,
    dsp: &mut AudioDspState,
    mic_scratch: &mut Vec<f32>,
    on_chunk: &Arc<dyn Fn(AudioChunk) + Send + Sync>,
) {
    let mut gap_us = to_qpc_us.saturating_sub(*from_qpc_us);
    // Cap synthetic silence bridging to <= 5s (long sleep/lock pauses resync cleanly
    // instead of flooding the ring buffer with hours of silence chunks).
    if gap_us > 5_000_000 {
        *from_qpc_us = to_qpc_us.saturating_sub(5_000_000);
        gap_us = 5_000_000;
    }
    while gap_us >= 10_000 {
        let step_us = gap_us.min(500_000);
        let frames = (((step_us as u128 * TARGET_SAMPLE_RATE as u128) / 1_000_000) as u64)
            .min(TARGET_SAMPLE_RATE as u64) as u32;
        if frames == 0 {
            break;
        }
        let samples_needed = frames as usize * TARGET_CHANNELS as usize;
        if capture_mic && dual_tracks {
            on_chunk(AudioChunk {
                qpc_us: *from_qpc_us,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: TARGET_CHANNELS,
                track: 0,
                pcm_f32: Vec::new(),
                silent_frames: frames,
            });
            let audible = pull_processed_mic(samples_needed, mic_ring, dsp, mic_scratch);
            if audible {
                on_chunk(AudioChunk {
                    qpc_us: *from_qpc_us,
                    sample_rate: TARGET_SAMPLE_RATE,
                    channels: TARGET_CHANNELS,
                    track: 1,
                    pcm_f32: mic_scratch.clone(),
                    silent_frames: 0,
                });
            } else {
                on_chunk(AudioChunk {
                    qpc_us: *from_qpc_us,
                    sample_rate: TARGET_SAMPLE_RATE,
                    channels: TARGET_CHANNELS,
                    track: 1,
                    pcm_f32: Vec::new(),
                    silent_frames: frames,
                });
            }
        } else if capture_mic {
            let audible = pull_processed_mic(samples_needed, mic_ring, dsp, mic_scratch);
            if audible {
                on_chunk(AudioChunk {
                    qpc_us: *from_qpc_us,
                    sample_rate: TARGET_SAMPLE_RATE,
                    channels: TARGET_CHANNELS,
                    track: 0,
                    pcm_f32: mic_scratch.clone(),
                    silent_frames: 0,
                });
            } else {
                on_chunk(AudioChunk {
                    qpc_us: *from_qpc_us,
                    sample_rate: TARGET_SAMPLE_RATE,
                    channels: TARGET_CHANNELS,
                    track: 0,
                    pcm_f32: Vec::new(),
                    silent_frames: frames,
                });
            }
        } else {
            on_chunk(AudioChunk {
                qpc_us: *from_qpc_us,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: TARGET_CHANNELS,
                track: 0,
                pcm_f32: Vec::new(),
                silent_frames: frames,
            });
        }
        let actual_us = ((frames as u64) * 1_000_000) / (TARGET_SAMPLE_RATE as u64);
        *from_qpc_us = from_qpc_us.saturating_add(actual_us.max(1));
        gap_us = to_qpc_us.saturating_sub(*from_qpc_us);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_wasapi_session(
    stop: &Arc<AtomicBool>,
    stop_event_raw: isize,
    cfg: &AudioCaptureConfig,
    mic_ring: &Arc<Mutex<Vec<f32>>>,
    dsp: &mut AudioDspState,
    mic_scratch: &mut Vec<f32>,
    on_chunk: &Arc<dyn Fn(AudioChunk) + Send + Sync>,
    last_audio_qpc_us: &mut u64,
) -> bool {
    let capture_mic = cfg.capture_mic;
    let dual_tracks = cfg.capture_mic && cfg.dual_audio_tracks;
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };

        let Some((render_dev, active_dev_id, pinned_device)) =
            query_render_device(&enumerator, &cfg.system_device_id)
        else {
            return false;
        };

        let Ok(client) = render_dev.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
            return false;
        };

        // Detect software-attenuated WASAPI loopback endpoints (HDMI/DP/Bluetooth/USB/virtual
        // devices where Windows applies master volume slider attenuation BEFORE the loopback tap).
        let ep_vol = render_dev
            .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            .ok();
        let software_vol_endpoint = ep_vol
            .as_ref()
            .and_then(|v| v.QueryHardwareSupport().ok())
            .is_some_and(|mask| (mask & ENDPOINT_HARDWARE_SUPPORT_VOLUME) == 0);
        let mut loopback_gain = 1.0f32;
        let mut expected_atten = 1.0f32;
        let mut loopback_pre_volume = false;
        if software_vol_endpoint && let Some(ref v) = ep_vol {
            let (g, a) = compute_endpoint_compensation(v);
            loopback_gain = g;
            expected_atten = a;
        }

        let Ok(mix_ptr) = client.GetMixFormat() else {
            return false;
        };
        let fmt_info = parse_wave_format(mix_ptr);

        // Use pure polled shared-mode WASAPI loopback with a generous 200ms buffer:
        // Microsoft explicitly documents that LOOPBACK + EVENTCALLBACK fails to wake reliably
        // on many Bluetooth/USB/HDMI drivers and right after output device switches.
        if client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                2_000_000,
                0,
                mix_ptr,
                None,
            )
            .is_err()
        {
            CoTaskMemFree(Some(mix_ptr as *const _));
            return false;
        }
        CoTaskMemFree(Some(mix_ptr as *const _));

        let Ok(cap_client) = client.GetService::<IAudioCaptureClient>() else {
            return false;
        };

        if client.Start().is_err() {
            return false;
        }

        let stop_handle = HANDLE(stop_event_raw as *mut _);
        let mut last_dev_check_us = qpc_now_us();
        let mut quiet_polls: u32 = 0;
        let mut over_ceiling_streak: u8 = 0;

        while !stop.load(Ordering::Acquire) {
            // Adaptive poll against 200ms loopback ring buffer:
            // - Lock screen or display off: sleep 200ms and discard raw packets (zero PCM CPU churn).
            // - Active audio: 30ms AC / 40ms DC (5x-6.6x buffer headroom, zero drops).
            // - Silent desktop (>= 0.5s quiet): 70ms AC / 90ms DC (>2.2x headroom, cuts idle wakeups).
            let dormant =
                alcor_core::qos::is_session_locked() || !alcor_core::qos::is_display_on();
            let on_ac = alcor_core::qos::is_on_ac_power();
            let poll_ms: u32 = if dormant {
                200
            } else if quiet_polls >= 15 {
                if on_ac { 70 } else { 90 }
            } else if on_ac {
                30
            } else {
                40
            };
            if stop_event_raw != 0 {
                let res = WaitForSingleObject(stop_handle, poll_ms);
                if res == WAIT_OBJECT_0 {
                    break;
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(poll_ms as u64));
            }
            if stop.load(Ordering::Acquire) {
                break;
            }
            if alcor_core::qos::is_session_locked() || !alcor_core::qos::is_display_on() {
                // Drain queued packets cheaply without copying/resampling PCM so buffer never stalls,
                // and keep timeline cursor current so unlock never synthesizes an hours-long silence flood.
                *last_audio_qpc_us = qpc_now_us();
                while matches!(cap_client.GetNextPacketSize(), Ok(n) if n > 0) {
                    let mut p = std::ptr::null_mut();
                    let mut nf = 0u32;
                    let mut fl = 0u32;
                    if cap_client.GetBuffer(&mut p, &mut nf, &mut fl, None, None).is_ok() {
                        let _ = cap_client.ReleaseBuffer(nf);
                    } else {
                        break;
                    }
                }
                continue;
            }

            let now_qpc = qpc_now_us();
            let mut got_packet = false;
            let mut device_invalidated = false;

            loop {
                let pkt_frames = match cap_client.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => {
                        device_invalidated = true;
                        break;
                    }
                };
                let _ = pkt_frames;
                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                let mut qpc_pos_100ns = 0u64;
                if cap_client
                    .GetBuffer(
                        &mut data_ptr,
                        &mut num_frames,
                        &mut flags,
                        None,
                        Some(&mut qpc_pos_100ns),
                    )
                    .is_err()
                {
                    device_invalidated = true;
                    break;
                }

                got_packet = true;
                let is_silent =
                    (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null();

                // Extract raw PCM and normalize immediately to 48kHz stereo float32
                let sys_vol = (LIVE_SYS_VOL_PCT.load(Ordering::Relaxed) as f32) / 100.0;
                let sys_muted = sys_vol <= 1e-4;
                let duck_on = !dual_tracks && LIVE_DUCKING_ON.load(Ordering::Relaxed);
                let duck_target_pct = LIVE_DUCKING_TARGET_PCT.load(Ordering::Relaxed) as u8;

                let mut mic_track_pcm: Option<Result<Vec<f32>, u32>> = None;
                let pcm_stereo_48k = if is_silent || sys_muted {
                    let out_frames = ((num_frames as u64 * TARGET_SAMPLE_RATE as u64)
                        / fmt_info.sample_rate.max(1) as u64)
                        as u32;
                    let _ = cap_client.ReleaseBuffer(num_frames);
                    let samples_needed = out_frames as usize * TARGET_CHANNELS as usize;
                    if capture_mic && dual_tracks {
                        let audible =
                            pull_processed_mic(samples_needed, mic_ring, dsp, mic_scratch);
                        mic_track_pcm = Some(if audible {
                            Ok(mic_scratch.clone())
                        } else {
                            Err(out_frames)
                        });
                        Err(out_frames)
                    } else if capture_mic {
                        let audible =
                            pull_processed_mic(samples_needed, mic_ring, dsp, mic_scratch);
                        if audible {
                            Ok(mic_scratch.clone())
                        } else {
                            Err(out_frames)
                        }
                    } else {
                        Err(out_frames)
                    }
                } else if fmt_info.is_float
                    && fmt_info.bits_per_sample == 32
                    && fmt_info.channels == TARGET_CHANNELS
                    && fmt_info.sample_rate == TARGET_SAMPLE_RATE
                {
                    // Fast path (~95% of Windows PCs): native 48kHz stereo f32.
                    // Detect pure digital silence before allocating (some drivers emit all-zero
                    // floats without AUDCLNT_BUFFERFLAGS_SILENT), saving ~384 KB/s RAM & SSD I/O.
                    let total = (num_frames as usize) * (TARGET_CHANNELS as usize);
                    let src_slice = std::slice::from_raw_parts(data_ptr as *const f32, total);
                    let digital_silence = src_slice.iter().all(|&s| s.abs() < 1e-6);
                    if digital_silence {
                        let _ = cap_client.ReleaseBuffer(num_frames);
                        if capture_mic && dual_tracks {
                            let audible = pull_processed_mic(total, mic_ring, dsp, mic_scratch);
                            mic_track_pcm = Some(if audible {
                                Ok(mic_scratch.clone())
                            } else {
                                Err(num_frames)
                            });
                            Err(num_frames)
                        } else if capture_mic {
                            let audible = pull_processed_mic(total, mic_ring, dsp, mic_scratch);
                            if audible {
                                Ok(mic_scratch.clone())
                            } else {
                                Err(num_frames)
                            }
                        } else {
                            Err(num_frames)
                        }
                    } else {
                        let mut pcm = src_slice.to_vec();
                        let _ = cap_client.ReleaseBuffer(num_frames);
                        if software_vol_endpoint && !loopback_pre_volume && loopback_gain > 1.01 {
                            apply_loopback_gain_guarded(
                                &mut pcm,
                                loopback_gain,
                                expected_atten,
                                &mut loopback_pre_volume,
                                &mut over_ceiling_streak,
                            );
                        }
                        if capture_mic && dual_tracks {
                            scale_system_soft(&mut pcm, sys_vol);
                            let audible = pull_processed_mic(total, mic_ring, dsp, mic_scratch);
                            mic_track_pcm = Some(if audible {
                                Ok(mic_scratch.clone())
                            } else {
                                Err(num_frames)
                            });
                        } else if capture_mic {
                            let audible = pull_processed_mic(total, mic_ring, dsp, mic_scratch);
                            let mic_slice = if audible { mic_scratch.as_slice() } else { &[] };
                            dsp.mix_into_system(&mut pcm, mic_slice, sys_vol, duck_on, duck_target_pct);
                        } else if (sys_vol - 1.0).abs() > 1e-3 {
                            scale_system_soft(&mut pcm, sys_vol);
                        }
                        Ok(pcm)
                    }
                } else {
                    let raw = extract_f32_pcm(data_ptr, num_frames, &fmt_info);
                    let _ = cap_client.ReleaseBuffer(num_frames);
                    let stereo = downmix_to_stereo(&raw, fmt_info.channels);
                    let mut resampled =
                        resample_stereo(&stereo, fmt_info.sample_rate, TARGET_SAMPLE_RATE);
                    if software_vol_endpoint && !loopback_pre_volume && loopback_gain > 1.01 {
                        apply_loopback_gain_guarded(
                            &mut resampled,
                            loopback_gain,
                            expected_atten,
                            &mut loopback_pre_volume,
                            &mut over_ceiling_streak,
                        );
                    }
                    let total = resampled.len();
                    let out_frames = (total / TARGET_CHANNELS as usize) as u32;
                    if capture_mic && dual_tracks {
                        scale_system_soft(&mut resampled, sys_vol);
                        let audible = pull_processed_mic(total, mic_ring, dsp, mic_scratch);
                        mic_track_pcm = Some(if audible {
                            Ok(mic_scratch.clone())
                        } else {
                            Err(out_frames)
                        });
                    } else if capture_mic {
                        let audible = pull_processed_mic(total, mic_ring, dsp, mic_scratch);
                        let mic_slice = if audible { mic_scratch.as_slice() } else { &[] };
                        dsp.mix_into_system(
                            &mut resampled,
                            mic_slice,
                            sys_vol,
                            duck_on,
                            duck_target_pct,
                        );
                    } else if (sys_vol - 1.0).abs() > 1e-3 {
                        scale_system_soft(&mut resampled, sys_vol);
                    }
                    Ok(resampled)
                };

                let out_frames = match &pcm_stereo_48k {
                    Ok(v) => (v.len() / TARGET_CHANNELS as usize) as u32,
                    Err(n) => *n,
                };
                if out_frames == 0 {
                    continue;
                }
                let dur_us = ((out_frames as u64) * 1_000_000) / (TARGET_SAMPLE_RATE as u64);

                // Compute hardware-locked QPC timestamp for this audio packet so silence gaps
                // before audio resumes are ALWAYS bridged (zero A/V drift or delay!).
                let hw_qpc_us = qpc_pos_100ns / 10;
                let pkt_qpc_us = if hw_qpc_us > 0
                    && hw_qpc_us <= now_qpc.saturating_add(100_000)
                    && now_qpc.saturating_sub(hw_qpc_us) <= 500_000
                {
                    hw_qpc_us
                } else {
                    now_qpc.saturating_sub(dur_us)
                };

                if pkt_qpc_us > last_audio_qpc_us.saturating_add(40_000) {
                    emit_silence_gap(
                        last_audio_qpc_us,
                        pkt_qpc_us,
                        capture_mic,
                        dual_tracks,
                        mic_ring,
                        dsp,
                        mic_scratch,
                        on_chunk,
                    );
                    *last_audio_qpc_us = pkt_qpc_us;
                } else if last_audio_qpc_us.saturating_sub(pkt_qpc_us) > 60_000 {
                    // Resync if clock drifted ahead slightly
                    *last_audio_qpc_us = pkt_qpc_us;
                }

                let chunk_qpc = *last_audio_qpc_us;
                match pcm_stereo_48k {
                    Ok(pcm) => on_chunk(AudioChunk {
                        qpc_us: chunk_qpc,
                        sample_rate: TARGET_SAMPLE_RATE,
                        channels: TARGET_CHANNELS,
                        track: 0,
                        pcm_f32: pcm,
                        silent_frames: 0,
                    }),
                    Err(silent_frames) => on_chunk(AudioChunk {
                        qpc_us: chunk_qpc,
                        sample_rate: TARGET_SAMPLE_RATE,
                        channels: TARGET_CHANNELS,
                        track: 0,
                        pcm_f32: Vec::new(),
                        silent_frames,
                    }),
                }
                if let Some(mic_res) = mic_track_pcm {
                    match mic_res {
                        Ok(pcm) => on_chunk(AudioChunk {
                            qpc_us: chunk_qpc,
                            sample_rate: TARGET_SAMPLE_RATE,
                            channels: TARGET_CHANNELS,
                            track: 1,
                            pcm_f32: pcm,
                            silent_frames: 0,
                        }),
                        Err(silent_frames) => on_chunk(AudioChunk {
                            qpc_us: chunk_qpc,
                            sample_rate: TARGET_SAMPLE_RATE,
                            channels: TARGET_CHANNELS,
                            track: 1,
                            pcm_f32: Vec::new(),
                            silent_frames,
                        }),
                    }
                }
                *last_audio_qpc_us = last_audio_qpc_us.saturating_add(dur_us);
            }

            if device_invalidated {
                break;
            }

            if got_packet {
                quiet_polls = 0;
            } else {
                quiet_polls = quiet_polls.saturating_add(1);
            }

            // Only synthesize idle silence after >= 120ms without packets, bridging up to
            // `now - 60ms` so normal 20–40ms Bluetooth/USB burst jitter never gets chopped
            // by premature silence chunks.
            if !got_packet && now_qpc > last_audio_qpc_us.saturating_add(120_000) {
                emit_silence_gap(
                    last_audio_qpc_us,
                    now_qpc.saturating_sub(60_000),
                    capture_mic,
                    dual_tracks,
                    mic_ring,
                    dsp,
                    mic_scratch,
                    on_chunk,
                );
            }

            // Detect default audio output switch (e.g. speakers <-> headphones <-> Bluetooth)
            // and refresh software-volume compensation gain (500ms AC / 1000ms battery DC).
            let dev_check_interval_us = if alcor_core::qos::is_on_ac_power() {
                500_000
            } else {
                1_000_000
            };
            if now_qpc.saturating_sub(last_dev_check_us) >= dev_check_interval_us {
                last_dev_check_us = now_qpc;
                if software_vol_endpoint
                    && !loopback_pre_volume
                    && let Some(ref v) = ep_vol
                {
                    let (g, a) = compute_endpoint_compensation(v);
                    loopback_gain = g;
                    expected_atten = a;
                }
                if !pinned_device && !active_dev_id.is_empty() {
                    if let Some(new_id) = query_default_render_id(&enumerator) {
                        if new_id != active_dev_id {
                            break;
                        }
                    }
                }
            }
        }

        let _ = client.Stop();
        true
    }
}

fn run_mic_capture(
    stop: Arc<AtomicBool>,
    stop_event_raw: isize,
    preferred_mic_id: String,
    ring: Arc<Mutex<Vec<f32>>>,
) {
    let _com = ComGuard::init_mta();
    let stop_handle = HANDLE(stop_event_raw as *mut _);
    while !stop.load(Ordering::Acquire) {
        let ok = run_mic_session(&stop, stop_event_raw, &preferred_mic_id, &ring);
        if stop.load(Ordering::Acquire) {
            break;
        }
        let wait_ms = if ok { 150 } else { 500 };
        if stop_event_raw != 0 {
            if unsafe { WaitForSingleObject(stop_handle, wait_ms) } == WAIT_OBJECT_0 {
                break;
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms as u64));
        }
    }
}

fn run_mic_session(
    stop: &Arc<AtomicBool>,
    stop_event_raw: isize,
    preferred_mic_id: &str,
    ring: &Arc<Mutex<Vec<f32>>>,
) -> bool {
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let Some((cap_dev, active_mic_id, pinned_mic)) =
            query_mic_device(&enumerator, preferred_mic_id)
        else {
            return false;
        };
        let Ok(mut client) = cap_dev.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
            return false;
        };
        let Ok(mix_ptr) = client.GetMixFormat() else {
            return false;
        };
        let fmt_info = parse_wave_format(mix_ptr);
        let mut mic_event: Option<HANDLE> = None;
        let ev_ok = if let Ok(ev) = CreateEventW(None, false, false, None) {
            if client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    1_000_000,
                    0,
                    mix_ptr,
                    None,
                )
                .is_ok()
                && client.SetEventHandle(ev).is_ok()
            {
                mic_event = Some(ev);
                true
            } else {
                let _ = CloseHandle(ev);
                false
            }
        } else {
            false
        };
        if !ev_ok {
            let Ok(fresh_client) = cap_dev.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
                CoTaskMemFree(Some(mix_ptr as *const _));
                return false;
            };
            client = fresh_client;
            if client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, mix_ptr, None)
                .is_err()
            {
                CoTaskMemFree(Some(mix_ptr as *const _));
                return false;
            }
        }
        CoTaskMemFree(Some(mix_ptr as *const _));

        let Ok(cap_client) = client.GetService::<IAudioCaptureClient>() else {
            if let Some(ev) = mic_event {
                let _ = CloseHandle(ev);
            }
            return false;
        };
        if client.Start().is_err() {
            if let Some(ev) = mic_event {
                let _ = CloseHandle(ev);
            }
            return false;
        }

        let stop_handle = HANDLE(stop_event_raw as *mut _);
        let mut last_mic_check_us = qpc_now_us();
        while !stop.load(Ordering::Acquire) {
            let dormant =
                alcor_core::qos::is_session_locked() || !alcor_core::qos::is_display_on();
            if dormant {
                if stop_event_raw != 0 {
                    if WaitForSingleObject(stop_handle, 200) == WAIT_OBJECT_0 {
                        break;
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                // Drain mic packets cheaply while screen off/locked without resampling or buffering.
                while matches!(cap_client.GetNextPacketSize(), Ok(n) if n > 0) {
                    let mut p = std::ptr::null_mut();
                    let mut nf = 0u32;
                    let mut fl = 0u32;
                    if cap_client.GetBuffer(&mut p, &mut nf, &mut fl, None, None).is_ok() {
                        let _ = cap_client.ReleaseBuffer(nf);
                    } else {
                        break;
                    }
                }
                ring.lock().clear();
                continue;
            }
            if let Some(m_ev) = mic_event {
                if stop_event_raw != 0 {
                    let handles = [stop_handle, m_ev];
                    let res = WaitForMultipleObjects(&handles, false, 250);
                    if res == WAIT_OBJECT_0 {
                        break;
                    }
                } else {
                    let _ = WaitForSingleObject(m_ev, 200);
                }
            } else if stop_event_raw != 0 {
                let res = WaitForSingleObject(stop_handle, 20);
                if res == WAIT_OBJECT_0 {
                    break;
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            if stop.load(Ordering::Acquire) {
                break;
            }
            let now_mic = qpc_now_us();
            if now_mic.saturating_sub(last_mic_check_us) >= 500_000 {
                last_mic_check_us = now_mic;
                if !pinned_mic
                    && !active_mic_id.is_empty()
                    && query_default_mic_id(&enumerator)
                        .is_some_and(|new_id| new_id != active_mic_id)
                {
                    break;
                }
            }
            let mut failed = false;
            loop {
                match cap_client.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                if cap_client
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    failed = true;
                    break;
                }
                let mut pcm =
                    if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null() {
                        let out_frames = ((num_frames as u64 * TARGET_SAMPLE_RATE as u64)
                            / fmt_info.sample_rate.max(1) as u64)
                            as usize;
                        vec![0.0f32; out_frames * TARGET_CHANNELS as usize]
                    } else {
                        let raw = extract_f32_pcm(data_ptr, num_frames, &fmt_info);
                        let stereo = downmix_to_stereo(&raw, fmt_info.channels);
                        resample_stereo(&stereo, fmt_info.sample_rate, TARGET_SAMPLE_RATE)
                    };
                let _ = cap_client.ReleaseBuffer(num_frames);

                // Low-latency watermark (~50ms target, 85ms trim ceiling) prevents multi-hour A/V drift.
                let mut guard = ring.lock();
                guard.append(&mut pcm);
                let high_water = ((TARGET_SAMPLE_RATE as usize) * (TARGET_CHANNELS as usize) * 85) / 1000;
                let target_water = ((TARGET_SAMPLE_RATE as usize) * (TARGET_CHANNELS as usize) * 50) / 1000;
                if guard.len() > high_water {
                    let drop_n = guard.len() - target_water;
                    guard.drain(0..drop_n);
                }
            }
            if failed {
                break;
            }
        }
        let _ = client.Stop();
        if let Some(ev) = mic_event {
            let _ = CloseHandle(ev);
        }
        true
    }
}

struct ParsedFormat {
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    is_float: bool,
}

unsafe fn parse_wave_format(ptr: *const WAVEFORMATEX) -> ParsedFormat {
    let base = unsafe { *ptr };
    let is_float = if base.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
        true
    } else if base.wFormatTag == WAVE_FORMAT_EXTENSIBLE && base.cbSize >= 22 {
        let ext = unsafe { *(ptr as *const WAVEFORMATEXTENSIBLE) };
        let sub = unsafe { std::ptr::addr_of!(ext.SubFormat).read_unaligned() };
        sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
    } else {
        base.wFormatTag != WAVE_FORMAT_PCM && base.wBitsPerSample == 32
    };
    ParsedFormat {
        sample_rate: base.nSamplesPerSec.max(8_000),
        channels: base.nChannels.max(1),
        bits_per_sample: base.wBitsPerSample,
        is_float,
    }
}

unsafe fn extract_f32_pcm(ptr: *const u8, frames: u32, fmt: &ParsedFormat) -> Vec<f32> {
    let total = (frames as usize) * (fmt.channels as usize);
    unsafe {
        if fmt.is_float && fmt.bits_per_sample == 32 {
            std::slice::from_raw_parts(ptr as *const f32, total).to_vec()
        } else if fmt.bits_per_sample == 16 {
            let s = std::slice::from_raw_parts(ptr as *const i16, total);
            s.iter().map(|&v| v as f32 / 32768.0).collect()
        } else if fmt.bits_per_sample == 24 {
            let bytes = std::slice::from_raw_parts(ptr, total * 3);
            let mut out = Vec::with_capacity(total);
            for chunk in bytes.chunks_exact(3) {
                let raw =
                    ((chunk[2] as i8 as i32) << 16) | ((chunk[1] as i32) << 8) | (chunk[0] as i32);
                out.push(raw as f32 / 8_388_608.0);
            }
            out
        } else if fmt.bits_per_sample == 32 {
            let s = std::slice::from_raw_parts(ptr as *const i32, total);
            s.iter().map(|&v| v as f32 / 2_147_483_648.0).collect()
        } else {
            vec![0.0; total]
        }
    }
}

/// Folds mono or multichannel (5.1 / 7.1 / Quad) PCM into standard 2-channel stereo.
fn downmix_to_stereo(src: &[f32], src_ch: u16) -> Vec<f32> {
    if src_ch == 2 {
        return src.to_vec();
    }
    let ch = src_ch.max(1) as usize;
    let frames = src.len() / ch;
    let mut out = Vec::with_capacity(frames * 2);
    if ch == 1 {
        for &s in src {
            out.push(s);
            out.push(s);
        }
    } else {
        // ITU-R BS.775 stereo fold-down for 4/6/8-channel Windows WASAPI channel layouts
        for f in 0..frames {
            let base = f * ch;
            let mut l = src[base];
            let mut r = src[base + 1];
            if ch >= 6 {
                // FL, FR, FC, LFE, BL/SL, BR/SR [, SL, SR]
                let c = src[base + 2] * 0.707;
                l += c + src[base + 4] * 0.707;
                r += c + src[base + 5] * 0.707;
                if ch >= 8 {
                    l += src[base + 6] * 0.5;
                    r += src[base + 7] * 0.5;
                }
            } else if ch >= 4 {
                l += src[base + 2] * 0.707;
                r += src[base + 3] * 0.707;
            }
            out.push(l.clamp(-1.0, 1.0));
            out.push(r.clamp(-1.0, 1.0));
        }
    }
    out
}

/// Linear stereo resampler normalizing arbitrary WASAPI rates (44.1/96/192 kHz) to 48 kHz.
fn resample_stereo(src: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if src_rate == dst_rate || src.is_empty() || src_rate == 0 {
        return src.to_vec();
    }
    let src_frames = src.len() / 2;
    if src_frames < 2 {
        return src.to_vec();
    }
    let dst_frames = ((src_frames as f64 * dst_rate as f64) / src_rate as f64)
        .round()
        .max(1.0) as usize;
    let mut out = Vec::with_capacity(dst_frames * 2);
    let ratio = src_rate as f64 / dst_rate as f64;
    for i in 0..dst_frames {
        let pos = i as f64 * ratio;
        let idx = (pos.floor() as usize).min(src_frames - 1);
        let next = (idx + 1).min(src_frames - 1);
        let frac = (pos - idx as f64) as f32;
        let l = src[idx * 2] * (1.0 - frac) + src[next * 2] * frac;
        let r = src[idx * 2 + 1] * (1.0 - frac) + src[next * 2 + 1] * frac;
        out.push(l);
        out.push(r);
    }
    out
}

fn compute_endpoint_compensation(ep_vol: &IAudioEndpointVolume) -> (f32, f32) {
    unsafe {
        if ep_vol.GetMute().map(|m| m.as_bool()).unwrap_or(false) {
            return (1.0, 1.0);
        }
        let Ok(level_db) = ep_vol.GetMasterVolumeLevel() else {
            return (1.0, 1.0);
        };
        if level_db >= -0.5 || level_db <= -54.0 {
            return (1.0, 1.0);
        }
        let atten = 10.0_f32.powf(level_db / 20.0).clamp(0.002, 1.0);
        let inv_gain = (1.0 / atten).min(24.0);
        (inv_gain, atten)
    }
}

#[inline]
fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.92 {
        x
    } else {
        let excess = (a - 0.92) / 0.065;
        x.signum() * (0.92 + 0.065 * excess.tanh())
    }
}

/// Applies inverse software-volume gain to loopback PCM while automatically verifying that
/// the endpoint actually attenuated loopback samples (preventing clipping on quirky drivers).
fn apply_loopback_gain_guarded(
    pcm: &mut [f32],
    gain: f32,
    expected_atten: f32,
    loopback_pre_volume: &mut bool,
    over_ceiling_streak: &mut u8,
) {
    let mut raw_peak = 0.0f32;
    for &s in pcm.iter() {
        let a = s.abs();
        if a > raw_peak {
            raw_peak = a;
        }
    }
    if raw_peak < 1e-5 {
        return;
    }
    // Require 3 consecutive over-ceiling packets before latching pre-volume mode so a
    // fast Windows volume raise between refreshes never permanently disables compensation.
    if raw_peak > (expected_atten * 1.35).max(0.20) {
        *over_ceiling_streak = over_ceiling_streak.saturating_add(1);
        if *over_ceiling_streak >= 3 {
            *loopback_pre_volume = true;
        }
        return;
    }
    *over_ceiling_streak = 0;
    for s in pcm.iter_mut() {
        *s = soft_limit(*s * gain);
    }
}

#[inline]
fn scale_system_soft(pcm: &mut [f32], sys_vol: f32) {
    if (sys_vol - 1.0).abs() <= 1e-3 {
        return;
    }
    for s in pcm.iter_mut() {
        *s = soft_limit(*s * sys_vol);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsp_noise_gate_soft_limit_and_ducking_behave_smoothly() {
        let mut dsp = AudioDspState::default();
        // Faint floor below gate threshold (35% gate) should be attenuated cleanly.
        let mut quiet = vec![0.001f32; 9600];
        let _ = dsp.process_mic_stereo(&mut quiet, false, 1.0, true, 35);
        assert!(quiet.last().copied().unwrap().abs() < 1e-4);

        // Strong speech opens the gate and stays smoothly soft-limited even at 200% gain.
        let mut speech = vec![0.75f32; 9600];
        assert!(dsp.process_mic_stereo(&mut speech, false, 2.0, true, 35));
        assert!(speech.last().copied().unwrap().abs() <= 0.99);

        // Ducking lowers system volume smoothly while voice is present.
        let mut sys = vec![0.5f32; 9600];
        dsp.mix_into_system(&mut sys, &speech, 1.0, true, 30);
        assert!(dsp.duck_gain <= 0.35);

        // Muting produces pure zero samples.
        let mut muted_buf = vec![0.5f32; 480];
        assert!(!dsp.process_mic_stereo(&mut muted_buf, true, 1.0, false, 35));
        assert!(muted_buf.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn audio_normalizer_handles_multichannel_and_rate_switches() {
        // 5.1 surround (6ch) at 96kHz -> stereo 48kHz
        let src_frames = 960usize;
        let mut src_6ch = vec![0.0f32; src_frames * 6];
        for f in 0..src_frames {
            src_6ch[f * 6] = 0.25; // FL
            src_6ch[f * 6 + 1] = 0.50; // FR
            src_6ch[f * 6 + 2] = 0.10; // FC
        }
        let stereo = downmix_to_stereo(&src_6ch, 6);
        assert_eq!(stereo.len(), src_frames * 2);
        let resampled = resample_stereo(&stereo, 96_000, TARGET_SAMPLE_RATE);
        assert_eq!(resampled.len(), 480 * 2);
        assert!(resampled[0] > 0.30 && resampled[1] > 0.55);

        // Mono 44.1kHz Bluetooth HFP -> stereo 48kHz
        let mono = vec![0.4f32; 441];
        let st_mono = downmix_to_stereo(&mono, 1);
        assert_eq!(st_mono.len(), 441 * 2);
        let up = resample_stereo(&st_mono, 44_100, TARGET_SAMPLE_RATE);
        assert_eq!(up.len(), 480 * 2);
        assert!((up[0] - 0.4).abs() < 1e-4);
    }
}
