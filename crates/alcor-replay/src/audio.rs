use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, ENDPOINT_HARDWARE_SUPPORT_VOLUME, IAudioCaptureClient,
    IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, eCapture, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::GUID;

/// Canonical audio stream format fed to Media Foundation AAC encoder (guaranteed supported
/// on every Windows 10/11 PC regardless of 5.1/7.1 spatial sound or 96/192 kHz DACs).
pub const TARGET_SAMPLE_RATE: u32 = 48_000;
pub const TARGET_CHANNELS: u16 = 2;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub qpc_us: u64,
    pub sample_rate: u32,
    pub channels: u16,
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
    pub fn start<F>(capture_system: bool, capture_mic: bool, on_chunk: F) -> Self
    where
        F: Fn(AudioChunk) + Send + Sync + 'static,
    {
        if !capture_system && !capture_mic {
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
                if capture_system {
                    run_wasapi_supervisor(stop_clone, stop_event_raw, capture_mic, on_chunk);
                } else {
                    run_mic_only_supervisor(stop_clone, stop_event_raw, on_chunk);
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

unsafe fn query_default_mic_id(enumerator: &IMMDeviceEnumerator) -> Option<String> {
    let dev = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eCapture, eCommunications)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))
    }
    .ok()?;
    unsafe { get_device_id(&dev) }
}

/// Supervises WASAPI loopback so switching headphones/speakers/Bluetooth/HDMI mid-session
/// reconnects within milliseconds and keeps a continuous 48kHz stereo timeline with zero audio loss.
fn run_wasapi_supervisor(
    stop: Arc<AtomicBool>,
    stop_event_raw: isize,
    capture_mic: bool,
    on_chunk: Arc<dyn Fn(AudioChunk) + Send + Sync>,
) {
    let _com = ComGuard::init_mta();
    let mic_ring: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let mic_stop = stop.clone();
    let mic_handle = if capture_mic {
        let mic_ring_c = mic_ring.clone();
        std::thread::Builder::new()
            .name("alcor-mic".to_string())
            .spawn(move || {
                run_mic_capture(mic_stop, stop_event_raw, mic_ring_c);
            })
            .ok()
    } else {
        None
    };

    let mut last_audio_qpc_us = qpc_now_us();
    let stop_handle = HANDLE(stop_event_raw as *mut _);

    while !stop.load(Ordering::Acquire) {
        let switched_cleanly = run_wasapi_session(
            &stop,
            stop_event_raw,
            capture_mic,
            &mic_ring,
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
                capture_mic,
                &mic_ring,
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

/// Emits 48 kHz stereo audio solely from the default microphone when system audio is muted.
fn run_mic_only_supervisor(
    stop: Arc<AtomicBool>,
    stop_event_raw: isize,
    on_chunk: Arc<dyn Fn(AudioChunk) + Send + Sync>,
) {
    let _com = ComGuard::init_mta();
    let mic_ring: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let mic_stop = stop.clone();
    let mic_ring_c = mic_ring.clone();
    let mic_handle = std::thread::Builder::new()
        .name("alcor-mic".to_string())
        .spawn(move || {
            run_mic_capture(mic_stop, stop_event_raw, mic_ring_c);
        })
        .ok();

    let stop_handle = HANDLE(stop_event_raw as *mut _);
    let mut cursor_qpc = qpc_now_us();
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
        let maybe_pcm = {
            let mut ring = mic_ring.lock();
            if ring.is_empty() {
                None
            } else {
                let mut pcm = vec![0.0f32; samples_needed];
                let take = ring.len().min(samples_needed);
                pcm[..take].copy_from_slice(&ring[..take]);
                ring.drain(..take);
                Some(pcm)
            }
        };
        if let Some(pcm) = maybe_pcm {
            on_chunk(AudioChunk {
                qpc_us: cursor_qpc,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: TARGET_CHANNELS,
                pcm_f32: pcm,
                silent_frames: 0,
            });
        } else {
            on_chunk(AudioChunk {
                qpc_us: cursor_qpc,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: TARGET_CHANNELS,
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

fn emit_silence_gap(
    from_qpc_us: &mut u64,
    to_qpc_us: u64,
    capture_mic: bool,
    mic_ring: &Arc<Mutex<Vec<f32>>>,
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
        let has_mic = capture_mic && !mic_ring.lock().is_empty();
        if has_mic {
            let mut pcm = vec![0.0f32; frames as usize * TARGET_CHANNELS as usize];
            mix_from_ring(&mut pcm, mic_ring);
            on_chunk(AudioChunk {
                qpc_us: *from_qpc_us,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: TARGET_CHANNELS,
                pcm_f32: pcm,
                silent_frames: 0,
            });
        } else {
            on_chunk(AudioChunk {
                qpc_us: *from_qpc_us,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: TARGET_CHANNELS,
                pcm_f32: Vec::new(),
                silent_frames: frames,
            });
        }
        let actual_us = ((frames as u64) * 1_000_000) / (TARGET_SAMPLE_RATE as u64);
        *from_qpc_us = from_qpc_us.saturating_add(actual_us.max(1));
        gap_us = to_qpc_us.saturating_sub(*from_qpc_us);
    }
}

fn run_wasapi_session(
    stop: &Arc<AtomicBool>,
    stop_event_raw: isize,
    capture_mic: bool,
    mic_ring: &Arc<Mutex<Vec<f32>>>,
    on_chunk: &Arc<dyn Fn(AudioChunk) + Send + Sync>,
    last_audio_qpc_us: &mut u64,
) -> bool {
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };

        let Some((render_dev, active_dev_id)) = query_default_render_device(&enumerator) else {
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
                let pcm_stereo_48k = if is_silent {
                    let out_frames = ((num_frames as u64 * TARGET_SAMPLE_RATE as u64)
                        / fmt_info.sample_rate.max(1) as u64)
                        as u32;
                    let _ = cap_client.ReleaseBuffer(num_frames);
                    if capture_mic {
                        let mut pcm = vec![0.0f32; out_frames as usize * TARGET_CHANNELS as usize];
                        mix_from_ring(&mut pcm, mic_ring);
                        Ok(pcm)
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
                    let digital_silence = !capture_mic && src_slice.iter().all(|&s| s.abs() < 1e-6);
                    if digital_silence {
                        let _ = cap_client.ReleaseBuffer(num_frames);
                        Err(num_frames)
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
                        if capture_mic {
                            mix_from_ring(&mut pcm, mic_ring);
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
                    if capture_mic {
                        mix_from_ring(&mut resampled, mic_ring);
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
                        mic_ring,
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
                        pcm_f32: pcm,
                        silent_frames: 0,
                    }),
                    Err(silent_frames) => on_chunk(AudioChunk {
                        qpc_us: chunk_qpc,
                        sample_rate: TARGET_SAMPLE_RATE,
                        channels: TARGET_CHANNELS,
                        pcm_f32: Vec::new(),
                        silent_frames,
                    }),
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
                    mic_ring,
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
                if !active_dev_id.is_empty() {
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

fn run_mic_capture(stop: Arc<AtomicBool>, stop_event_raw: isize, ring: Arc<Mutex<Vec<f32>>>) {
    let _com = ComGuard::init_mta();
    let stop_handle = HANDLE(stop_event_raw as *mut _);
    while !stop.load(Ordering::Acquire) {
        let ok = run_mic_session(&stop, stop_event_raw, &ring);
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
    ring: &Arc<Mutex<Vec<f32>>>,
) -> bool {
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let Ok(cap_dev) = enumerator
            .GetDefaultAudioEndpoint(eCapture, eCommunications)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))
        else {
            return false;
        };
        let active_mic_id = get_device_id(&cap_dev).unwrap_or_default();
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
                if !active_mic_id.is_empty()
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

                let mut guard = ring.lock();
                guard.append(&mut pcm);
                let max_cap = (TARGET_SAMPLE_RATE as usize) * (TARGET_CHANNELS as usize) / 2;
                if guard.len() > max_cap {
                    let drop_n = guard.len() - max_cap;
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

fn mix_from_ring(dst: &mut [f32], ring: &Arc<Mutex<Vec<f32>>>) {
    let mut guard = ring.lock();
    let take = dst.len().min(guard.len());
    for i in 0..take {
        dst[i] = (dst[i] + guard[i]).clamp(-1.0, 1.0);
    }
    if take > 0 {
        guard.drain(0..take);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
