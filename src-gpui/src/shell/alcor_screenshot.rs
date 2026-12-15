//! Zero-idle-overhead Quick Fullscreen Screenshot engine:
//! - Zero background threads, zero persistent D3D11/DXGI devices, zero idle VRAM.
//! - Invoked strictly on-demand when the user presses the bound hotkey (`Ctrl+F9` default).
//! - One-shot HDR-aware + rotation-aware DXGI capture (with GDI fallback), lossless PNG,
//!   configurable target display (`cursor` / `primary` / fixed device with primary fallback),
//!   cursor mode (`hidden` / `followScreen`), per-app folder archiving, and optional clipboard copy.

use argus_app::settings::{
    AlcorScreenshotSettings, default_screenshot_save_dir, ensure_portable_replay_dir,
    resolve_app_archive_dir,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static CAPTURING: AtomicBool = AtomicBool::new(false);

/// One connected physical display for target selection in the UI and capture resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedDisplay {
    pub device_name: String,
    pub label: String,
    /// `[left, top, right, bottom]` in virtual desktop physical pixels.
    pub rect: [i32; 4],
    pub primary: bool,
}

impl ConnectedDisplay {
    pub fn width(&self) -> u32 {
        (self.rect[2] - self.rect[0]).max(1) as u32
    }

    pub fn height(&self) -> u32 {
        (self.rect[3] - self.rect[1]).max(1) as u32
    }

    pub fn contains(&self, pt: [i32; 2]) -> bool {
        pt[0] >= self.rect[0]
            && pt[0] < self.rect[2]
            && pt[1] >= self.rect[1]
            && pt[1] < self.rect[3]
    }
}

/// Enumerates all currently connected monitors on demand (zero background polling).
pub fn list_connected_displays() -> Vec<ConnectedDisplay> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
        };
        use windows::core::BOOL;
        const MONITORINFOF_PRIMARY: u32 = 1;

        let mut list: Vec<ConnectedDisplay> = Vec::new();
        unsafe extern "system" fn callback(
            hmon: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let list = unsafe { &mut *(lparam.0 as *mut Vec<ConnectedDisplay>) };
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo) }.as_bool() {
                let len = info
                    .szDevice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(info.szDevice.len());
                let device_name = String::from_utf16_lossy(&info.szDevice[..len]);
                let r = info.monitorInfo.rcMonitor;
                let w = (r.right - r.left).max(1);
                let h = (r.bottom - r.top).max(1);
                let primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
                let short = device_name.trim_start_matches(r"\\.\").to_string();
                let label = format!("{short} ({w}×{h})");
                list.push(ConnectedDisplay {
                    device_name,
                    label,
                    rect: [r.left, r.top, r.right, r.bottom],
                    primary,
                });
            }
            BOOL(1)
        }
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(callback),
                LPARAM((&mut list as *mut Vec<ConnectedDisplay>) as isize),
            );
        }
        list.sort_by(|a, b| {
            b.primary
                .cmp(&a.primary)
                .then(a.device_name.cmp(&b.device_name))
        });
        list
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Resolves which display to capture based on user setting:
/// - `"primary"` -> primary display
/// - `"device:<name>"` -> exact connected display; **falls back to primary display if unplugged**
/// - `"cursor"` (default) -> display containing cursor, falling back to primary display
pub fn resolve_target_monitor(
    target_setting: &str,
    displays: &[ConnectedDisplay],
    cursor: [i32; 2],
) -> Option<ConnectedDisplay> {
    if displays.is_empty() {
        return None;
    }
    let primary = displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| displays.first())
        .cloned();
    if target_setting == "primary" {
        return primary;
    }
    if let Some(dev) = target_setting.strip_prefix("device:") {
        if let Some(found) = displays
            .iter()
            .find(|d| d.device_name.eq_ignore_ascii_case(dev))
        {
            return Some(found.clone());
        }
        // Unplugged fixed monitor always falls back to Primary Display.
        return primary;
    }
    // Default: "cursor"
    displays
        .iter()
        .find(|d| d.contains(cursor))
        .cloned()
        .or(primary)
}

/// Fires a one-shot background screenshot task (no-op if a capture is already in flight).
/// Calls `on_done` with `Ok(saved_path)` or `Err(error_message)`.
pub fn capture_async<F>(settings: AlcorScreenshotSettings, on_done: F)
where
    F: FnOnce(Result<PathBuf, String>) + Send + 'static,
{
    if CAPTURING.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("alcor-screenshot".into())
        .spawn(move || {
            let res = capture_once(&settings);
            CAPTURING.store(false, Ordering::Release);
            on_done(res);
        });
}

fn capture_once(settings: &AlcorScreenshotSettings) -> Result<PathBuf, String> {
    let displays = list_connected_displays();
    let cursor = current_cursor_pos();
    let target = resolve_target_monitor(&settings.target_monitor, &displays, cursor)
        .ok_or_else(|| "No display available".to_string())?;

    let include_cursor = settings.cursor_mode == "followScreen";

    // Capture RGBA8 upright pixels at native physical resolution.
    // Prefer HDR-aware + rotation-aware one-shot DXGI capture; fall back to GDI BitBlt if busy/blocked.
    let (mut rgba, width, height) = capture_dxgi_oneshot(&target)
        .or_else(|_| capture_gdi_oneshot(&target))
        .map_err(|e| format!("Screen capture failed: {e}"))?;

    if include_cursor {
        composite_visible_cursor(&mut rgba, width, height, target.rect);
    }

    let base_dir_str =
        ensure_portable_replay_dir(&settings.save_dir, default_screenshot_save_dir());
    let out_dir = resolve_app_archive_dir(Path::new(&base_dir_str), settings.organize_by_app, None);
    let out_path = next_screenshot_path(&out_dir);

    encode_lossless_png(&rgba, width, height, &out_path)
        .map_err(|e| format!("PNG save failed: {e}"))?;

    if settings.copy_to_clipboard {
        let _ = copy_rgba_to_clipboard(&rgba, width, height);
    }

    Ok(out_path)
}

fn next_screenshot_path(out_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    let stem = unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        format!(
            "Alcor {:04}.{:02}.{:02} - {:02}.{:02}.{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    };
    #[cfg(not(windows))]
    let stem = "Alcor_screenshot".to_string();

    let mut path = out_dir.join(format!("{stem}.png"));
    if path.exists() {
        for suffix in 2..=99u32 {
            let candidate = out_dir.join(format!("{stem} ({suffix}).png"));
            if !candidate.exists() {
                path = candidate;
                break;
            }
        }
    }
    path
}

fn encode_lossless_png(rgba: &[u8], width: u32, height: u32, path: &Path) -> Result<(), String> {
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "invalid RGBA dimensions".to_string())?;
    img.save_with_format(path, image::ImageFormat::Png)
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
fn current_cursor_pos() -> [i32; 2] {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        [pt.x, pt.y]
    } else {
        [0, 0]
    }
}

#[cfg(not(windows))]
fn current_cursor_pos() -> [i32; 2] {
    [0, 0]
}

/// Converts a single scRGB linear HDR float channel (1.0 = 80 nits SDR white) into sRGB u8
/// with smooth ACES-like highlight roll-off so HDR screenshots never clip to washed-out white.
fn hdr_linear_to_srgb_u8(linear: f32) -> u8 {
    let x = linear.max(0.0);
    // Soft Reinhard-extended roll-off above 1.0 preserves SDR colors verbatim while compressing HDR peaks.
    let mapped = if x <= 0.85 {
        x
    } else {
        let excess = x - 0.85;
        0.85 + 0.15 * (excess / (excess + 0.35))
    };
    let srgb = if mapped <= 0.0031308 {
        mapped * 12.92
    } else {
        1.055 * mapped.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Decodes IEEE-754 binary16 (half float) to f32 without external crates.
fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) as u32) << 31;
    let exp = ((bits >> 10) & 0x1F) as u32;
    let mant = (bits & 0x03FF) as u32;
    let out_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | (0xFF << 23) | (mant << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(out_bits)
}

/// Rotates an RGBA8 image clockwise/counter-clockwise to match upright desktop orientation.
/// `rot_mode`: 2 = 90° CW (DXGI_MODE_ROTATION_ROTATE90), 3 = 180°, 4 = 270° CW.
pub fn rotate_rgba_upright(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    rot_mode: i32,
) -> (Vec<u8>, u32, u32) {
    let (sw, sh) = (src_w as usize, src_h as usize);
    match rot_mode {
        // DXGI ROTATE90: physical panel rotated 90° CCW, so unrotated buffer must rotate 90° CW -> upright (sh x sw).
        2 => {
            let (dw, dh) = (sh, sw);
            let mut dst = vec![0u8; dw * dh * 4];
            for y in 0..sh {
                for x in 0..sw {
                    let nx = sh - 1 - y;
                    let ny = x;
                    let si = (y * sw + x) * 4;
                    let di = (ny * dw + nx) * 4;
                    dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
                }
            }
            (dst, dw as u32, dh as u32)
        }
        // DXGI ROTATE180
        3 => {
            let mut dst = vec![0u8; sw * sh * 4];
            for y in 0..sh {
                for x in 0..sw {
                    let nx = sw - 1 - x;
                    let ny = sh - 1 - y;
                    let si = (y * sw + x) * 4;
                    let di = (ny * sw + nx) * 4;
                    dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
                }
            }
            (dst, src_w, src_h)
        }
        // DXGI ROTATE270: rotate 90° CCW -> upright (sh x sw).
        4 => {
            let (dw, dh) = (sh, sw);
            let mut dst = vec![0u8; dw * dh * 4];
            for y in 0..sh {
                for x in 0..sw {
                    let nx = y;
                    let ny = sw - 1 - x;
                    let si = (y * sw + x) * 4;
                    let di = (ny * dw + nx) * 4;
                    dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
                }
            }
            (dst, dw as u32, dh as u32)
        }
        _ => (src.to_vec(), src_w, src_h),
    }
}

#[cfg(windows)]
fn capture_dxgi_oneshot(target: &ConnectedDisplay) -> Result<(Vec<u8>, u32, u32), String> {
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
        D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        D3D11CreateDevice, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_MODE_ROTATION_ROTATE90,
        DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput5,
    };
    use windows::core::Interface;

    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| e.to_string())?;
        let mut found: Option<(
            IDXGIAdapter1,
            windows::Win32::Graphics::Dxgi::IDXGIOutput,
            i32,
            u32,
            u32,
        )> = None;
        let mut a_idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(a_idx) {
            let mut o_idx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(o_idx) {
                if let Ok(desc) = output.GetDesc() {
                    let len = desc
                        .DeviceName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.DeviceName.len());
                    let dev_name = String::from_utf16_lossy(&desc.DeviceName[..len]);
                    if dev_name.eq_ignore_ascii_case(&target.device_name) {
                        let rot = desc.Rotation.0;
                        let desk_w = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left)
                            .max(1) as u32;
                        let desk_h = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top)
                            .max(1) as u32;
                        found = Some((adapter, output, rot, desk_w, desk_h));
                        break;
                    }
                }
                o_idx += 1;
            }
            if found.is_some() {
                break;
            }
            a_idx += 1;
        }
        let (adapter, output, rot_mode, desk_w, desk_h) =
            found.ok_or_else(|| "DXGI output not found".to_string())?;

        let mut device = None;
        let mut ctx = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            windows::Win32::Foundation::HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )
        .map_err(|e| e.to_string())?;
        let device = device.ok_or_else(|| "D3D11 device missing".to_string())?;
        let ctx = ctx.ok_or_else(|| "D3D11 context missing".to_string())?;

        let dupl = if let Ok(out5) = output.cast::<IDXGIOutput5>() {
            let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
            out5.DuplicateOutput1(&device, 0, &formats)
                .map_err(|e| e.to_string())?
        } else {
            let out1 = output
                .cast::<windows::Win32::Graphics::Dxgi::IDXGIOutput1>()
                .map_err(|e| e.to_string())?;
            out1.DuplicateOutput(&device).map_err(|e| e.to_string())?
        };

        // Acquire a real desktop frame (first call right after DuplicateOutput may return metadata-only).
        let mut acquired_tex: Option<ID3D11Texture2D> = None;
        for attempt in 0..8 {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match dupl.AcquireNextFrame(120, &mut info, &mut res) {
                Ok(()) => {
                    if let Some(r) = res {
                        if let Ok(tex) = r.cast::<ID3D11Texture2D>() {
                            if info.LastPresentTime != 0 || attempt >= 2 {
                                acquired_tex = Some(tex);
                                break;
                            }
                        }
                    }
                    let _ = dupl.ReleaseFrame();
                }
                Err(_) => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
        }
        let tex =
            acquired_tex.ok_or_else(|| "DXGI AcquireNextFrame returned no frame".to_string())?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut desc);

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
            .map_err(|e| e.to_string())?;
        let staging = staging.ok_or_else(|| "staging texture creation failed".to_string())?;
        ctx.CopyResource(&staging, &tex);
        let _ = dupl.ReleaseFrame();

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| e.to_string())?;

        let w = desc.Width as usize;
        let h = desc.Height as usize;
        let pitch = mapped.RowPitch as usize;
        let mut rgba = vec![0u8; w * h * 4];
        if desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            let base = mapped.pData as *const u8;
            for y in 0..h {
                let row = base.add(y * pitch) as *const u16;
                for x in 0..w {
                    let p = row.add(x * 4);
                    let r = hdr_linear_to_srgb_u8(f16_to_f32(*p));
                    let g = hdr_linear_to_srgb_u8(f16_to_f32(*p.add(1)));
                    let b = hdr_linear_to_srgb_u8(f16_to_f32(*p.add(2)));
                    let di = (y * w + x) * 4;
                    rgba[di] = r;
                    rgba[di + 1] = g;
                    rgba[di + 2] = b;
                    rgba[di + 3] = 255;
                }
            }
        } else {
            let base = mapped.pData as *const u8;
            for y in 0..h {
                let row = std::slice::from_raw_parts(base.add(y * pitch), w * 4);
                for x in 0..w {
                    let si = x * 4;
                    let di = (y * w + x) * 4;
                    rgba[di] = row[si + 2];
                    rgba[di + 1] = row[si + 1];
                    rgba[di + 2] = row[si];
                    rgba[di + 3] = 255;
                }
            }
        }
        ctx.Unmap(&staging, 0);

        // Rotate upright only if DXGI delivered unrotated surface dimensions.
        let needs_rot = (rot_mode == DXGI_MODE_ROTATION_ROTATE90.0
            || rot_mode == DXGI_MODE_ROTATION_ROTATE270.0)
            && (desc.Width != desk_w || desc.Height != desk_h)
            || rot_mode == DXGI_MODE_ROTATION_ROTATE180.0;
        if needs_rot {
            Ok(rotate_rgba_upright(
                &rgba,
                desc.Width,
                desc.Height,
                rot_mode,
            ))
        } else {
            Ok((rgba, desc.Width, desc.Height))
        }
    }
}

#[cfg(windows)]
fn capture_gdi_oneshot(target: &ConnectedDisplay) -> Result<(Vec<u8>, u32, u32), String> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SRCCOPY, SelectObject,
    };

    let w = target.width();
    let h = target.height();
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err("GetDC failed".into());
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return Err("CreateDIBSection failed".into());
        };
        let old = SelectObject(mem_dc, hbmp.into());
        let ok = BitBlt(
            mem_dc,
            0,
            0,
            w as i32,
            h as i32,
            Some(screen_dc),
            target.rect[0],
            target.rect[1],
            SRCCOPY,
        )
        .is_ok();
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        if ok && !bits.is_null() {
            let src = std::slice::from_raw_parts(bits as *const u8, rgba.len());
            for (s, d) in src.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        if ok {
            Ok((rgba, w, h))
        } else {
            Err("BitBlt failed".into())
        }
    }
}

/// Composites the real Windows cursor onto `rgba` only if currently visible (`CURSOR_SHOWING`)
/// and located inside `mon_rect`.
#[cfg(windows)]
fn composite_visible_cursor(rgba: &mut [u8], w: u32, h: u32, mon_rect: [i32; 4]) {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, ICONINFO,
    };

    unsafe {
        let mut ci = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut ci).is_err()
            || (ci.flags.0 & CURSOR_SHOWING.0) == 0
            || ci.hCursor.0.is_null()
        {
            return;
        }
        let mut icon_info = ICONINFO::default();
        let (hx, hy) = if GetIconInfo(ci.hCursor.into(), &mut icon_info).is_ok() {
            if !icon_info.hbmColor.is_invalid() {
                let _ = DeleteObject(icon_info.hbmColor.into());
            }
            if !icon_info.hbmMask.is_invalid() {
                let _ = DeleteObject(icon_info.hbmMask.into());
            }
            (icon_info.xHotspot as i32, icon_info.yHotspot as i32)
        } else {
            (0, 0)
        };
        let cx = ci.ptScreenPos.x - mon_rect[0] - hx;
        let cy = ci.ptScreenPos.y - mon_rect[1] - hy;
        if cx + 64 <= 0 || cy + 64 <= 0 || cx >= w as i32 || cy >= h as i32 {
            return;
        }
        let patch_w = 64i32;
        let patch_h = 64i32;
        let mem_dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: patch_w,
                biHeight: -patch_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(mem_dc);
            return;
        };
        let old = SelectObject(mem_dc, hbmp.into());
        if !bits.is_null() {
            // Copy underlying desktop patch into DIB so DrawIconEx alpha-blends cleanly onto it.
            let patch =
                std::slice::from_raw_parts_mut(bits as *mut u8, (patch_w * patch_h * 4) as usize);
            for py in 0..patch_h {
                let sy = cy + py;
                if sy < 0 || sy >= h as i32 {
                    continue;
                }
                for px in 0..patch_w {
                    let sx = cx + px;
                    if sx < 0 || sx >= w as i32 {
                        continue;
                    }
                    let si = (sy as usize * w as usize + sx as usize) * 4;
                    let di = (py as usize * patch_w as usize + px as usize) * 4;
                    patch[di] = rgba[si + 2];
                    patch[di + 1] = rgba[si + 1];
                    patch[di + 2] = rgba[si];
                    patch[di + 3] = 255;
                }
            }
            if DrawIconEx(mem_dc, 0, 0, ci.hCursor.into(), 0, 0, 0, None, DI_NORMAL).is_ok() {
                for py in 0..patch_h {
                    let sy = cy + py;
                    if sy < 0 || sy >= h as i32 {
                        continue;
                    }
                    for px in 0..patch_w {
                        let sx = cx + px;
                        if sx < 0 || sx >= w as i32 {
                            continue;
                        }
                        let si = (py as usize * patch_w as usize + px as usize) * 4;
                        let di = (sy as usize * w as usize + sx as usize) * 4;
                        rgba[di] = patch[si + 2];
                        rgba[di + 1] = patch[si + 1];
                        rgba[di + 2] = patch[si];
                        rgba[di + 3] = 255;
                    }
                }
            }
        }
        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(mem_dc);
    }
}

/// Copies an RGBA8 image into the Windows clipboard as standard `CF_DIB` (32-bit bottom-up BGRA)
/// so users can immediately `Ctrl+V` into chat apps, documents, or browsers.
#[cfg(windows)]
fn copy_rgba_to_clipboard(rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    const CF_DIB: u32 = 8;
    let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let img_bytes = (width as usize) * (height as usize) * 4;
    let total = hdr_size + img_bytes;

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, total).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return Err("GlobalLock failed".into());
        }
        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: width as i32,
            biHeight: height as i32, // bottom-up standard DIB for broad app compatibility
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: img_bytes as u32,
            ..Default::default()
        };
        std::ptr::copy_nonoverlapping(&hdr as *const _ as *const u8, ptr, hdr_size);
        let dst = std::slice::from_raw_parts_mut(ptr.add(hdr_size), img_bytes);
        let w = width as usize;
        let h = height as usize;
        for y in 0..h {
            let src_row = (h - 1 - y) * w * 4;
            let dst_row = y * w * 4;
            for x in 0..w {
                let si = src_row + x * 4;
                let di = dst_row + x * 4;
                dst[di] = rgba[si + 2];
                dst[di + 1] = rgba[si + 1];
                dst[di + 2] = rgba[si];
                dst[di + 3] = 255;
            }
        }
        let _ = GlobalUnlock(hmem);

        if OpenClipboard(None).is_err() {
            let _ = GlobalFree(Some(hmem));
            return Err("OpenClipboard failed".into());
        }
        let _ = EmptyClipboard();
        let res = SetClipboardData(CF_DIB, Some(HANDLE(hmem.0)));
        let _ = CloseClipboard();
        if res.is_err() {
            let _ = GlobalFree(Some(hmem));
            return Err("SetClipboardData failed".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_displays() -> Vec<ConnectedDisplay> {
        vec![
            ConnectedDisplay {
                device_name: r"\\.\DISPLAY1".into(),
                label: "DISPLAY1 (2560×1440)".into(),
                rect: [0, 0, 2560, 1440],
                primary: true,
            },
            ConnectedDisplay {
                device_name: r"\\.\DISPLAY2".into(),
                label: "DISPLAY2 (1440×2560)".into(),
                rect: [2560, 0, 4000, 2560],
                primary: false,
            },
        ]
    }

    #[test]
    fn target_monitor_resolution_and_primary_fallback_on_unplugged_fixed_display() {
        let displays = sample_displays();
        // Cursor on secondary display
        let cur = resolve_target_monitor("cursor", &displays, [3000, 500]).unwrap();
        assert_eq!(cur.device_name, r"\\.\DISPLAY2");
        // Primary explicit
        let pri = resolve_target_monitor("primary", &displays, [3000, 500]).unwrap();
        assert_eq!(pri.device_name, r"\\.\DISPLAY1");
        // Fixed connected display
        let fix = resolve_target_monitor(r"device:\\.\DISPLAY2", &displays, [100, 100]).unwrap();
        assert_eq!(fix.device_name, r"\\.\DISPLAY2");
        // Unplugged fixed display MUST fall back to Primary (even when cursor is on DISPLAY2!)
        let missing =
            resolve_target_monitor(r"device:\\.\DISPLAY9", &displays, [3000, 500]).unwrap();
        assert_eq!(missing.device_name, r"\\.\DISPLAY1");
    }

    #[test]
    fn rotate_rgba_upright_preserves_corners_for_90_180_270() {
        // 2x1 image: left=Red, right=Blue
        let src = [255, 0, 0, 255, 0, 0, 255, 255];
        let (r90, w90, h90) = rotate_rgba_upright(&src, 2, 1, 2);
        assert_eq!((w90, h90), (1, 2));
        assert_eq!(&r90[0..4], &[255, 0, 0, 255]); // top = Red
        assert_eq!(&r90[4..8], &[0, 0, 255, 255]); // bottom = Blue

        let (r180, w180, h180) = rotate_rgba_upright(&src, 2, 1, 3);
        assert_eq!((w180, h180), (2, 1));
        assert_eq!(&r180[0..4], &[0, 0, 255, 255]); // left = Blue
        assert_eq!(&r180[4..8], &[255, 0, 0, 255]); // right = Red

        let (r270, w270, h270) = rotate_rgba_upright(&src, 2, 1, 4);
        assert_eq!((w270, h270), (1, 2));
        assert_eq!(&r270[0..4], &[0, 0, 255, 255]); // top = Blue
        assert_eq!(&r270[4..8], &[255, 0, 0, 255]); // bottom = Red
    }

    #[test]
    fn hdr_tone_mapping_keeps_sdr_and_compresses_peaks_without_clipping() {
        assert_eq!(hdr_linear_to_srgb_u8(0.0), 0);
        let mid = hdr_linear_to_srgb_u8(0.5);
        assert!(mid > 175 && mid < 200);
        let peak = hdr_linear_to_srgb_u8(4.0);
        assert!(peak >= 245);
    }
}
