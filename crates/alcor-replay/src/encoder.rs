use crate::capability::{GpuVendor, VideoCodec, enumerate_vendor_hw_mfts};
use parking_lot::{Condvar, Mutex};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonLowLatency, CODECAPI_AVEncCommonMaxBitRate,
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQualityVsSpeed,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncH264CABACEnable,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, ICodecAPI, IMFActivate, IMFAsyncCallback,
    IMFAsyncCallback_Impl, IMFAsyncResult, IMFDXGIDeviceManager, IMFMediaBuffer,
    IMFMediaEventGenerator, IMFSample, IMFTransform, MEError, METransformHaveOutput,
    METransformNeedInput, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION,
    MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFMediaType_Video, MFNominalRange_16_235, MFSTARTUP_LITE, MFShutdown, MFStartup,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_AV1,
    MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoFormat_P010,
    MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoPrimaries_BT2020,
    MFVideoTransFunc_709, MFVideoTransFunc_2084, MFVideoTransferMatrix_BT709,
    MFVideoTransferMatrix_BT2020_10, eAVEncCommonRateControlMode_PeakConstrainedVBR,
    eAVEncCommonRateControlMode_UnconstrainedVBR,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface, Ref, Result as WinResult};

#[derive(Debug, Clone)]
pub struct EncodedVideoPacket {
    pub qpc_us: u64,
    pub duration_us: u64,
    pub is_keyframe: bool,
    pub data: Vec<u8>,
}

#[derive(Default)]
struct AsyncCounts {
    need_input: u32,
    have_output: u32,
    errored: bool,
}

/// MTA COM wrapper for free-threaded Media Foundation interfaces shared with MF work queues.
struct SendCom<T>(T);
unsafe impl<T> Send for SendCom<T> {}
unsafe impl<T> Sync for SendCom<T> {}

struct AsyncEventHub {
    counts: Mutex<AsyncCounts>,
    cvar: Condvar,
    stopping: AtomicBool,
    ev_gen: Mutex<Option<SendCom<IMFMediaEventGenerator>>>,
    callback: Mutex<Option<SendCom<IMFAsyncCallback>>>,
}

impl AsyncEventHub {
    fn new(ev_gen: IMFMediaEventGenerator) -> Arc<Self> {
        Arc::new(Self {
            counts: Mutex::new(AsyncCounts::default()),
            cvar: Condvar::new(),
            stopping: AtomicBool::new(false),
            ev_gen: Mutex::new(Some(SendCom(ev_gen))),
            callback: Mutex::new(None),
        })
    }

    fn shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
        *self.ev_gen.lock() = None;
        *self.callback.lock() = None;
        self.cvar.notify_all();
    }
}

#[windows_core::implement(IMFAsyncCallback)]
struct MftEventCallback {
    hub: Arc<AsyncEventHub>,
}

impl IMFAsyncCallback_Impl for MftEventCallback_Impl {
    fn GetParameters(&self, _pdwflags: *mut u32, _pdwqueue: *mut u32) -> WinResult<()> {
        // E_NOTIMPL tells Media Foundation to dispatch Invoke on its default multithreaded work queue.
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, pasyncresult: Ref<'_, IMFAsyncResult>) -> WinResult<()> {
        if self.hub.stopping.load(Ordering::Acquire) {
            return Ok(());
        }
        let ev_gen = match self.hub.ev_gen.lock().as_ref().map(|g| g.0.clone()) {
            Some(g) => g,
            None => return Ok(()),
        };
        let Some(ar) = pasyncresult.as_ref() else {
            return Ok(());
        };
        let ev = match unsafe { ev_gen.EndGetEvent(ar) } {
            Ok(ev) => ev,
            Err(_) => {
                let mut c = self.hub.counts.lock();
                c.errored = true;
                self.hub.cvar.notify_all();
                return Ok(());
            }
        };
        let ev_type = unsafe { ev.GetType().unwrap_or(0) };
        {
            let mut c = self.hub.counts.lock();
            if ev_type == METransformNeedInput.0 as u32 {
                c.need_input = c.need_input.saturating_add(1);
            } else if ev_type == METransformHaveOutput.0 as u32 {
                c.have_output = c.have_output.saturating_add(1);
            } else if ev_type == MEError.0 as u32 {
                c.errored = true;
            }
            self.hub.cvar.notify_all();
        }
        if !self.hub.stopping.load(Ordering::Acquire) {
            if let Some(cb) = self.hub.callback.lock().as_ref().map(|c| c.0.clone()) {
                unsafe {
                    let _ = ev_gen.BeginGetEvent(&cb, None);
                }
            }
        }
        Ok(())
    }
}

/// Hardware-only zero-copy video encoder using Media Foundation Hardware MFTs
/// (`NVIDIA NVENC` / `Intel QSV` / `AMD AMF`) bound via `IMFDXGIDeviceManager` to the
/// capture D3D11 device.
///
/// Configured via `ICodecAPI` for low-latency, zero B-frame reordering (strictly monotonic PTS),
/// 2-second GOP keyframes, and driven via `IMFAsyncCallback` + `Condvar` (zero polling sleeps).
pub struct HardwareVideoEncoder {
    mft: Option<IMFTransform>,
    async_hub: Option<Arc<AsyncEventHub>>,
    activate: Option<IMFActivate>,
    _dxgi_mgr: Option<IMFDXGIDeviceManager>,
    com_initialized: bool,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub is_10bit: bool,
}

impl HardwareVideoEncoder {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &ID3D11Device,
        vendor: GpuVendor,
        codec: VideoCodec,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_mbps: u32,
        is_10bit_p010: bool,
    ) -> anyhow::Result<Self> {
        unsafe {
            let com_initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                if com_initialized {
                    CoUninitialize();
                }
                return Err(e.into());
            }

            let mut reset_token = 0u32;
            let mut dxgi_mgr = None;
            if let Err(e) = MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_mgr) {
                let _ = MFShutdown();
                if com_initialized {
                    CoUninitialize();
                }
                return Err(e.into());
            }
            let Some(dxgi_mgr) = dxgi_mgr else {
                let _ = MFShutdown();
                if com_initialized {
                    CoUninitialize();
                }
                return Err(anyhow::anyhow!("MFCreateDXGIDeviceManager null"));
            };
            if let Err(e) = dxgi_mgr.ResetDevice(device, reset_token) {
                drop(dxgi_mgr);
                let _ = MFShutdown();
                if com_initialized {
                    CoUninitialize();
                }
                return Err(e.into());
            }

            let activates = enumerate_vendor_hw_mfts(vendor, codec);
            if activates.is_empty() {
                drop(dxgi_mgr);
                let _ = MFShutdown();
                if com_initialized {
                    CoUninitialize();
                }
                return Err(anyhow::anyhow!("未检测到匹配显卡的硬件编码 MFT"));
            }

            let mut last_err = anyhow::anyhow!("硬件编码 MFT 初始化失败");
            for activate in activates {
                match Self::try_init_activate(
                    &activate,
                    &dxgi_mgr,
                    com_initialized,
                    codec,
                    width,
                    height,
                    fps,
                    bitrate_mbps,
                    is_10bit_p010,
                ) {
                    Ok(enc) => return Ok(enc),
                    Err(e) => {
                        let _ = activate.ShutdownObject();
                        last_err = e;
                    }
                }
            }
            drop(dxgi_mgr);
            let _ = MFShutdown();
            if com_initialized {
                CoUninitialize();
            }
            Err(last_err)
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn try_init_activate(
        activate: &IMFActivate,
        dxgi_mgr: &IMFDXGIDeviceManager,
        com_initialized: bool,
        codec: VideoCodec,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_mbps: u32,
        is_10bit_p010: bool,
    ) -> anyhow::Result<Self> {
        unsafe {
            let mft: IMFTransform = activate.ActivateObject()?;

            // Async HMFTs (NVENC / Intel QSV / AMD AMF) MUST be unlocked before configuring types.
            let mut is_async = false;
            if let Ok(attrs) = mft.GetAttributes() {
                if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                    attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                    is_async = true;
                }
                if attrs.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) != 0 {
                    let _ =
                        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, dxgi_mgr.as_raw() as usize);
                }
            } else {
                let _ = mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, dxgi_mgr.as_raw() as usize);
            }

            let in_subtype = if is_10bit_p010 && codec != VideoCodec::H264 {
                MFVideoFormat_P010
            } else {
                MFVideoFormat_NV12
            };
            let out_subtype = match codec {
                VideoCodec::Av1 => MFVideoFormat_AV1,
                VideoCodec::Hevc => MFVideoFormat_HEVC,
                VideoCodec::H264 => MFVideoFormat_H264,
            };

            let bitrate_bps = bitrate_mbps.saturating_mul(1_000_000);
            let packed_size = ((width as u64) << 32) | (height as u64);
            let packed_fps = ((fps as u64) << 32) | 1u64;
            let packed_par = (1u64 << 32) | 1u64;

            // Some vendor HMFTs read ICodecAPI properties before SetOutputType, while others
            // apply them after SetInputType; configure at both stages for universal compliance.
            Self::configure_codec_api(&mft, codec, width, height, fps, bitrate_bps);

            let out_type = match mft.GetOutputAvailableType(0, 0) {
                Ok(t) => t,
                Err(_) => MFCreateMediaType()?,
            };
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &out_subtype)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps)?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size)?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps)?;
            out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, packed_par)?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            let set_color_tags = |mt: &windows::Win32::Media::MediaFoundation::IMFMediaType| {
                if is_10bit_p010 && codec != VideoCodec::H264 {
                    let _ = mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT2020.0 as u32);
                    let _ = mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_2084.0 as u32);
                    let _ =
                        mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT2020_10.0 as u32);
                } else {
                    let _ = mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                    let _ = mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                    let _ = mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
                }
                let _ = mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
            };
            set_color_tags(&out_type);
            match codec {
                VideoCodec::H264 => {
                    let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, 100); // High
                }
                VideoCodec::Hevc => {
                    let _ =
                        out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, if is_10bit_p010 { 2 } else { 1 });
                }
                VideoCodec::Av1 => {}
            }
            mft.SetOutputType(0, &out_type, 0)?;

            let in_type = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &in_subtype)?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size)?;
            in_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps)?;
            in_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, packed_par)?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            set_color_tags(&in_type);
            mft.SetInputType(0, &in_type, 0)?;

            // Configure high-quality low-latency encoding (zero B-frames for monotonic PTS,
            // 2s GOP keyframes, generous VBR peak headroom & VBV buffer for crisp motion).
            Self::configure_codec_api(&mft, codec, width, height, fps, bitrate_bps);

            // Start async event subscription BEFORE NotifyStartOfStream so the initial
            // METransformNeedInput events are captured immediately with zero polling delay.
            // Use a drop guard so if ProcessMessage fails below, the cyclic Arc/COM refs
            // inside AsyncEventHub are broken before returning Err.
            struct AsyncHubGuard(Option<Arc<AsyncEventHub>>);
            impl Drop for AsyncHubGuard {
                fn drop(&mut self) {
                    if let Some(hub) = self.0.take() {
                        hub.shutdown();
                    }
                }
            }
            let mut async_hub_guard = AsyncHubGuard(if is_async {
                if let Ok(ev_gen) = mft.cast::<IMFMediaEventGenerator>() {
                    let hub = AsyncEventHub::new(ev_gen.clone());
                    let cb: IMFAsyncCallback = MftEventCallback { hub: hub.clone() }.into();
                    *hub.callback.lock() = Some(SendCom(cb.clone()));
                    if let Err(e) = ev_gen.BeginGetEvent(&cb, None) {
                        hub.shutdown();
                        return Err(e.into());
                    }
                    Some(hub)
                } else {
                    None
                }
            } else {
                None
            });

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let async_hub = async_hub_guard.0.take();

            Ok(Self {
                mft: Some(mft),
                async_hub,
                activate: Some(activate.clone()),
                _dxgi_mgr: Some(dxgi_mgr.clone()),
                com_initialized,
                codec,
                width,
                height,
                fps,
                bitrate_mbps,
                is_10bit: is_10bit_p010 && codec != VideoCodec::H264,
            })
        }
    }

    unsafe fn configure_codec_api(
        mft: &IMFTransform,
        codec: VideoCodec,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
    ) {
        let Ok(api) = mft.cast::<ICodecAPI>() else {
            return;
        };
        let set_prop = |guid: &GUID, val: VARIANT| unsafe {
            let _ = api.SetValue(guid, &val);
        };
        // 1. Low latency disables multi-frame lookahead stalls in NVENC / QSV / AMF.
        set_prop(&CODECAPI_AVEncCommonLowLatency, VARIANT::from(true));
        // 2. Zero B-frames guarantees decode order == presentation order (no PTS inversion stutter).
        set_prop(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
        // 3. 2-second keyframe interval aligns cleanly with 2–5s ring buffer segments.
        let gop = fps.saturating_mul(2).clamp(30, 240);
        set_prop(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(gop));
        // 4. Peak-constrained VBR with 2x burst headroom & 2s VBV buffer preserves sharp detail
        //    in high-motion 3D scenes (foliage, explosions, fast camera pans) without blockiness.
        if unsafe {
            api.SetValue(
                &CODECAPI_AVEncCommonRateControlMode,
                &VARIANT::from(eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32),
            )
        }
        .is_err()
        {
            set_prop(
                &CODECAPI_AVEncCommonRateControlMode,
                VARIANT::from(eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32),
            );
        }
        set_prop(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bitrate_bps));
        // 1.5x VBR peak headroom keeps high-motion clarity crisp while aligning file size
        // tightly with NVIDIA App (ShadowPlay) recordings instead of 2x bloat.
        let max_bps = ((bitrate_bps as u64).saturating_mul(3) / 2).min(u32::MAX as u64) as u32;
        set_prop(&CODECAPI_AVEncCommonMaxBitRate, VARIANT::from(max_bps));
        let vbv_bytes =
            (((bitrate_bps as u64) * 3) / 16).clamp(512 * 1024, 48 * 1024 * 1024) as u32;
        set_prop(&CODECAPI_AVEncCommonBufferSize, VARIANT::from(vbv_bytes));
        // 5. Real-time hardware speed preset (35/100 standard; 25/100 for 4K90+):
        //    maps Intel QSV / AMF / NVENC to fast fixed-function silicon (TU5/TU6) instead of
        //    EU-assisted slow presets that spike iGPU utilization while encoding.
        let pixels_per_sec = (width as u64)
            .saturating_mul(height as u64)
            .saturating_mul(fps as u64);
        let quality_vs_speed: u32 = if pixels_per_sec >= 3840 * 2160 * 90 {
            25
        } else {
            35
        };
        set_prop(
            &CODECAPI_AVEncCommonQualityVsSpeed,
            VARIANT::from(quality_vs_speed),
        );
        if codec == VideoCodec::H264 {
            set_prop(&CODECAPI_AVEncH264CABACEnable, VARIANT::from(true));
        }
    }

    /// Submits a D3D11 NV12/P010 texture directly to the hardware encoder (zero CPU copy)
    /// and collects any ready encoded packets without ever calling `std::thread::sleep`.
    pub fn encode_texture(
        &self,
        texture: &ID3D11Texture2D,
        qpc_us: u64,
        duration_us: u64,
    ) -> anyhow::Result<Vec<EncodedVideoPacket>> {
        let mut packets = Vec::new();
        let mft = self
            .mft
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("encoder dropped"))?;
        unsafe {
            let buffer: IMFMediaBuffer =
                windows::Win32::Media::MediaFoundation::MFCreateDXGISurfaceBuffer(
                    &ID3D11Texture2D::IID,
                    texture,
                    0,
                    false,
                )?;
            let sample: IMFSample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime((qpc_us as i64) * 10)?;
            sample.SetSampleDuration((duration_us as i64) * 10)?;

            if let Some(ref hub) = self.async_hub {
                // Drain any pending output first so the MFT output queue never backpressures NeedInput.
                self.drain_async_outputs(hub, qpc_us, duration_us, &mut packets)?;

                // Wait via Condvar (microsecond kernel wake, zero 15.6ms Windows sleep tick)
                // up to 45ms for a NeedInput token, draining outputs immediately as they arrive.
                let deadline = Instant::now() + Duration::from_millis(45);
                let mut got_token = false;
                loop {
                    let (need, have, errored) = {
                        let mut c = hub.counts.lock();
                        if c.need_input > 0 {
                            c.need_input -= 1;
                            (true, c.have_output, c.errored)
                        } else if c.have_output > 0 || c.errored {
                            (false, c.have_output, c.errored)
                        } else {
                            let now = Instant::now();
                            if now >= deadline || hub.stopping.load(Ordering::Acquire) {
                                break;
                            }
                            let _ = hub.cvar.wait_for(&mut c, deadline - now);
                            if c.need_input > 0 {
                                c.need_input -= 1;
                                (true, c.have_output, c.errored)
                            } else {
                                (false, c.have_output, c.errored)
                            }
                        }
                    };
                    if have > 0 {
                        self.drain_async_outputs(hub, qpc_us, duration_us, &mut packets)?;
                    }
                    if need {
                        got_token = true;
                        break;
                    }
                    if errored {
                        return Err(anyhow::anyhow!("Hardware encoder signaled MEError"));
                    }
                }

                if got_token {
                    if let Err(e) = mft.ProcessInput(0, &sample, 0) {
                        if e.code() == MF_E_NOTACCEPTING {
                            // Transient backpressure: return token so future frames don't starve.
                            let mut c = hub.counts.lock();
                            c.need_input = c.need_input.saturating_add(1);
                            log::warn!("Hardware MFT ProcessInput MF_E_NOTACCEPTING: {e}");
                        } else {
                            // Fatal error (e.g. DXGI_ERROR_DEVICE_REMOVED / GPU TDR): propagate
                            // so the capture loop rebuilds the D3D11 device & encoder cleanly.
                            return Err(e.into());
                        }
                    }
                }

                // Immediately drain any output produced by this or previous frames.
                self.drain_async_outputs(hub, qpc_us, duration_us, &mut packets)?;
            } else {
                mft.ProcessInput(0, &sample, 0)?;
                self.drain_sync_output(qpc_us, duration_us, &mut packets)?;
            }
        }
        Ok(packets)
    }

    /// Requests an immediate IDR keyframe on the next encoded frame so ring segments and
    /// post-idle wakeups always begin cleanly without trimming leading video on export.
    pub fn force_keyframe(&self) {
        if let Some(ref mft) = self.mft
            && let Ok(api) = mft.cast::<ICodecAPI>()
        {
            unsafe {
                let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
            }
        }
    }

    /// Reads the codec sequence header blob (`MF_MT_MPEG_SEQUENCE_HEADER` — SPS/PPS/VPS/AV1 SeqHdr)
    /// exposed by the hardware MFT so `IMFSinkWriter` writes spec-compliant MP4 codec boxes.
    pub fn sequence_header(&self) -> Option<Vec<u8>> {
        let mft = self.mft.as_ref()?;
        unsafe {
            let mt = mft.GetOutputCurrentType(0).ok()?;
            let size = mt.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()? as usize;
            if size == 0 || size > 64 * 1024 {
                return None;
            }
            let mut buf = vec![0u8; size];
            mt.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut buf, None)
                .ok()?;
            Some(buf)
        }
    }

    /// Non-blocking drain of any packets that finished encoding since the last `encode_texture` call.
    pub fn drain_ready_packets(
        &self,
        fallback_qpc_us: u64,
        fallback_dur_us: u64,
    ) -> Vec<EncodedVideoPacket> {
        let mut packets = Vec::new();
        if let Some(ref hub) = self.async_hub {
            unsafe {
                let _ =
                    self.drain_async_outputs(hub, fallback_qpc_us, fallback_dur_us, &mut packets);
            }
        }
        packets
    }

    unsafe fn drain_async_outputs(
        &self,
        hub: &AsyncEventHub,
        fallback_qpc_us: u64,
        fallback_dur_us: u64,
        packets: &mut Vec<EncodedVideoPacket>,
    ) -> anyhow::Result<()> {
        loop {
            let take = {
                let mut c = hub.counts.lock();
                if c.have_output > 0 {
                    c.have_output -= 1;
                    true
                } else {
                    false
                }
            };
            if !take {
                break;
            }
            if !unsafe { self.pull_one_output(fallback_qpc_us, fallback_dur_us, packets) }? {
                break;
            }
        }
        Ok(())
    }

    unsafe fn pull_one_output(
        &self,
        fallback_qpc_us: u64,
        fallback_dur_us: u64,
        packets: &mut Vec<EncodedVideoPacket>,
    ) -> anyhow::Result<bool> {
        let Some(ref mft) = self.mft else {
            return Ok(false);
        };
        unsafe {
            for attempt in 0..2u8 {
                let out_info = mft.GetOutputStreamInfo(0)?;
                let provides_samples = (out_info.dwFlags
                    & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                        | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32))
                    != 0;
                let caller_sample = if provides_samples {
                    None
                } else {
                    let s = MFCreateSample()?;
                    let alloc_size = out_info.cbSize.max(512 * 1024);
                    let b = MFCreateMemoryBuffer(alloc_size)?;
                    s.AddBuffer(&b)?;
                    Some(s)
                };

                let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(caller_sample),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];

                let mut status = 0u32;
                let res = mft.ProcessOutput(0, &mut buffers, &mut status);
                let returned_sample = std::mem::ManuallyDrop::take(&mut buffers[0].pSample);
                let _returned_events = std::mem::ManuallyDrop::take(&mut buffers[0].pEvents);

                match res {
                    Ok(()) => {
                        let Some(out_sample) = returned_sample else {
                            return Ok(false);
                        };
                        let mb = out_sample.ConvertToContiguousBuffer()?;
                        let mut ptr = std::ptr::null_mut();
                        let mut max_len = 0u32;
                        let mut cur_len = 0u32;
                        mb.Lock(&mut ptr, Some(&mut max_len), Some(&mut cur_len))?;
                        let data = if cur_len > 0 && !ptr.is_null() {
                            std::slice::from_raw_parts(ptr, cur_len as usize).to_vec()
                        } else {
                            Vec::new()
                        };
                        mb.Unlock()?;

                        if data.is_empty() {
                            return Ok(true);
                        }

                        let ts_us = out_sample
                            .GetSampleTime()
                            .map(|t| (t / 10).max(0) as u64)
                            .unwrap_or(fallback_qpc_us);
                        let dur_us = out_sample
                            .GetSampleDuration()
                            .map(|d| (d / 10).max(0) as u64)
                            .unwrap_or(fallback_dur_us);
                        let clean_point = out_sample
                            .GetUINT32(
                                &windows::Win32::Media::MediaFoundation::MFSampleExtension_CleanPoint,
                            )
                            .unwrap_or(0)
                            != 0;
                        let is_key = clean_point || detect_keyframe_bitstream(self.codec, &data);

                        packets.push(EncodedVideoPacket {
                            qpc_us: ts_us,
                            duration_us: dur_us,
                            is_keyframe: is_key,
                            data,
                        });
                        return Ok(true);
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE && attempt == 0 => {
                        // Intel QSV / AMD AMF commonly signal STREAM_CHANGE before delivering
                        // the first IDR keyframe; renegotiate and immediately pull the sample.
                        if let Ok(new_type) = mft.GetOutputAvailableType(0, 0) {
                            let _ = mft.SetOutputType(0, &new_type, 0);
                        }
                        continue;
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => return Ok(false),
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(false)
        }
    }

    unsafe fn drain_sync_output(
        &self,
        fallback_qpc_us: u64,
        fallback_dur_us: u64,
        packets: &mut Vec<EncodedVideoPacket>,
    ) -> anyhow::Result<()> {
        unsafe {
            while self.pull_one_output(fallback_qpc_us, fallback_dur_us, packets)? {}
            Ok(())
        }
    }

    pub fn flush(&self) {
        if let Some(ref mft) = self.mft {
            unsafe {
                let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            }
        }
    }
}

/// Fast bitstream keyframe fallback (H.264/HEVC Annex-B IDR and AV1 OBU_SEQUENCE_HEADER)
/// for drivers that occasionally omit `MFSampleExtension_CleanPoint`.
fn detect_keyframe_bitstream(codec: VideoCodec, data: &[u8]) -> bool {
    if codec == VideoCodec::Av1 {
        // Parse up to 6 leading AV1 OBUs (temporal delimiter + sequence header + frame).
        let mut pos = 0usize;
        for _ in 0..6 {
            if pos >= data.len() {
                break;
            }
            let header = data[pos];
            pos += 1;
            if (header & 0x80) != 0 {
                break;
            }
            let obu_type = (header >> 3) & 0x0F;
            let has_ext = (header & 0x04) != 0;
            let has_size = (header & 0x02) != 0;
            if obu_type == 1 {
                // OBU_SEQUENCE_HEADER always precedes an AV1 random-access keyframe.
                return true;
            }
            if has_ext {
                if pos >= data.len() {
                    break;
                }
                pos += 1;
            }
            if !has_size {
                break;
            }
            let mut size = 0usize;
            let mut shift = 0u32;
            let mut valid = false;
            while pos < data.len() && shift < 28 {
                let b = data[pos];
                pos += 1;
                size |= ((b & 0x7F) as usize) << shift;
                if (b & 0x80) == 0 {
                    valid = true;
                    break;
                }
                shift += 7;
            }
            if !valid || pos.saturating_add(size) > data.len() {
                break;
            }
            pos += size;
        }
        return false;
    }
    if data.len() < 5 {
        return false;
    }
    let mut i = 0usize;
    let limit = data.len().saturating_sub(4).min(512);
    while i < limit {
        let start_len = if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                3
            } else if i + 3 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                4
            } else {
                0
            }
        } else {
            0
        };
        if start_len > 0 {
            let nal_pos = i + start_len;
            if nal_pos < data.len() {
                match codec {
                    VideoCodec::H264 => {
                        let nal_type = data[nal_pos] & 0x1F;
                        if nal_type == 5 {
                            return true;
                        }
                    }
                    VideoCodec::Hevc => {
                        let nal_type = (data[nal_pos] >> 1) & 0x3F;
                        if matches!(nal_type, 19..=21) {
                            return true;
                        }
                    }
                    VideoCodec::Av1 => return false,
                }
            }
            i += start_len;
        } else {
            i += 1;
        }
    }
    false
}

impl Drop for HardwareVideoEncoder {
    fn drop(&mut self) {
        if let Some(ref hub) = self.async_hub {
            hub.shutdown();
        }
        self.flush();
        // Release async hub, MFT, shutdown IMFActivate, and release DXGI device manager
        // BEFORE MFShutdown() so NVENC/QSV/AMF never deadlock or AV on teardown.
        self.async_hub = None;
        self.mft = None;
        if let Some(act) = self.activate.take() {
            unsafe {
                let _ = act.ShutdownObject();
            }
        }
        self._dxgi_mgr = None;
        unsafe {
            let _ = MFShutdown();
            if self.com_initialized {
                CoUninitialize();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_h264_hevc_and_av1_keyframes_from_bitstream() {
        // H.264 Annex-B IDR (NAL type 5)
        assert!(detect_keyframe_bitstream(
            VideoCodec::H264,
            &[0, 0, 0, 1, 0x65, 0x88]
        ));
        assert!(!detect_keyframe_bitstream(
            VideoCodec::H264,
            &[0, 0, 0, 1, 0x41, 0x9A]
        ));
        // HEVC Annex-B IDR_W_RADL (NAL type 19 => (19 << 1) = 0x26)
        assert!(detect_keyframe_bitstream(
            VideoCodec::Hevc,
            &[0, 0, 1, 0x26, 0x01, 0xAF]
        ));
        assert!(!detect_keyframe_bitstream(
            VideoCodec::Hevc,
            &[0, 0, 1, 0x02, 0x01, 0xAF]
        ));
        // AV1 OBU_TEMPORAL_DELIMITER (type 2, size 0) followed by OBU_SEQUENCE_HEADER (type 1, size 4)
        assert!(detect_keyframe_bitstream(
            VideoCodec::Av1,
            &[0x12, 0x00, 0x0A, 0x04, 0, 0, 0, 0]
        ));
        // AV1 OBU_TEMPORAL_DELIMITER followed by OBU_FRAME (type 6, no sequence header)
        assert!(!detect_keyframe_bitstream(
            VideoCodec::Av1,
            &[0x12, 0x00, 0x32, 0x02, 0, 0]
        ));
    }
}
