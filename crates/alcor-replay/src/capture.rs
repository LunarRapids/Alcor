use crate::capability::{get_adapter_by_index, get_output_by_indices, SelectedCaptureTarget};
use windows::core::Interface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ_WRITE, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_P010,
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIOutput1, IDXGIOutput5, IDXGIOutput6, IDXGIOutputDuplication, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};

#[derive(Default)]
struct PointerState {
    visible: bool,
    x: i32,
    y: i32,
    cursor_dirty: bool,
    shape_info: DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    shape_buf: Vec<u8>,
}

pub struct DxgiDuplicator {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    dupl: Option<IDXGIOutputDuplication>,
    target: SelectedCaptureTarget,
    pub width: u32,
    pub height: u32,
    pub out_width: u32,
    pub out_height: u32,
    pub max_height: Option<u32>,
    pub is_hdr_display: bool,
    pub native_10bit_pq: bool,
    nv12_pool: Vec<ID3D11Texture2D>,
    nv12_out_views: Vec<ID3D11VideoProcessorOutputView>,
    nv12_cursor: usize,
    /// Clean latest desktop image without cursor overlay (reused when only cursor moves).
    desktop_tex: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    has_desktop_frame: bool,
    /// Working input texture for VideoProcessorBlt (clean desktop + optional cursor composite).
    src_copy_tex: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    /// Tiny reusable staging patch (typically 128x128) for fast hardware cursor compositing.
    cursor_stage: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    pointer: PointerState,
    vp_device: Option<ID3D11VideoDevice>,
    vp_context: Option<ID3D11VideoContext>,
    vp_enum: Option<ID3D11VideoProcessorEnumerator>,
    vp: Option<ID3D11VideoProcessor>,
}

pub enum CaptureStep {
    /// New desktop frame converted into GPU-side NV12/P010 texture ready for zero-copy HW encode.
    Frame(ID3D11Texture2D),
    /// Desktop is completely static (DXGI_ERROR_WAIT_TIMEOUT): zero encoding needed!
    StaticIdle,
    /// Display mode/UAC/session switch occurred; reconnected seamlessly without dropping ring buffer.
    Reconnected,
}

impl DxgiDuplicator {
    pub fn new(
        target: SelectedCaptureTarget,
        native_10bit_pq: bool,
        max_height: Option<u32>,
    ) -> anyhow::Result<Self> {
        let adapter = get_adapter_by_index(target.adapter_index)?;
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or_else(|| anyhow::anyhow!("D3D11CreateDevice returned null"))?;
            let context = context.ok_or_else(|| anyhow::anyhow!("D3D11 context null"))?;
            // Required by Media Foundation IMFDXGIDeviceManager when sharing D3D11 with Async HMFTs
            // (NVIDIA NVENC / Intel QSV / AMD AMF) to prevent concurrent context corruption or deadlocks.
            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }

            let mut s = Self {
                device,
                context,
                dupl: None,
                target,
                width: 0,
                height: 0,
                out_width: 0,
                out_height: 0,
                max_height,
                is_hdr_display: false,
                native_10bit_pq,
                nv12_pool: Vec::new(),
                nv12_out_views: Vec::new(),
                nv12_cursor: 0,
                desktop_tex: None,
                has_desktop_frame: false,
                src_copy_tex: None,
                cursor_stage: None,
                pointer: PointerState::default(),
                vp_device: None,
                vp_context: None,
                vp_enum: None,
                vp: None,
            };
            s.reacquire_duplication()?;
            Ok(s)
        }
    }

    pub fn reacquire_duplication(&mut self) -> anyhow::Result<()> {
        self.dupl = None;
        let output = get_output_by_indices(self.target.adapter_index, self.target.output_index)?;
        unsafe {
            if let Ok(out6) = output.cast::<IDXGIOutput6>() {
                if let Ok(desc1) = out6.GetDesc1() {
                    self.is_hdr_display =
                        desc1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
                }
            }

            let dupl = if let Ok(out5) = output.cast::<IDXGIOutput5>() {
                // Request only formats accepted by D3D11VideoProcessor InputView:
                // - SDR tone-map mode: B8G8R8A8_UNORM lets DWM perform hardware HDR->SDR tone mapping cleanly.
                // - Native 10-bit PQ HDR mode: R10G10B10A2_UNORM (HDR10) with BGRA fallback.
                // Avoid R16G16B16A16_FLOAT which fails CreateVideoProcessorInputView with E_INVALIDARG on RTX 50 series.
                let res = if self.native_10bit_pq {
                    let formats = [DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM];
                    out5.DuplicateOutput1(&self.device, 0, &formats)
                } else {
                    let formats = [DXGI_FORMAT_B8G8R8A8_UNORM];
                    out5.DuplicateOutput1(&self.device, 0, &formats)
                };
                match res {
                    Ok(d) => d,
                    Err(_) => {
                        let out1: IDXGIOutput1 = output.cast()?;
                        out1.DuplicateOutput(&self.device)?
                    }
                }
            } else {
                let out1: IDXGIOutput1 = output.cast()?;
                out1.DuplicateOutput(&self.device)?
            };

            let desc = dupl.GetDesc();
            self.width = desc.ModeDesc.Width;
            self.height = desc.ModeDesc.Height;
            let (ow, oh) = compute_scaled_dimensions(self.width, self.height, self.max_height);
            self.out_width = ow;
            self.out_height = oh;
            self.dupl = Some(dupl);
            self.setup_video_processor()?;
        }
        Ok(())
    }

    fn setup_video_processor(&mut self) -> anyhow::Result<()> {
        unsafe {
            let out_fmt = if self.is_hdr_display && self.native_10bit_pq {
                DXGI_FORMAT_P010
            } else {
                DXGI_FORMAT_NV12
            };

            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: self.out_width,
                Height: self.out_height,
                MipLevels: 1,
                ArraySize: 1,
                Format: out_fmt,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            self.nv12_pool.clear();
            self.nv12_out_views.clear();
            self.desktop_tex = None;
            self.has_desktop_frame = false;
            self.src_copy_tex = None;
            self.cursor_stage = None;
            self.pointer = PointerState::default();
            // 8-texture ring pool ensures Async HW MFTs (NVENC AV1/HEVC/QSV/AMF) holding
            // multiple lookahead/B-frame input surfaces never collide with VideoProcessorBlt.
            for _ in 0..8 {
                let mut tex = None;
                self.device.CreateTexture2D(&tex_desc, None, Some(&mut tex))?;
                if let Some(t) = tex {
                    self.nv12_pool.push(t);
                }
            }
            self.nv12_cursor = 0;

            let vp_dev: ID3D11VideoDevice = self.device.cast()?;
            let vp_ctx: ID3D11VideoContext = self.context.cast()?;

            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                InputWidth: self.width,
                InputHeight: self.height,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                OutputWidth: self.out_width,
                OutputHeight: self.out_height,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let vp_enum = vp_dev.CreateVideoProcessorEnumerator(&content)?;
            let vp = vp_dev.CreateVideoProcessor(&vp_enum, 0)?;

            // Pre-create static OutputViews for the 3-texture NV12/P010 pool (avoids 60 COM allocs/sec!)
            let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPOV {
                        MipSlice: 0,
                    },
                },
            };
            for target in &self.nv12_pool {
                let mut out_view = None;
                vp_dev.CreateVideoProcessorOutputView(target, &vp_enum, &out_desc, Some(&mut out_view))?;
                if let Some(v) = out_view {
                    self.nv12_out_views.push(v);
                }
            }

            // Configure color space: if HDR display + SDR mode, D3D11 VideoProcessor performs
            // hardware HDR->SDR tone mapping automatically inside GPU fixed-function pipe.
            let mut out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE::default();
            // bit 0: Usage=0 (Playback), bit 1: RGB_Range=1 (Studio), bit 2..3: YCbCr_Matrix=1 (BT.709)
            out_cs._bitfield = (1 << 1) | (1 << 2);
            vp_ctx.VideoProcessorSetOutputColorSpace(&vp, &out_cs);
            let _ = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;

            self.vp_device = Some(vp_dev);
            self.vp_context = Some(vp_ctx);
            self.vp_enum = Some(vp_enum);
            self.vp = Some(vp);
        }
        Ok(())
    }

    /// Returns true if a mouse cursor movement/shape change was skipped by FPS pacing
    /// and should be flushed on the next target FPS slot even if the desktop stays static.
    pub fn has_pending_cursor_update(&self) -> bool {
        self.pointer.cursor_dirty && self.has_desktop_frame
    }

    /// Acquires the next desktop frame. When `should_convert` returns `false` (FPS pacing
    /// on 144Hz/165Hz/240Hz displays), releases the DXGI frame immediately without invoking
    /// the GPU VideoProcessorBlt or hardware encoder!
    pub fn acquire_next_frame<F>(
        &mut self,
        timeout_ms: u32,
        mut should_convert: F,
    ) -> anyhow::Result<CaptureStep>
    where
        F: FnMut() -> bool,
    {
        let Some(dupl) = self.dupl.clone() else {
            self.reacquire_duplication()?;
            return Ok(CaptureStep::Reconnected);
        };

        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match dupl.AcquireNextFrame(timeout_ms, &mut info, &mut resource) {
                Ok(()) => {
                    let Some(res) = resource else {
                        let _ = dupl.ReleaseFrame();
                        return Ok(CaptureStep::StaticIdle);
                    };

                    // Always update hardware mouse cursor state (position, visibility, shape)
                    // even when rate-limiting or on cursor-only desktop updates, so replay
                    // faithfully matches what is visible on screen (hidden in FPS mouse-look games,
                    // visible with exact shape on desktop / menus / RTS).
                    let mut cursor_changed = false;
                    if info.LastMouseUpdateTime != 0 {
                        let new_vis = info.PointerPosition.Visible.as_bool();
                        let new_x = info.PointerPosition.Position.x;
                        let new_y = info.PointerPosition.Position.y;
                        if new_vis != self.pointer.visible
                            || (new_vis && (new_x != self.pointer.x || new_y != self.pointer.y))
                        {
                            cursor_changed = true;
                        }
                        self.pointer.visible = new_vis;
                        self.pointer.x = new_x;
                        self.pointer.y = new_y;
                        if info.PointerShapeBufferSize > 0 {
                            let needed = info.PointerShapeBufferSize as usize;
                            if self.pointer.shape_buf.len() < needed {
                                self.pointer.shape_buf.resize(needed, 0);
                            }
                            let mut req = 0u32;
                            let mut shape_info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
                            if dupl
                                .GetFramePointerShape(
                                    info.PointerShapeBufferSize,
                                    self.pointer.shape_buf.as_mut_ptr().cast(),
                                    &mut req,
                                    &mut shape_info,
                                )
                                .is_ok()
                            {
                                self.pointer.shape_buf.truncate(req as usize);
                                self.pointer.shape_info = shape_info;
                                cursor_changed = true;
                            }
                        }
                    }

                    if cursor_changed {
                        self.pointer.cursor_dirty = true;
                    }

                    let desktop_changed =
                        info.LastPresentTime != 0 || info.AccumulatedFrames > 0;
                    if !desktop_changed && (!self.pointer.cursor_dirty || !self.has_desktop_frame) {
                        let _ = dupl.ReleaseFrame();
                        return Ok(CaptureStep::StaticIdle);
                    }
                    // FPS rate limiter: drop excess intermediate frames on high-refresh displays
                    // BEFORE GPU color-space Blt and NVENC encoding!
                    if !should_convert() {
                        let _ = dupl.ReleaseFrame();
                        return Ok(CaptureStep::StaticIdle);
                    }

                    let src_tex: ID3D11Texture2D = res.cast()?;
                    let converted =
                        self.convert_to_encoder_surface(desktop_changed.then_some(&src_tex));
                    let _ = dupl.ReleaseFrame();
                    match converted {
                        Ok(out_tex) => {
                            self.pointer.cursor_dirty = false;
                            Ok(CaptureStep::Frame(out_tex))
                        }
                        Err(e) => Err(e),
                    }
                }
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    if self.pointer.cursor_dirty && self.has_desktop_frame && should_convert() {
                        match self.convert_to_encoder_surface(None) {
                            Ok(out_tex) => {
                                self.pointer.cursor_dirty = false;
                                Ok(CaptureStep::Frame(out_tex))
                            }
                            Err(e) => Err(e),
                        }
                    } else {
                        Ok(CaptureStep::StaticIdle)
                    }
                }
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                    // Seamless reconnect without dropping existing ring buffer!
                    let _ = self.reacquire_duplication();
                    Ok(CaptureStep::Reconnected)
                }
                Err(e) => Err(e.into()),
            }
        }
    }

    fn convert_to_encoder_surface(
        &mut self,
        fresh_src: Option<&ID3D11Texture2D>,
    ) -> anyhow::Result<ID3D11Texture2D> {
        let vp_dev = self
            .vp_device
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("vp_dev missing"))?
            .clone();
        let vp_ctx = self
            .vp_context
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("vp_ctx missing"))?
            .clone();
        let vp_enum = self
            .vp_enum
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("vp_enum missing"))?
            .clone();
        let vp = self
            .vp
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("vp missing"))?
            .clone();
        if self.nv12_pool.is_empty() || self.nv12_out_views.len() != self.nv12_pool.len() {
            return Err(anyhow::anyhow!("nv12_pool empty"));
        }
        let idx = self.nv12_cursor % self.nv12_pool.len();
        self.nv12_cursor = (self.nv12_cursor + 1) % self.nv12_pool.len();
        let target = self.nv12_pool[idx].clone();
        let out_view = self.nv12_out_views[idx].clone();

        unsafe {
            let (frame_w, frame_h, frame_fmt) = if let Some(src) = fresh_src {
                let mut sdesc = D3D11_TEXTURE2D_DESC::default();
                src.GetDesc(&mut sdesc);
                (sdesc.Width, sdesc.Height, sdesc.Format)
            } else if let Some((cw, ch, cf, _)) = &self.desktop_tex {
                (*cw, *ch, *cf)
            } else {
                return Err(anyhow::anyhow!("no desktop surface cached yet"));
            };

            let need_rebuild = match &self.src_copy_tex {
                Some((cw, ch, cf, _, _)) => *cw != frame_w || *ch != frame_h || *cf != frame_fmt,
                None => true,
            };
            if need_rebuild {
                let copy_desc = D3D11_TEXTURE2D_DESC {
                    Width: frame_w,
                    Height: frame_h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: frame_fmt,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut desk_tex = None;
                self.device
                    .CreateTexture2D(&copy_desc, None, Some(&mut desk_tex))?;
                let desk_tex =
                    desk_tex.ok_or_else(|| anyhow::anyhow!("desktop_tex CreateTexture2D null"))?;

                let mut copy_tex = None;
                self.device
                    .CreateTexture2D(&copy_desc, None, Some(&mut copy_tex))?;
                let copy_tex =
                    copy_tex.ok_or_else(|| anyhow::anyhow!("src_copy_tex CreateTexture2D null"))?;
                let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: 0,
                        },
                    },
                };
                let mut in_view = None;
                vp_dev.CreateVideoProcessorInputView(
                    &copy_tex,
                    &vp_enum,
                    &in_desc,
                    Some(&mut in_view),
                )?;
                let in_view =
                    in_view.ok_or_else(|| anyhow::anyhow!("CreateVideoProcessorInputView null"))?;
                self.desktop_tex = Some((frame_w, frame_h, frame_fmt, desk_tex));
                self.src_copy_tex = Some((frame_w, frame_h, frame_fmt, copy_tex, in_view));
                self.cursor_stage = None;
            }

            let desk_tex = self
                .desktop_tex
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("desktop_tex missing"))?
                .3
                .clone();
            let (copy_tex, in_view) = {
                let entry = self
                    .src_copy_tex
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("src_copy_tex missing"))?;
                (entry.3.clone(), entry.4.clone())
            };

            let draw_cursor = self.pointer.visible && !self.pointer.shape_buf.is_empty();
            if let Some(src) = fresh_src {
                if draw_cursor {
                    // Keep clean desktop copy so subsequent cursor-only moves on a static desktop
                    // don't ghost old cursor trails, then composite cursor onto copy_tex.
                    self.context.CopyResource(&desk_tex, src);
                    self.has_desktop_frame = true;
                    self.context.CopyResource(&copy_tex, &desk_tex);
                    self.composite_pointer_onto(&desk_tex, &copy_tex, frame_w, frame_h, frame_fmt);
                } else {
                    // Fast path for 3D/FPS games with hidden cursor: single GPU CopyResource
                    // (halves 4K VRAM bandwidth) and zero cursor staging work.
                    self.context.CopyResource(&copy_tex, src);
                    self.has_desktop_frame = false;
                }
            } else {
                // Cursor-only update over static desktop: reuse clean desktop copy.
                self.context.CopyResource(&copy_tex, &desk_tex);
                if draw_cursor {
                    self.composite_pointer_onto(&desk_tex, &copy_tex, frame_w, frame_h, frame_fmt);
                }
            }

            let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(in_view)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            }];

            let res = vp_ctx.VideoProcessorBlt(&vp, &out_view, 0, &streams);
            let _ = std::mem::ManuallyDrop::take(&mut streams[0].pInputSurface);
            res?;
            self.context.Flush();
            Ok(target)
        }
    }

    /// Composites the small DXGI cursor bitmap (typically 32×32) onto `dst_tex` via a tiny
    /// reusable staging patch (< 5 µs, zero full-frame CPU readback). Supports monochrome
    /// (AND+XOR I-beam), 32-bit color alpha, and masked color cursors on both BGRA8 & HDR10.
    unsafe fn composite_pointer_onto(
        &mut self,
        clean_src: &ID3D11Texture2D,
        dst_tex: &ID3D11Texture2D,
        frame_w: u32,
        frame_h: u32,
        fmt: DXGI_FORMAT,
    ) {
        if fmt != DXGI_FORMAT_B8G8R8A8_UNORM && fmt != DXGI_FORMAT_R10G10B10A2_UNORM {
            return;
        }
        let info = self.pointer.shape_info;
        let shape_type = info.Type;
        let shape_w = info.Width as i32;
        let shape_h = if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
            (info.Height / 2) as i32
        } else {
            info.Height as i32
        };
        if shape_w <= 0 || shape_h <= 0 || info.Pitch == 0 {
            return;
        }

        let px = self.pointer.x;
        let py = self.pointer.y;
        let clip_x0 = px.max(0);
        let clip_y0 = py.max(0);
        let clip_x1 = (px + shape_w).min(frame_w as i32);
        let clip_y1 = (py + shape_h).min(frame_h as i32);
        if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
            return;
        }
        let clip_w = (clip_x1 - clip_x0) as u32;
        let clip_h = (clip_y1 - clip_y0) as u32;
        let src_off_x = (clip_x0 - px) as usize;
        let src_off_y = (clip_y0 - py) as usize;

        // Ensure tiny staging patch covers cursor dimensions
        let need_stage = match &self.cursor_stage {
            Some((sw, sh, sf, _)) => *sw < clip_w || *sh < clip_h || *sf != fmt,
            None => true,
        };
        if need_stage {
            let sw = clip_w.max(128);
            let sh = clip_h.max(128);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: sw,
                Height: sh,
                MipLevels: 1,
                ArraySize: 1,
                Format: fmt,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: (D3D11_CPU_ACCESS_READ.0 | D3D11_CPU_ACCESS_WRITE.0) as u32,
                MiscFlags: 0,
            };
            let mut tex = None;
            if unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) }.is_err() {
                return;
            }
            let Some(tex) = tex else { return };
            self.cursor_stage = Some((sw, sh, fmt, tex));
        }
        let Some((_, _, _, stage)) = self.cursor_stage.as_ref() else {
            return;
        };

        let src_box = D3D11_BOX {
            left: clip_x0 as u32,
            top: clip_y0 as u32,
            front: 0,
            right: clip_x1 as u32,
            bottom: clip_y1 as u32,
            back: 1,
        };
        unsafe {
            self.context
                .CopySubresourceRegion(stage, 0, 0, 0, 0, clean_src, 0, Some(&src_box));
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if unsafe {
            self.context
                .Map(stage, 0, D3D11_MAP_READ_WRITE, 0, Some(&mut mapped))
        }
        .is_err()
        {
            return;
        }

        let row_pitch = mapped.RowPitch as usize;
        let base_ptr = mapped.pData as *mut u8;
        let shape_pitch = info.Pitch as usize;
        let buf = &self.pointer.shape_buf;
        let is_hdr10 = fmt == DXGI_FORMAT_R10G10B10A2_UNORM;

        for y in 0..clip_h as usize {
            let cy = src_off_y + y;
            let dst_row = unsafe { base_ptr.add(y * row_pitch) };
            for x in 0..clip_w as usize {
                let cx = src_off_x + x;
                let px_ptr = unsafe { dst_row.add(x * 4) };
                let (bg_b, bg_g, bg_r) = unsafe { read_bg_bgr(px_ptr, is_hdr10) };

                if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
                    let and_idx = cy * shape_pitch + (cx >> 3);
                    let xor_idx = (cy + shape_h as usize) * shape_pitch + (cx >> 3);
                    if xor_idx >= buf.len() {
                        continue;
                    }
                    let mask = 0x80u8 >> (cx & 7);
                    let and_bit = (buf[and_idx] & mask) != 0;
                    let xor_bit = (buf[xor_idx] & mask) != 0;
                    match (and_bit, xor_bit) {
                        (true, false) => {} // transparent
                        (false, false) => unsafe { write_bg_bgr(px_ptr, is_hdr10, 0, 0, 0) },
                        (false, true) => unsafe { write_bg_bgr(px_ptr, is_hdr10, 255, 255, 255) },
                        (true, true) => unsafe {
                            write_bg_bgr(px_ptr, is_hdr10, 255 - bg_b, 255 - bg_g, 255 - bg_r)
                        },
                    }
                } else if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 {
                    let idx = cy * shape_pitch + cx * 4;
                    if idx + 3 >= buf.len() {
                        continue;
                    }
                    let cb = buf[idx];
                    let cg = buf[idx + 1];
                    let cr = buf[idx + 2];
                    let ca = buf[idx + 3];
                    if ca == 0 {
                        continue;
                    } else if ca == 255 {
                        unsafe { write_bg_bgr(px_ptr, is_hdr10, cb, cg, cr) };
                    } else {
                        let inv = (255 - ca) as u16;
                        // DXGI color cursors are premultiplied BGRA (DWM composition order)
                        let ob = cb.saturating_add(((bg_b as u16 * inv) / 255) as u8);
                        let og = cg.saturating_add(((bg_g as u16 * inv) / 255) as u8);
                        let or = cr.saturating_add(((bg_r as u16 * inv) / 255) as u8);
                        unsafe { write_bg_bgr(px_ptr, is_hdr10, ob, og, or) };
                    }
                } else if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32 {
                    let idx = cy * shape_pitch + cx * 4;
                    if idx + 3 >= buf.len() {
                        continue;
                    }
                    let cb = buf[idx];
                    let cg = buf[idx + 1];
                    let cr = buf[idx + 2];
                    let ca = buf[idx + 3];
                    if ca == 0 {
                        unsafe { write_bg_bgr(px_ptr, is_hdr10, cb, cg, cr) };
                    } else {
                        unsafe {
                            write_bg_bgr(px_ptr, is_hdr10, bg_b ^ cb, bg_g ^ cg, bg_r ^ cr)
                        };
                    }
                }
            }
        }

        unsafe {
            self.context.Unmap(stage, 0);
            let stage_box = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: clip_w,
                bottom: clip_h,
                back: 1,
            };
            self.context.CopySubresourceRegion(
                dst_tex,
                0,
                clip_x0 as u32,
                clip_y0 as u32,
                0,
                stage,
                0,
                Some(&stage_box),
            );
        }
    }
}

#[inline]
unsafe fn read_bg_bgr(ptr: *const u8, is_hdr10: bool) -> (u8, u8, u8) {
    if !is_hdr10 {
        unsafe { (*ptr, *ptr.add(1), *ptr.add(2)) }
    } else {
        let v = unsafe { *(ptr as *const u32) };
        let r = ((v & 0x3FF) >> 2) as u8;
        let g = (((v >> 10) & 0x3FF) >> 2) as u8;
        let b = (((v >> 20) & 0x3FF) >> 2) as u8;
        (b, g, r)
    }
}

#[inline]
unsafe fn write_bg_bgr(ptr: *mut u8, is_hdr10: bool, b: u8, g: u8, r: u8) {
    if !is_hdr10 {
        unsafe {
            *ptr = b;
            *ptr.add(1) = g;
            *ptr.add(2) = r;
            *ptr.add(3) = 255;
        }
    } else {
        let r10 = ((r as u32) << 2) | ((r as u32) >> 6);
        let g10 = ((g as u32) << 2) | ((g as u32) >> 6);
        let b10 = ((b as u32) << 2) | ((b as u32) >> 6);
        let packed = r10 | (g10 << 10) | (b10 << 20) | (3u32 << 30);
        unsafe {
            *(ptr as *mut u32) = packed;
        }
    }
}

fn compute_scaled_dimensions(src_w: u32, src_h: u32, max_h: Option<u32>) -> (u32, u32) {
    let Some(cap_h) = max_h else {
        return (src_w & !1, src_h & !1);
    };
    if src_h <= cap_h || src_h == 0 {
        return (src_w & !1, src_h & !1);
    }
    let scale = cap_h as f64 / src_h as f64;
    let out_w = ((src_w as f64 * scale).round() as u32 & !1).max(320);
    let out_h = (cap_h & !1).max(240);
    (out_w, out_h)
}
