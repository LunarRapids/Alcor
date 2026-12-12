use crate::capability::{GpuVendor, VideoCodec, enumerate_vendor_hw_mfts};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaEventGenerator, IMFSample,
    IMFTransform, METransformHaveOutput, METransformNeedInput, MF_E_NO_EVENTS_AVAILABLE,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MFCreateDXGIDeviceManager,
    MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFMediaType_Video, MFShutdown, MFStartup, MFSTARTUP_LITE, MFVideoFormat_AV1,
    MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoFormat_P010,
    MFVideoInterlace_Progressive, MF_VERSION, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::Interface;

#[derive(Debug, Clone)]
pub struct EncodedVideoPacket {
    pub qpc_us: u64,
    pub duration_us: u64,
    pub is_keyframe: bool,
    pub data: Vec<u8>,
}

/// Hardware-only zero-copy video encoder using Media Foundation Hardware MFTs
/// (`NVIDIA NVENC` / `Intel QSV` / `AMD AMF`) bound via `IMFDXGIDeviceManager` to the
/// capture D3D11 device. Supports Async Hardware MFTs (`MF_TRANSFORM_ASYNC_UNLOCK` +
/// `IMFMediaEventGenerator`) cleanly with zero software encoder fallback.
pub struct HardwareVideoEncoder {
    mft: Option<IMFTransform>,
    event_gen: Option<IMFMediaEventGenerator>,
    activate: Option<IMFActivate>,
    need_input_tokens: std::sync::atomic::AtomicU32,
    _dxgi_mgr: Option<IMFDXGIDeviceManager>,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl HardwareVideoEncoder {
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
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;

            let mut reset_token = 0u32;
            let mut dxgi_mgr = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_mgr)?;
            let dxgi_mgr =
                dxgi_mgr.ok_or_else(|| anyhow::anyhow!("MFCreateDXGIDeviceManager null"))?;
            dxgi_mgr.ResetDevice(device, reset_token)?;

            let activates = enumerate_vendor_hw_mfts(vendor, codec);
            if activates.is_empty() {
                drop(dxgi_mgr);
                let _ = MFShutdown();
                return Err(anyhow::anyhow!("未检测到匹配显卡的硬件编码 MFT"));
            }

            let mut last_err = anyhow::anyhow!("硬件编码 MFT 初始化失败");
            for activate in activates {
                match Self::try_init_activate(
                    &activate,
                    &dxgi_mgr,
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
            Err(last_err)
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn try_init_activate(
        activate: &windows::Win32::Media::MediaFoundation::IMFActivate,
        dxgi_mgr: &IMFDXGIDeviceManager,
        codec: VideoCodec,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_mbps: u32,
        is_10bit_p010: bool,
    ) -> anyhow::Result<Self> {
        unsafe {
            let mft: IMFTransform = activate.ActivateObject()?;

            // Async HMFTs (NVENC / Intel QSV / AMD AMF) MUST be unlocked before configuring types!
            let mut is_async = false;
            if let Ok(attrs) = mft.GetAttributes() {
                if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                    attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                    is_async = true;
                }
                if attrs.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) != 0 {
                    let _ = mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, dxgi_mgr.as_raw() as usize);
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

            let packed_size = ((width as u64) << 32) | (height as u64);
            let packed_fps = ((fps as u64) << 32) | 1u64;
            let packed_par = (1u64 << 32) | 1u64;

            let out_type = mft.GetOutputAvailableType(0, 0).unwrap_or_else(|_| MFCreateMediaType().unwrap());
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &out_subtype)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_mbps.saturating_mul(1_000_000))?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size)?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps)?;
            out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, packed_par)?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            match codec {
                VideoCodec::H264 => {
                    let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, 100); // eAVEncH264VProfile_High
                }
                VideoCodec::Hevc => {
                    let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, if is_10bit_p010 { 2 } else { 1 });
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
            mft.SetInputType(0, &in_type, 0)?;

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let event_gen = if is_async {
                mft.cast::<IMFMediaEventGenerator>().ok()
            } else {
                None
            };

            Ok(Self {
                mft: Some(mft),
                event_gen,
                activate: Some(activate.clone()),
                need_input_tokens: std::sync::atomic::AtomicU32::new(if is_async { 0 } else { 1 }),
                _dxgi_mgr: Some(dxgi_mgr.clone()),
                codec,
                width,
                height,
                fps,
            })
        }
    }

    pub fn encode_texture(
        &self,
        texture: &ID3D11Texture2D,
        qpc_us: u64,
        duration_us: u64,
    ) -> anyhow::Result<Vec<EncodedVideoPacket>> {
        let mut packets = Vec::new();
        let mft = self.mft.as_ref().ok_or_else(|| anyhow::anyhow!("encoder dropped"))?;
        unsafe {
            let buffer: IMFMediaBuffer =
                MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            let sample: IMFSample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime((qpc_us as i64) * 10)?;
            sample.SetSampleDuration((duration_us as i64) * 10)?;

            if let Some(ref ev_gen) = self.event_gen {
                // Bounded non-blocking event-driven polling so worker thread can NEVER deadlock on stop()
                let mut tries = 0;
                while self
                    .need_input_tokens
                    .load(std::sync::atomic::Ordering::Acquire)
                    == 0
                    && tries < 15
                {
                    self.pump_async_events(ev_gen, true, qpc_us, duration_us, &mut packets)?;
                    if self
                        .need_input_tokens
                        .load(std::sync::atomic::Ordering::Acquire)
                        > 0
                    {
                        break;
                    }
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }

                if self
                    .need_input_tokens
                    .load(std::sync::atomic::Ordering::Acquire)
                    > 0
                {
                    if mft.ProcessInput(0, &sample, 0).is_ok() {
                        self.need_input_tokens
                            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                    }
                }
                // Non-blocking drain of any generated output frames & new NeedInput tokens
                self.pump_async_events(ev_gen, true, qpc_us, duration_us, &mut packets)?;
            } else {
                mft.ProcessInput(0, &sample, 0)?;
                self.drain_sync_output(qpc_us, duration_us, &mut packets)?;
            }
        }
        Ok(packets)
    }

    unsafe fn pump_async_events(
        &self,
        ev_gen: &IMFMediaEventGenerator,
        no_wait: bool,
        fallback_qpc_us: u64,
        fallback_dur_us: u64,
        packets: &mut Vec<EncodedVideoPacket>,
    ) -> anyhow::Result<()> {
        unsafe {
            let flag = if no_wait {
                MF_EVENT_FLAG_NO_WAIT
            } else {
                windows::Win32::Media::MediaFoundation::MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)
            };
            loop {
                match ev_gen.GetEvent(flag) {
                    Ok(ev) => {
                        let ev_type = ev.GetType().unwrap_or(0);
                        if ev_type == METransformNeedInput.0 as u32 {
                            self.need_input_tokens
                                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                        } else if ev_type == METransformHaveOutput.0 as u32 {
                            let _ = self.pull_one_output(fallback_qpc_us, fallback_dur_us, packets);
                        }
                        if !no_wait
                            && self
                                .need_input_tokens
                                .load(std::sync::atomic::Ordering::Acquire)
                                > 0
                        {
                            // Switch to no_wait to drain any immediately queued follow-ups without blocking
                            return self.pump_async_events(
                                ev_gen,
                                true,
                                fallback_qpc_us,
                                fallback_dur_us,
                                packets,
                            );
                        }
                    }
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                    Err(_) => break,
                }
            }
            Ok(())
        }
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
                    let is_key = out_sample
                        .GetUINT32(
                            &windows::Win32::Media::MediaFoundation::MFSampleExtension_CleanPoint,
                        )
                        .unwrap_or(0)
                        != 0;

                    packets.push(EncodedVideoPacket {
                        qpc_us: ts_us,
                        duration_us: dur_us,
                        is_keyframe: is_key,
                        data,
                    });
                    Ok(true)
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(false),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    if let Ok(new_type) = mft.GetOutputAvailableType(0, 0) {
                        let _ = mft.SetOutputType(0, &new_type, 0);
                    }
                    Ok(false)
                }
                Err(e) => Err(e.into()),
            }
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

impl Drop for HardwareVideoEncoder {
    fn drop(&mut self) {
        self.flush();
        // Crucial: release MFT, event generator, shutdown IMFActivate, and release DXGI
        // device manager BEFORE MFShutdown() so NVENC/QSV/AMF never deadlock or AV on teardown!
        self.event_gen = None;
        self.mft = None;
        if let Some(act) = self.activate.take() {
            unsafe {
                let _ = act.ShutdownObject();
            }
        }
        self._dxgi_mgr = None;
        unsafe {
            let _ = MFShutdown();
        }
    }
}
