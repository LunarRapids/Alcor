use crate::capability::{
    SelectedCaptureTarget, get_adapter_by_index, get_output_by_device_name, get_output_by_indices,
};
use libloading::Library;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_BUFFER_DESC, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VIEWPORT, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Buffer, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, ID3D11VideoContext,
    ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_P010,
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180,
    DXGI_MODE_ROTATION_ROTATE270, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_INVALID_CALL, DXGI_ERROR_SESSION_DISCONNECTED,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
    IDXGIOutput1, IDXGIOutput5, IDXGIOutput6, IDXGIOutputDuplication,
};
use windows::core::Interface;

const CURSOR_HLSL: &str = r#"
Texture2D<float4> g_bg : register(t0);
Texture2D<float4> g_cur : register(t1);

cbuffer CursorParams : register(b0) {
    int2 dst_origin;
    int2 src_origin;
    uint mode;
    uint is_hdr10;
    uint2 _pad;
};

float4 vs_main(uint vid : SV_VertexID) : SV_Position {
    float x = (vid & 1u) ? 1.0 : -1.0;
    float y = (vid & 2u) ? -1.0 : 1.0;
    return float4(x, y, 0.0, 1.0);
}

float3 sdr_to_target(float3 c) {
    // In native 10-bit PQ HDR10 (R10G10B10A2), map SDR cursor white to ~250 nits PQ (~0.58)
    // instead of blinding 10,000-nit full code value 1.0.
    return (is_hdr10 != 0u) ? (saturate(c) * 0.58) : saturate(c);
}

float4 ps_main(float4 sv_pos : SV_Position) : SV_Target {
    int2 px = int2(sv_pos.xy);
    int2 cpx = (px - dst_origin) + src_origin;
    float4 bg = g_bg.Load(int3(px, 0));
    float4 cur = g_cur.Load(int3(cpx, 0));

    if (mode == 0u) {
        // Handle both premultiplied and straight-alpha Windows color cursors cleanly without halos.
        float3 fg = sdr_to_target(cur.rgb);
        float max_c = max(cur.r, max(cur.g, cur.b));
        float3 rgb = (max_c > cur.a + 0.01)
            ? lerp(bg.rgb, fg, cur.a)
            : saturate(fg + bg.rgb * (1.0 - cur.a));
        return float4(rgb, 1.0);
    } else if (mode == 1u) {
        // Masked color cursor: alpha == 0 replaces, alpha != 0 XORs with background
        if (cur.a < 0.5) {
            return float4(sdr_to_target(cur.rgb), 1.0);
        }
        uint3 b8 = uint3(round(saturate(bg.rgb) * 255.0));
        uint3 c8 = uint3(round(saturate(cur.rgb) * 255.0));
        return float4(float3(b8 ^ c8) / 255.0, 1.0);
    } else {
        // Monochrome cursor packed in BGRA8: R=and, G=xor
        bool and_bit = cur.r > 0.5;
        bool xor_bit = cur.g > 0.5;
        if (and_bit && !xor_bit) {
            return float4(bg.rgb, 1.0);
        } else if (!and_bit && !xor_bit) {
            return float4(0.0, 0.0, 0.0, 1.0);
        } else if (!and_bit && xor_bit) {
            float3 w = sdr_to_target(float3(1.0, 1.0, 1.0));
            return float4(w, 1.0);
        } else {
            // In HDR10 PQ mode, cap monochrome XOR inversion at PQ SDR white (~0.58) so an
            // inverted I-beam cursor over black never flashes at 10,000-nit peak luminance.
            if (is_hdr10 != 0u) {
                float3 lim = sdr_to_target(float3(1.0, 1.0, 1.0));
                return float4(abs(lim - saturate(bg.rgb)), 1.0);
            }
            return float4(1.0 - saturate(bg.rgb), 1.0);
        }
    }
}
"#;

const ROTATE_HLSL: &str = r#"
Texture2D<float4> g_raw : register(t0);

cbuffer RotateParams : register(b0) {
    uint raw_w;
    uint raw_h;
    uint rot_mode;
    uint _pad;
};

float4 vs_main(uint vid : SV_VertexID) : SV_Position {
    float x = (vid & 1u) ? 1.0 : -1.0;
    float y = (vid & 2u) ? -1.0 : 1.0;
    return float4(x, y, 0.0, 1.0);
}

float4 ps_rotate(float4 sv_pos : SV_Position) : SV_Target {
    int2 dst = int2(sv_pos.xy);
    int2 src;
    if (rot_mode == 1u) {
        // 90 deg CW: oriented (raw_h x raw_w) <- raw (raw_w x raw_h)
        src = int2(dst.y, int(raw_h) - 1 - dst.x);
    } else if (rot_mode == 2u) {
        // 180 deg
        src = int2(int(raw_w) - 1 - dst.x, int(raw_h) - 1 - dst.y);
    } else if (rot_mode == 3u) {
        // 270 deg CW (90 deg CCW)
        src = int2(int(raw_w) - 1 - dst.y, dst.x);
    } else {
        src = dst;
    }
    return g_raw.Load(int3(src, 0));
}
"#;

#[repr(C)]
struct RotateParamsCBuffer {
    raw_w: u32,
    raw_h: u32,
    rot_mode: u32,
    _pad: u32,
}

#[repr(C)]
struct CursorParamsCBuffer {
    dst_origin: [i32; 2],
    src_origin: [i32; 2],
    mode: u32,
    is_hdr10: u32,
    _pad: [u32; 2],
}

type D3DCompileFn = unsafe extern "system" fn(
    p_src_data: *const u8,
    src_data_size: usize,
    p_source_name: *const u8,
    p_defines: *const core::ffi::c_void,
    p_include: *const core::ffi::c_void,
    p_entrypoint: *const u8,
    p_target: *const u8,
    flags1: u32,
    flags2: u32,
    pp_code: *mut Option<ID3DBlob>,
    pp_error_msgs: *mut Option<ID3DBlob>,
) -> windows::core::HRESULT;

/// Pure-GPU cursor overlay compositor.
/// Uploads cursor pixels ONLY when the cursor shape changes (write-only `UpdateSubresource`),
/// and composites the cursor onto the target surface via a 4-vertex pixel-shader quad scoped
/// to the cursor bounding box. Zero `D3D11_USAGE_STAGING`, zero `Map()`, zero GPU-CPU stall.
struct GpuCursorCompositor {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    rotate_ps: ID3D11PixelShader,
    rotate_cb: ID3D11Buffer,
    cursor_tex: Option<(u32, u32, ID3D11Texture2D, ID3D11ShaderResourceView)>,
    cursor_mode: u32,
    cursor_w: i32,
    cursor_h: i32,
    upload_scratch: Vec<u8>,
}

impl GpuCursorCompositor {
    fn new(device: &ID3D11Device) -> Option<Self> {
        unsafe {
            let lib = Library::new("d3dcompiler_47.dll").ok()?;
            let compile: libloading::Symbol<D3DCompileFn> = lib.get(b"D3DCompile\0").ok()?;

            let compile_stage = |src: &str, entry: &[u8], target: &[u8]| -> Option<Vec<u8>> {
                let mut code: Option<ID3DBlob> = None;
                let mut err: Option<ID3DBlob> = None;
                let hr = compile(
                    src.as_ptr(),
                    src.len(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    entry.as_ptr(),
                    target.as_ptr(),
                    1 << 15, // D3DCOMPILE_OPTIMIZATION_LEVEL3
                    0,
                    &mut code,
                    &mut err,
                );
                if hr.is_err() {
                    if let Some(e) = err {
                        let msg = std::slice::from_raw_parts(
                            e.GetBufferPointer() as *const u8,
                            e.GetBufferSize(),
                        );
                        log::warn!(
                            "GPU cursor/rotate shader compile error: {}",
                            String::from_utf8_lossy(msg)
                        );
                    }
                    return None;
                }
                let blob = code?;
                let slice = std::slice::from_raw_parts(
                    blob.GetBufferPointer() as *const u8,
                    blob.GetBufferSize(),
                );
                Some(slice.to_vec())
            };

            let vs_bytes = compile_stage(CURSOR_HLSL, b"vs_main\0", b"vs_4_0\0")?;
            let ps_bytes = compile_stage(CURSOR_HLSL, b"ps_main\0", b"ps_4_0\0")?;
            let rot_ps_bytes = compile_stage(ROTATE_HLSL, b"ps_rotate\0", b"ps_4_0\0")?;

            let mut vs = None;
            device
                .CreateVertexShader(&vs_bytes, None, Some(&mut vs))
                .ok()?;
            let mut ps = None;
            device
                .CreatePixelShader(&ps_bytes, None, Some(&mut ps))
                .ok()?;
            let mut rotate_ps = None;
            device
                .CreatePixelShader(&rot_ps_bytes, None, Some(&mut rotate_ps))
                .ok()?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<CursorParamsCBuffer>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let mut cb = None;
            device.CreateBuffer(&cb_desc, None, Some(&mut cb)).ok()?;

            let rot_cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<RotateParamsCBuffer>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let mut rotate_cb = None;
            device
                .CreateBuffer(&rot_cb_desc, None, Some(&mut rotate_cb))
                .ok()?;

            Some(Self {
                vs: vs?,
                ps: ps?,
                cb: cb?,
                rotate_ps: rotate_ps?,
                rotate_cb: rotate_cb?,
                cursor_tex: None,
                cursor_mode: 0,
                cursor_w: 0,
                cursor_h: 0,
                upload_scratch: Vec::new(),
            })
        }
    }

    /// Rotates a raw DXGI panel texture (`raw_w x raw_h`) on GPU into an upright target
    /// (`dst_w x dst_h`) in a single exact-texel pixel shader pass (SDR and 10-bit HDR10).
    #[allow(clippy::too_many_arguments)]
    unsafe fn rotate_into(
        &self,
        context: &ID3D11DeviceContext,
        raw_srv: &ID3D11ShaderResourceView,
        dst_rtv: &ID3D11RenderTargetView,
        raw_w: u32,
        raw_h: u32,
        dst_w: u32,
        dst_h: u32,
        rot_mode: u32,
    ) {
        let params = RotateParamsCBuffer {
            raw_w,
            raw_h,
            rot_mode,
            _pad: 0,
        };
        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: dst_w as f32,
            Height: dst_h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            context.UpdateSubresource(
                &self.rotate_cb,
                0,
                None,
                (&params as *const RotateParamsCBuffer).cast(),
                0,
                0,
            );
            context.OMSetRenderTargets(Some(&[Some(dst_rtv.clone())]), None);
            context.RSSetViewports(Some(&[vp]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.IASetInputLayout(None);
            context.VSSetShader(&self.vs, None);
            context.PSSetShader(&self.rotate_ps, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.rotate_cb.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(raw_srv.clone())]));
            context.OMSetBlendState(None, None, 0xFFFF_FFFF);
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
    }

    /// Uploads a newly acquired DXGI cursor shape into a small GPU BGRA8 texture (write-only).
    unsafe fn upload_shape(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
        raw: &[u8],
    ) {
        let shape_type = info.Type;
        let w = info.Width as i32;
        let h = if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
            (info.Height / 2) as i32
        } else {
            info.Height as i32
        };
        if w <= 0 || h <= 0 || info.Pitch == 0 {
            self.cursor_w = 0;
            self.cursor_h = 0;
            return;
        }
        let wu = w as u32;
        let hu = h as u32;

        let need_alloc = match &self.cursor_tex {
            Some((tw, th, _, _)) => *tw < wu || *th < hu,
            None => true,
        };
        if need_alloc {
            let tw = wu.max(128);
            let th = hu.max(128);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: tw,
                Height: th,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            if unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.is_err() {
                return;
            }
            let Some(tex) = tex else { return };
            let mut srv = None;
            if unsafe { device.CreateShaderResourceView(&tex, None, Some(&mut srv)) }.is_err() {
                return;
            }
            let Some(srv) = srv else { return };
            self.cursor_tex = Some((tw, th, tex, srv));
        }

        let row_bytes = (wu as usize) * 4;
        self.upload_scratch.resize(row_bytes * (hu as usize), 0);
        let pitch = info.Pitch as usize;

        if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
            self.cursor_mode = 2;
            // Pack AND bit into R (byte 2 in BGRA8) and XOR bit into G (byte 1 in BGRA8).
            for y in 0..hu as usize {
                for x in 0..wu as usize {
                    let and_idx = y * pitch + (x >> 3);
                    let xor_idx = (y + hu as usize) * pitch + (x >> 3);
                    let mask = 0x80u8 >> (x & 7);
                    let and_bit = and_idx < raw.len() && (raw[and_idx] & mask) != 0;
                    let xor_bit = xor_idx < raw.len() && (raw[xor_idx] & mask) != 0;
                    let dst = y * row_bytes + x * 4;
                    self.upload_scratch[dst] = 0; // B
                    self.upload_scratch[dst + 1] = if xor_bit { 255 } else { 0 }; // G = xor
                    self.upload_scratch[dst + 2] = if and_bit { 255 } else { 0 }; // R = and
                    self.upload_scratch[dst + 3] = 255; // A
                }
            }
        } else {
            self.cursor_mode =
                if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32 {
                    1
                } else {
                    0
                };
            for y in 0..hu as usize {
                let src_off = y * pitch;
                let dst_off = y * row_bytes;
                let copy_len = row_bytes.min(raw.len().saturating_sub(src_off));
                if copy_len > 0 {
                    self.upload_scratch[dst_off..dst_off + copy_len]
                        .copy_from_slice(&raw[src_off..src_off + copy_len]);
                }
            }
        }

        if let Some((_, _, ref tex, _)) = self.cursor_tex {
            let dst_box = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: wu,
                bottom: hu,
                back: 1,
            };
            unsafe {
                context.UpdateSubresource(
                    tex,
                    0,
                    Some(&dst_box),
                    self.upload_scratch.as_ptr().cast(),
                    row_bytes as u32,
                    0,
                );
            }
            self.cursor_w = w;
            self.cursor_h = h;
        }
    }

    /// Draws the cursor quad directly on GPU into `dst_rtv` reading background from `bg_srv`.
    /// Returns the drawn pixel rect `(left, top, right, bottom)` for fast dirty-rect restore.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw(
        &self,
        context: &ID3D11DeviceContext,
        bg_srv: &ID3D11ShaderResourceView,
        dst_rtv: &ID3D11RenderTargetView,
        frame_w: u32,
        frame_h: u32,
        px: i32,
        py: i32,
        is_hdr10: bool,
    ) -> Option<(u32, u32, u32, u32)> {
        if self.cursor_w <= 0 || self.cursor_h <= 0 {
            return None;
        }
        let Some((_, _, _, ref cur_srv)) = self.cursor_tex else {
            return None;
        };

        let clip_x0 = px.max(0);
        let clip_y0 = py.max(0);
        let clip_x1 = (px + self.cursor_w).min(frame_w as i32);
        let clip_y1 = (py + self.cursor_h).min(frame_h as i32);
        if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
            return None;
        }

        let params = CursorParamsCBuffer {
            dst_origin: [clip_x0, clip_y0],
            src_origin: [clip_x0 - px, clip_y0 - py],
            mode: self.cursor_mode,
            is_hdr10: is_hdr10 as u32,
            _pad: [0; 2],
        };
        let vp = D3D11_VIEWPORT {
            TopLeftX: clip_x0 as f32,
            TopLeftY: clip_y0 as f32,
            Width: (clip_x1 - clip_x0) as f32,
            Height: (clip_y1 - clip_y0) as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };

        unsafe {
            context.UpdateSubresource(
                &self.cb,
                0,
                None,
                (&params as *const CursorParamsCBuffer).cast(),
                0,
                0,
            );
            context.OMSetRenderTargets(Some(&[Some(dst_rtv.clone())]), None);
            context.RSSetViewports(Some(&[vp]));
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vs, None);
            context.PSSetShader(&self.ps, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(bg_srv.clone()), Some(cur_srv.clone())]));
            context.Draw(4, 0);
            // Unbind RTV and SRVs immediately so D3D11VideoProcessor can bind copy_tex cleanly.
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.OMSetRenderTargets(Some(&[None]), None);
        }
        Some((
            clip_x0 as u32,
            clip_y0 as u32,
            clip_x1 as u32,
            clip_y1 as u32,
        ))
    }
}

#[derive(Default)]
struct PointerState {
    visible: bool,
    x: i32,
    y: i32,
    cursor_dirty: bool,
    has_shape: bool,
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
    /// Display clockwise rotation needed to turn raw DXGI panel buffer upright:
    /// 0 = identity, 1 = 90 deg CW, 2 = 180 deg, 3 = 270 deg CW.
    pub rotation: u32,
    pub max_height: Option<u32>,
    pub target_fps: u32,
    pub is_hdr_display: bool,
    pub native_10bit_pq: bool,
    pub capture_cursor: bool,
    nv12_pool: Vec<ID3D11Texture2D>,
    nv12_out_views: Vec<ID3D11VideoProcessorOutputView>,
    nv12_cursor: usize,
    last_encoded_surface: Option<ID3D11Texture2D>,
    /// Unrotated raw DXGI staging texture (allocated ONLY when `rotation != 0`).
    raw_tex: Option<(
        u32,
        u32,
        DXGI_FORMAT,
        ID3D11Texture2D,
        ID3D11ShaderResourceView,
    )>,
    /// Clean latest upright desktop image without cursor overlay (reused when only cursor moves).
    desktop_tex: Option<(
        u32,
        u32,
        DXGI_FORMAT,
        ID3D11Texture2D,
        ID3D11ShaderResourceView,
        ID3D11RenderTargetView,
    )>,
    has_desktop_frame: bool,
    /// Working input texture for VideoProcessorBlt (clean desktop + optional GPU cursor composite).
    src_copy_tex: Option<(
        u32,
        u32,
        DXGI_FORMAT,
        ID3D11Texture2D,
        ID3D11RenderTargetView,
        ID3D11VideoProcessorInputView,
    )>,
    cursor_gpu: Option<GpuCursorCompositor>,
    /// Previously drawn cursor rect on `src_copy_tex` so cursor-only moves restore just ~4 KB
    /// via `CopySubresourceRegion` instead of copying an entire 4K texture.
    prev_cursor_rect: Option<(u32, u32, u32, u32)>,
    pointer: PointerState,
    vp_device: Option<ID3D11VideoDevice>,
    vp_context: Option<ID3D11VideoContext>,
    vp_enum: Option<ID3D11VideoProcessorEnumerator>,
    vp: Option<ID3D11VideoProcessor>,
}

pub enum CaptureStep {
    /// New desktop or cursor frame converted into GPU-side NV12/P010 texture ready for zero-copy HW encode.
    Frame {
        texture: ID3D11Texture2D,
        /// True when a new desktop frame or cursor move arrived from DXGI (false on static timeout).
        desktop_updated: bool,
    },
    /// Desktop is static (DXGI_ERROR_WAIT_TIMEOUT).
    StaticIdle,
    /// Display mode/UAC/session switch occurred; reconnected seamlessly without dropping ring buffer.
    Reconnected,
}

impl DxgiDuplicator {
    pub fn new(
        target: SelectedCaptureTarget,
        native_10bit_pq: bool,
        max_height: Option<u32>,
        target_fps: u32,
        capture_cursor: bool,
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
            let device =
                device.ok_or_else(|| anyhow::anyhow!("D3D11CreateDevice returned null"))?;
            let context = context.ok_or_else(|| anyhow::anyhow!("D3D11 context null"))?;
            // Required by Media Foundation IMFDXGIDeviceManager when sharing D3D11 with Async HMFTs
            // (NVIDIA NVENC / Intel QSV / AMD AMF) to prevent concurrent context corruption or deadlocks.
            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }

            let cursor_gpu = GpuCursorCompositor::new(&device);
            let mut s = Self {
                device,
                context,
                dupl: None,
                target,
                width: 0,
                height: 0,
                out_width: 0,
                out_height: 0,
                rotation: 0,
                max_height,
                target_fps: target_fps.clamp(15, 120),
                is_hdr_display: false,
                native_10bit_pq,
                capture_cursor,
                nv12_pool: Vec::new(),
                nv12_out_views: Vec::new(),
                nv12_cursor: 0,
                last_encoded_surface: None,
                raw_tex: None,
                desktop_tex: None,
                has_desktop_frame: false,
                src_copy_tex: None,
                cursor_gpu,
                prev_cursor_rect: None,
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
        // Look up the originally captured monitor by stable `(adapter_luid, device_name)` first
        // so switching the Windows primary display NEVER silently swaps our capture target.
        let output = if !self.target.device_name.is_empty() {
            match get_output_by_device_name(self.target.adapter_luid, &self.target.device_name) {
                Ok((out, a_idx, o_idx)) => {
                    self.target.adapter_index = a_idx;
                    self.target.output_index = o_idx;
                    out
                }
                Err(_) => {
                    get_output_by_indices(self.target.adapter_index, self.target.output_index)?
                }
            }
        } else {
            get_output_by_indices(self.target.adapter_index, self.target.output_index)?
        };
        unsafe {
            let prev_dims = (
                self.width,
                self.height,
                self.out_width,
                self.out_height,
                self.rotation,
                self.is_hdr_display,
            );
            let (desk_w, desk_h) = output
                .GetDesc()
                .map(|od| {
                    (
                        (od.DesktopCoordinates.right - od.DesktopCoordinates.left).unsigned_abs(),
                        (od.DesktopCoordinates.bottom - od.DesktopCoordinates.top).unsigned_abs(),
                    )
                })
                .unwrap_or((0, 0));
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
            let raw_w = desc.ModeDesc.Width;
            let raw_h = desc.ModeDesc.Height;
            let rot_code = match desc.Rotation {
                DXGI_MODE_ROTATION_ROTATE90 => 1u32,
                DXGI_MODE_ROTATION_ROTATE180 => 2u32,
                DXGI_MODE_ROTATION_ROTATE270 => 3u32,
                _ => 0u32,
            };
            // Always use `DesktopCoordinates` as the authoritative upright desktop size and
            // preserve `desc.Rotation`: on Windows 10/11, `dupl.GetDesc().ModeDesc` often
            // reports the post-rotation desktop size (matching `DesktopCoordinates`) even while
            // `AcquireNextFrame()` still delivers an unrotated panel-oriented GPU texture!
            // `stage_desktop_copy()` checks the actual acquired `src_tex` dimensions to decide
            // whether GPU rotation is needed.
            let (oriented_w, oriented_h) = if desk_w > 0 && desk_h > 0 {
                (desk_w, desk_h)
            } else if rot_code == 1 || rot_code == 3 {
                (raw_h, raw_w)
            } else {
                (raw_w, raw_h)
            };
            self.rotation = rot_code;
            self.width = oriented_w;
            self.height = oriented_h;
            let (ow, oh) = compute_scaled_dimensions(self.width, self.height, self.max_height);
            self.out_width = ow;
            self.out_height = oh;
            self.dupl = Some(dupl);
            let new_dims = (
                self.width,
                self.height,
                self.out_width,
                self.out_height,
                self.rotation,
                self.is_hdr_display,
            );
            // Reuse existing 12-texture NV12 pool & VideoProcessor on same-resolution Alt+Tab/UAC reconnects.
            if self.vp.is_none() || self.nv12_pool.is_empty() || new_dims != prev_dims {
                self.setup_video_processor()?;
            } else {
                self.has_desktop_frame = false;
                self.prev_cursor_rect = None;
                self.pointer.cursor_dirty = false;
            }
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
            self.last_encoded_surface = None;
            self.raw_tex = None;
            self.desktop_tex = None;
            self.has_desktop_frame = false;
            self.src_copy_tex = None;
            self.prev_cursor_rect = None;
            self.pointer = PointerState::default();
            // Size NV12/P010 ring pool to target FPS: cuts 4K/HDR VRAM footprint by 33%-50%
            // at 30/60 FPS while keeping full 12-surface headroom for 120 FPS async HW encoders.
            let pool_len = if self.target_fps <= 30 {
                6
            } else if self.target_fps <= 60 {
                8
            } else {
                12
            };
            for _ in 0..pool_len {
                let mut tex = None;
                self.device
                    .CreateTexture2D(&tex_desc, None, Some(&mut tex))?;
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
                    Numerator: self.target_fps,
                    Denominator: 1,
                },
                InputWidth: self.width,
                InputHeight: self.height,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: self.target_fps,
                    Denominator: 1,
                },
                OutputWidth: self.out_width,
                OutputHeight: self.out_height,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let vp_enum = vp_dev.CreateVideoProcessorEnumerator(&content)?;
            let vp = vp_dev.CreateVideoProcessor(&vp_enum, 0)?;
            // Disable driver auto-enhancement filters so crisp game/desktop pixels stay untouched.
            vp_ctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);

            let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous:
                    windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPOV {
                            MipSlice: 0,
                        },
                    },
            };
            for target in &self.nv12_pool {
                let mut out_view = None;
                vp_dev.CreateVideoProcessorOutputView(
                    target,
                    &vp_enum,
                    &out_desc,
                    Some(&mut out_view),
                )?;
                if let Some(v) = out_view {
                    self.nv12_out_views.push(v);
                }
            }

            let is_pq_hdr = self.is_hdr_display && self.native_10bit_pq;
            if let Ok(vp_ctx1) = vp_ctx.cast::<ID3D11VideoContext1>() {
                if is_pq_hdr {
                    vp_ctx1.VideoProcessorSetStreamColorSpace1(
                        &vp,
                        0,
                        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
                    );
                    vp_ctx1.VideoProcessorSetOutputColorSpace1(
                        &vp,
                        DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
                    );
                } else {
                    vp_ctx1.VideoProcessorSetStreamColorSpace1(
                        &vp,
                        0,
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    );
                    vp_ctx1.VideoProcessorSetOutputColorSpace1(
                        &vp,
                        DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    );
                }
            } else {
                let mut out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE::default();
                // RGB_Range=1 (Studio), YCbCr_Matrix=1 (BT.709), Nominal_Range=1 (16-235)
                out_cs._bitfield = (1 << 1) | (1 << 2) | (1 << 4);
                vp_ctx.VideoProcessorSetOutputColorSpace(&vp, &out_cs);
            }

            self.vp_device = Some(vp_dev);
            self.vp_context = Some(vp_ctx);
            self.vp_enum = Some(vp_enum);
            self.vp = Some(vp);
        }
        Ok(())
    }

    /// Returns the most recently converted NV12/P010 texture so CFR pacing or 1fps
    /// idle keepalive can re-submit a zero-cost duplicate frame without running VideoProcessorBlt.
    pub fn last_surface(&self) -> Option<ID3D11Texture2D> {
        self.last_encoded_surface.clone()
    }

    /// Acquires the next desktop frame from DXGI with up to `timeout_ms` wait.
    /// Releases the DXGI desktop surface IMMEDIATELY after the fast GPU `CopyResource`
    /// so DWM and full-screen games never stall waiting on VideoProcessorBlt or NVENC.
    pub fn acquire_next_frame(&mut self, timeout_ms: u32) -> anyhow::Result<CaptureStep> {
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

                    // Only query/upload hardware cursor shape and wake the encoder on mouse moves
                    // when `capture_cursor` is enabled — avoids unnecessary GPU wakeups on a
                    // static desktop when cursor capture is disabled.
                    let mut cursor_changed = false;
                    if self.capture_cursor && info.LastMouseUpdateTime != 0 {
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
                                self.pointer.has_shape = !self.pointer.shape_buf.is_empty();
                                if let Some(ref mut gpu) = self.cursor_gpu {
                                    gpu.upload_shape(
                                        &self.device,
                                        &self.context,
                                        &self.pointer.shape_info,
                                        &self.pointer.shape_buf,
                                    );
                                }
                                cursor_changed = true;
                            }
                        }
                    }

                    if self.capture_cursor && cursor_changed {
                        self.pointer.cursor_dirty = true;
                    }

                    let desktop_changed = info.LastPresentTime != 0 || info.AccumulatedFrames > 0;
                    if !desktop_changed
                        && (!self.capture_cursor
                            || !self.pointer.cursor_dirty
                            || !self.has_desktop_frame)
                    {
                        let _ = dupl.ReleaseFrame();
                        return Ok(CaptureStep::StaticIdle);
                    }

                    let src_tex: ID3D11Texture2D = match res.cast() {
                        Ok(t) => t,
                        Err(e) => {
                            let _ = dupl.ReleaseFrame();
                            return Err(e.into());
                        }
                    };
                    let copied = self.stage_desktop_copy(desktop_changed.then_some(&src_tex));
                    // Release DXGI surface immediately after GPU CopyResource (before cursor draw & VP Blt)
                    // so DWM / games never contend with our encoder pipeline!
                    let _ = dupl.ReleaseFrame();
                    let (frame_w, frame_h) = copied?;
                    let out_tex = self.finish_convert_to_encoder_surface(frame_w, frame_h)?;
                    self.pointer.cursor_dirty = false;
                    self.last_encoded_surface = Some(out_tex.clone());
                    Ok(CaptureStep::Frame {
                        texture: out_tex,
                        desktop_updated: true,
                    })
                }
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    if self.capture_cursor && self.pointer.cursor_dirty && self.has_desktop_frame {
                        let (frame_w, frame_h) = self.stage_desktop_copy(None)?;
                        let out_tex = self.finish_convert_to_encoder_surface(frame_w, frame_h)?;
                        self.pointer.cursor_dirty = false;
                        self.last_encoded_surface = Some(out_tex.clone());
                        Ok(CaptureStep::Frame {
                            texture: out_tex,
                            desktop_updated: true,
                        })
                    } else {
                        Ok(CaptureStep::StaticIdle)
                    }
                }
                Err(e)
                    if e.code() == DXGI_ERROR_ACCESS_LOST
                        || e.code() == DXGI_ERROR_INVALID_CALL
                        || e.code() == DXGI_ERROR_SESSION_DISCONNECTED =>
                {
                    // Release any stuck acquired frame and explicitly drop our local COM
                    // reference BEFORE `reacquire_duplication()` so Windows destroys the
                    // stale IDXGIOutputDuplication before creating the new one.
                    let _ = dupl.ReleaseFrame();
                    drop(dupl);
                    self.dupl = None;
                    self.reacquire_duplication()?;
                    Ok(CaptureStep::Reconnected)
                }
                Err(e) if e.code() == E_ACCESSDENIED => {
                    // Secure Desktop (UAC / Lock Screen) invalidates the current duplicator.
                    // Drop it cleanly so the next backoff retry reacquires once interactive
                    // desktop returns instead of spiraling into `DXGI_ERROR_INVALID_CALL`.
                    drop(dupl);
                    self.dupl = None;
                    Err(e.into())
                }
                Err(e) => Err(e.into()),
            }
        }
    }

    /// Ensures internal clean/working GPU textures match the desktop format and copies `fresh_src`
    /// while the DXGI frame is acquired.
    unsafe fn stage_desktop_copy(
        &mut self,
        fresh_src: Option<&ID3D11Texture2D>,
    ) -> anyhow::Result<(u32, u32)> {
        unsafe {
            let (raw_w, raw_h, frame_fmt, rot_now) = if let Some(src) = fresh_src {
                let mut sdesc = D3D11_TEXTURE2D_DESC::default();
                src.GetDesc(&mut sdesc);
                let r = if self.cursor_gpu.is_none()
                    || ((self.rotation == 1 || self.rotation == 3)
                        && sdesc.Width == self.width
                        && sdesc.Height == self.height)
                {
                    0
                } else {
                    self.rotation
                };
                (sdesc.Width, sdesc.Height, sdesc.Format, r)
            } else if let Some((cw, ch, cf, _, _, _)) = &self.desktop_tex {
                (*cw, *ch, *cf, 0)
            } else {
                return Err(anyhow::anyhow!("no desktop surface cached yet"));
            };

            let (frame_w, frame_h) = if rot_now == 1 || rot_now == 3 {
                (raw_h, raw_w)
            } else {
                (raw_w, raw_h)
            };

            // If actual acquired frame dimensions differ from VideoProcessor input dimensions,
            // rebuild the VideoProcessor & output surfaces before creating the input view.
            if frame_w != self.width || frame_h != self.height {
                self.width = frame_w;
                self.height = frame_h;
                let (ow, oh) = compute_scaled_dimensions(self.width, self.height, self.max_height);
                self.out_width = ow;
                self.out_height = oh;
                self.setup_video_processor()?;
            }
            let vp_dev = self
                .vp_device
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("vp_dev missing"))?
                .clone();
            let vp_enum = self
                .vp_enum
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("vp_enum missing"))?
                .clone();

            if rot_now != 0 {
                let need_raw = match &self.raw_tex {
                    Some((rw, rh, rf, _, _)) => *rw != raw_w || *rh != raw_h || *rf != frame_fmt,
                    None => true,
                };
                if need_raw {
                    let raw_desc = D3D11_TEXTURE2D_DESC {
                        Width: raw_w,
                        Height: raw_h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: frame_fmt,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        CPUAccessFlags: 0,
                        MiscFlags: 0,
                    };
                    let mut rtex = None;
                    self.device
                        .CreateTexture2D(&raw_desc, None, Some(&mut rtex))?;
                    let rtex =
                        rtex.ok_or_else(|| anyhow::anyhow!("raw_tex CreateTexture2D null"))?;
                    let mut rsrv = None;
                    self.device
                        .CreateShaderResourceView(&rtex, None, Some(&mut rsrv))?;
                    let rsrv = rsrv
                        .ok_or_else(|| anyhow::anyhow!("raw_tex CreateShaderResourceView null"))?;
                    self.raw_tex = Some((raw_w, raw_h, frame_fmt, rtex, rsrv));
                }
            } else if self.raw_tex.is_some() {
                self.raw_tex = None;
            }

            let need_rebuild = match &self.src_copy_tex {
                Some((cw, ch, cf, _, _, _)) => *cw != frame_w || *ch != frame_h || *cf != frame_fmt,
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
                let mut desk_srv = None;
                self.device
                    .CreateShaderResourceView(&desk_tex, None, Some(&mut desk_srv))?;
                let desk_srv = desk_srv
                    .ok_or_else(|| anyhow::anyhow!("desktop_tex CreateShaderResourceView null"))?;
                let mut desk_rtv = None;
                self.device
                    .CreateRenderTargetView(&desk_tex, None, Some(&mut desk_rtv))?;
                let desk_rtv = desk_rtv
                    .ok_or_else(|| anyhow::anyhow!("desktop_tex CreateRenderTargetView null"))?;

                let mut copy_tex = None;
                self.device
                    .CreateTexture2D(&copy_desc, None, Some(&mut copy_tex))?;
                let copy_tex =
                    copy_tex.ok_or_else(|| anyhow::anyhow!("src_copy_tex CreateTexture2D null"))?;
                let mut copy_rtv = None;
                self.device
                    .CreateRenderTargetView(&copy_tex, None, Some(&mut copy_rtv))?;
                let copy_rtv = copy_rtv
                    .ok_or_else(|| anyhow::anyhow!("src_copy_tex CreateRenderTargetView null"))?;

                let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous:
                        windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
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
                self.desktop_tex =
                    Some((frame_w, frame_h, frame_fmt, desk_tex, desk_srv, desk_rtv));
                self.src_copy_tex =
                    Some((frame_w, frame_h, frame_fmt, copy_tex, copy_rtv, in_view));
                // Match VideoProcessor input color space to the ACTUAL acquired DXGI texture format
                // (e.g. if DuplicateOutput1 fell back to BGRA8 on an HDR display, do not tag input as PQ2020).
                if let (Some(vp_ctx), Some(vp)) = (&self.vp_context, &self.vp)
                    && let Ok(vp_ctx1) = vp_ctx.cast::<ID3D11VideoContext1>()
                {
                    let in_cs = if frame_fmt == DXGI_FORMAT_R10G10B10A2_UNORM {
                        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                    } else if frame_fmt
                        == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT
                    {
                        windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709
                    } else {
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
                    };
                    vp_ctx1.VideoProcessorSetStreamColorSpace1(vp, 0, in_cs);
                }
            }

            let (desk_tex, desk_rtv) = {
                let d = self
                    .desktop_tex
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("desktop_tex missing"))?;
                (d.3.clone(), d.5.clone())
            };
            let (copy_tex, copy_rtv) = {
                let c = self
                    .src_copy_tex
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("src_copy_tex missing"))?;
                (c.3.clone(), c.4.clone())
            };

            // Keep `desk_tex` populated whenever cursor capture is enabled so a cursor that
            // appears later over a static desktop never composites onto stale/empty `desk_tex`.
            let keep_clean_desk = self.capture_cursor;
            if let Some(src) = fresh_src {
                self.prev_cursor_rect = None;
                if rot_now != 0
                    && let (Some((_, _, _, rtex, rsrv)), Some(gpu)) =
                        (&self.raw_tex, &self.cursor_gpu)
                {
                    self.context.CopyResource(rtex, src);
                    if keep_clean_desk {
                        gpu.rotate_into(
                            &self.context,
                            rsrv,
                            &desk_rtv,
                            raw_w,
                            raw_h,
                            frame_w,
                            frame_h,
                            rot_now,
                        );
                        self.has_desktop_frame = true;
                        self.context.CopyResource(&copy_tex, &desk_tex);
                    } else {
                        gpu.rotate_into(
                            &self.context,
                            rsrv,
                            &copy_rtv,
                            raw_w,
                            raw_h,
                            frame_w,
                            frame_h,
                            rot_now,
                        );
                        self.has_desktop_frame = false;
                    }
                } else if keep_clean_desk {
                    self.context.CopyResource(&desk_tex, src);
                    self.has_desktop_frame = true;
                    self.context.CopyResource(&copy_tex, &desk_tex);
                } else {
                    // Fast path for landscape 3D/FPS games with cursor capture off: single GPU CopyResource.
                    self.context.CopyResource(&copy_tex, src);
                    self.has_desktop_frame = false;
                }
            } else {
                // Cursor-only update over static desktop: erase only the previous tiny cursor rect
                // (~4 KB) instead of copying an entire 4K texture (33 MB) on every mouse movement!
                if let Some((l, t, r, b)) = self.prev_cursor_rect.take() {
                    let restore_box = D3D11_BOX {
                        left: l,
                        top: t,
                        front: 0,
                        right: r.min(frame_w),
                        bottom: b.min(frame_h),
                        back: 1,
                    };
                    if restore_box.right > restore_box.left && restore_box.bottom > restore_box.top
                    {
                        self.context.CopySubresourceRegion(
                            &copy_tex,
                            0,
                            restore_box.left,
                            restore_box.top,
                            0,
                            &desk_tex,
                            0,
                            Some(&restore_box),
                        );
                    }
                } else {
                    self.context.CopyResource(&copy_tex, &desk_tex);
                }
            }
            Ok((frame_w, frame_h))
        }
    }

    /// Runs pure-GPU cursor compositing (if cursor visible) and D3D11VideoProcessorBlt
    /// into the next NV12/P010 ring texture after DXGI `ReleaseFrame()` has already returned.
    unsafe fn finish_convert_to_encoder_surface(
        &mut self,
        frame_w: u32,
        frame_h: u32,
    ) -> anyhow::Result<ID3D11Texture2D> {
        let vp_ctx = self
            .vp_context
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("vp_ctx missing"))?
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

        let desk_srv = self
            .desktop_tex
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("desktop_tex missing"))?
            .4
            .clone();
        let (frame_fmt, copy_rtv, in_view) = {
            let entry = self
                .src_copy_tex
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("src_copy_tex missing"))?;
            (entry.2, entry.4.clone(), entry.5.clone())
        };

        unsafe {
            let draw_cursor = self.capture_cursor && self.pointer.visible && self.pointer.has_shape;
            if draw_cursor {
                if let Some(ref gpu) = self.cursor_gpu {
                    let is_hdr10 = frame_fmt == DXGI_FORMAT_R10G10B10A2_UNORM;
                    self.prev_cursor_rect = gpu.draw(
                        &self.context,
                        &desk_srv,
                        &copy_rtv,
                        frame_w,
                        frame_h,
                        self.pointer.x,
                        self.pointer.y,
                        is_hdr10,
                    );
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
            Ok(target)
        }
    }
}

/// Scales upright `(src_w, src_h)` to fit the configured quality cap (`max_short_edge`, e.g.
/// 1080 for 1080p / 1440 for 1440p) while strictly preserving any aspect ratio (16:9, 21:9,
/// 16:10, 9:16 portrait, etc.) and keeping dimensions even and <= 4096 for HW encoders.
fn compute_scaled_dimensions(src_w: u32, src_h: u32, max_short_edge: Option<u32>) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (1920, 1080);
    }
    let mut scale = 1.0f64;
    if let Some(cap) = max_short_edge {
        let short_edge = src_w.min(src_h);
        if short_edge > cap && cap > 0 {
            scale = scale.min(cap as f64 / short_edge as f64);
        }
    }
    // Hardware H.264/HEVC/AV1 encoders generally cap max axis at 4096.
    let long_edge = src_w.max(src_h);
    if (long_edge as f64 * scale) > 4096.0 {
        scale = scale.min(4096.0 / long_edge as f64);
    }
    let out_w = (((src_w as f64 * scale).round() as u32) & !1).max(240);
    let out_h = (((src_h as f64 * scale).round() as u32) & !1).max(240);
    (out_w, out_h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Dxgi::DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR;

    #[test]
    fn compute_scaled_dimensions_preserves_portrait_ultrawide_and_aspect_ratios() {
        // Portrait 1080x1920 at 1080p cap keeps full native 1080x1920 (no 608x1080 squish!)
        assert_eq!(
            compute_scaled_dimensions(1080, 1920, Some(1080)),
            (1080, 1920)
        );
        // Portrait 1440x2560 at 1080p cap scales short edge cleanly to 1080x1920 (exact 9:16)
        assert_eq!(
            compute_scaled_dimensions(1440, 2560, Some(1080)),
            (1080, 1920)
        );
        // Ultrawide 3440x1440 at 1080p cap preserves 21:9 aspect ratio
        assert_eq!(
            compute_scaled_dimensions(3440, 1440, Some(1080)),
            (2580, 1080)
        );
        // 16:10 2560x1600 at 1080p cap preserves 16:10
        assert_eq!(
            compute_scaled_dimensions(2560, 1600, Some(1080)),
            (1728, 1080)
        );
        // Native 4K 3840x2160 with no cap stays 3840x2160
        assert_eq!(compute_scaled_dimensions(3840, 2160, None), (3840, 2160));
        // Super-ultrawide 5120x1440 clamps long edge to <= 4096 while preserving aspect ratio
        let (sw, sh) = compute_scaled_dimensions(5120, 1440, None);
        assert_eq!(sw, 4096);
        assert_eq!(sh, 1152);
    }

    #[test]
    fn gpu_cursor_compositor_compiles_and_draws_offscreen() {
        unsafe {
            let mut device = None;
            let mut context = None;
            if D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .is_err()
            {
                return;
            }
            let device = device.unwrap();
            let context = context.unwrap();
            let mut comp =
                GpuCursorCompositor::new(&device).expect("GPU cursor shader should compile");

            let desc = D3D11_TEXTURE2D_DESC {
                Width: 128,
                Height: 128,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut bg = None;
            let mut dst = None;
            device.CreateTexture2D(&desc, None, Some(&mut bg)).unwrap();
            device.CreateTexture2D(&desc, None, Some(&mut dst)).unwrap();
            let bg = bg.unwrap();
            let dst = dst.unwrap();
            let mut bg_srv = None;
            let mut dst_rtv = None;
            device
                .CreateShaderResourceView(&bg, None, Some(&mut bg_srv))
                .unwrap();
            device
                .CreateRenderTargetView(&dst, None, Some(&mut dst_rtv))
                .unwrap();
            let bg_srv = bg_srv.unwrap();
            let dst_rtv = dst_rtv.unwrap();

            // Color cursor upload + draw
            let color_info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
                Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32,
                Width: 16,
                Height: 16,
                Pitch: 64,
                HotSpot: Default::default(),
            };
            let color_pixels = vec![255u8; 16 * 64];
            comp.upload_shape(&device, &context, &color_info, &color_pixels);
            assert_eq!(comp.cursor_w, 16);
            assert_eq!(comp.cursor_h, 16);
            comp.draw(&context, &bg_srv, &dst_rtv, 128, 128, 32, 32, false);

            // Monochrome cursor upload + draw
            let mono_info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
                Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
                Width: 16,
                Height: 32,
                Pitch: 2,
                HotSpot: Default::default(),
            };
            let mono_bits = vec![0xAAu8; 64];
            comp.upload_shape(&device, &context, &mono_info, &mono_bits);
            assert_eq!(comp.cursor_h, 16);
            comp.draw(&context, &bg_srv, &dst_rtv, 128, 128, 120, 120, true);
            context.Flush();
        }
    }

    #[test]
    fn gpu_rotate_shader_maps_corners_accurately_for_90_180_270() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
            D3D11_SUBRESOURCE_DATA, D3D11_USAGE_STAGING,
        };
        unsafe {
            let mut device = None;
            let mut context = None;
            if D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .is_err()
            {
                return;
            }
            let device = device.unwrap();
            let context = context.unwrap();
            let comp = GpuCursorCompositor::new(&device).expect("shader compile");

            // 4x2 raw landscape texture with 4 distinct BGRA corners:
            // (0,0)=TL=Red, (3,0)=TR=Green, (0,1)=BL=Blue, (3,1)=BR=Yellow
            const RED: [u8; 4] = [0, 0, 255, 255];
            const GREEN: [u8; 4] = [0, 255, 0, 255];
            const BLUE: [u8; 4] = [255, 0, 0, 255];
            const YELLOW: [u8; 4] = [0, 255, 255, 255];
            const GRAY: [u8; 4] = [128, 128, 128, 255];
            let mut raw_pixels = Vec::with_capacity(4 * 2 * 4);
            for p in [RED, GRAY, GRAY, GREEN, BLUE, GRAY, GRAY, YELLOW] {
                raw_pixels.extend_from_slice(&p);
            }
            let raw_desc = D3D11_TEXTURE2D_DESC {
                Width: 4,
                Height: 2,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: raw_pixels.as_ptr().cast(),
                SysMemPitch: 16,
                SysMemSlicePitch: 0,
            };
            let mut raw_tex = None;
            device
                .CreateTexture2D(&raw_desc, Some(&init), Some(&mut raw_tex))
                .unwrap();
            let raw_tex = raw_tex.unwrap();
            let mut raw_srv = None;
            device
                .CreateShaderResourceView(&raw_tex, None, Some(&mut raw_srv))
                .unwrap();
            let raw_srv = raw_srv.unwrap();

            let run_rot = |rot_mode: u32, dst_w: u32, dst_h: u32| -> Vec<[u8; 4]> {
                let dst_desc = D3D11_TEXTURE2D_DESC {
                    Width: dst_w,
                    Height: dst_h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut dst_tex = None;
                device
                    .CreateTexture2D(&dst_desc, None, Some(&mut dst_tex))
                    .unwrap();
                let dst_tex = dst_tex.unwrap();
                let mut dst_rtv = None;
                device
                    .CreateRenderTargetView(&dst_tex, None, Some(&mut dst_rtv))
                    .unwrap();
                let dst_rtv = dst_rtv.unwrap();

                comp.rotate_into(&context, &raw_srv, &dst_rtv, 4, 2, dst_w, dst_h, rot_mode);

                let stg_desc = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..dst_desc
                };
                let mut stg = None;
                device
                    .CreateTexture2D(&stg_desc, None, Some(&mut stg))
                    .unwrap();
                let stg = stg.unwrap();
                context.CopyResource(&stg, &dst_tex);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                context
                    .Map(&stg, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .unwrap();
                let mut out = Vec::with_capacity((dst_w * dst_h) as usize);
                for y in 0..dst_h as usize {
                    let row = std::slice::from_raw_parts(
                        (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                        (dst_w * 4) as usize,
                    );
                    for x in 0..dst_w as usize {
                        out.push([row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]]);
                    }
                }
                context.Unmap(&stg, 0);
                out
            };

            // 90 deg CW -> 2x4: TL=BL(Blue), TR=TL(Red), BL=BR(Yellow), BR=TR(Green)
            let r90 = run_rot(1, 2, 4);
            assert_eq!(r90[0], BLUE, "90 CW TL");
            assert_eq!(r90[1], RED, "90 CW TR");
            assert_eq!(r90[3 * 2], YELLOW, "90 CW BL");
            assert_eq!(r90[3 * 2 + 1], GREEN, "90 CW BR");

            // 180 deg -> 4x2: TL=BR(Yellow), TR=BL(Blue), BL=TR(Green), BR=TL(Red)
            let r180 = run_rot(2, 4, 2);
            assert_eq!(r180[0], YELLOW, "180 TL");
            assert_eq!(r180[3], BLUE, "180 TR");
            assert_eq!(r180[4], GREEN, "180 BL");
            assert_eq!(r180[7], RED, "180 BR");

            // 270 deg CW -> 2x4: TL=TR(Green), TR=BR(Yellow), BL=TL(Red), BR=BL(Blue)
            let r270 = run_rot(3, 2, 4);
            assert_eq!(r270[0], GREEN, "270 CW TL");
            assert_eq!(r270[1], YELLOW, "270 CW TR");
            assert_eq!(r270[3 * 2], RED, "270 CW BL");
            assert_eq!(r270[3 * 2 + 1], BLUE, "270 CW BR");
        }
    }
}
