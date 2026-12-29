//! Zero-idle-overhead Quick Fullscreen Screenshot engine:
//! - Zero background threads, zero persistent D3D11/DXGI devices, zero idle VRAM.
//! - Invoked strictly on-demand when the user presses the bound hotkey (`Ctrl+F9` default).
//! - One-shot HDR-aware + rotation-aware DXGI capture (with GDI fallback), lossless PNG,
//!   configurable target display (`cursor` / `primary` / fixed device with primary fallback),
//!   cursor mode (`hidden` / `followScreen`), per-app folder archiving, and optional clipboard copy.

use alcor_app::settings::{
    AlcorScreenshotSettings, default_screenshot_save_dir, ensure_portable_replay_dir,
    resolve_app_archive_dir,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static CAPTURING: AtomicBool = AtomicBool::new(false);
static DISPLAYS_CACHE: Mutex<Option<(Instant, Vec<ConnectedDisplay>)>> = Mutex::new(None);

/// Invalidates the UI display-list cache immediately on `WM_DISPLAYCHANGE`.
pub fn invalidate_display_cache() {
    if let Ok(mut g) = DISPLAYS_CACHE.lock() {
        *g = None;
    }
}

/// Cached connected display list (3-second TTL, invalidated on `WM_DISPLAYCHANGE`)
/// so high-FPS Components UI rendering never calls `EnumDisplayMonitors` twice per frame.
pub fn list_connected_displays_cached() -> Vec<ConnectedDisplay> {
    if let Ok(g) = DISPLAYS_CACHE.lock()
        && let Some((at, ref list)) = *g
        && at.elapsed() < Duration::from_secs(3)
    {
        return list.clone();
    }
    let fresh = list_connected_displays();
    if let Ok(mut g) = DISPLAYS_CACHE.lock() {
        *g = Some((Instant::now(), fresh.clone()));
    }
    fresh
}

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

/// Outcome of a successful one-shot screenshot capture.
#[derive(Debug, Clone)]
pub struct ScreenshotSuccess {
    pub path: PathBuf,
    pub copied_to_clipboard: bool,
}

/// Structured failure reason for localized human-readable notification copy.
#[derive(Debug, Clone)]
pub struct ScreenshotFailure {
    /// One of `"no_display"`, `"capture_failed"`, `"dir_unwritable"`, `"encode_failed"`, `"write_failed"`.
    pub reason_key: &'static str,
    pub detail: String,
}

/// Fires a one-shot background screenshot task (no-op if a capture is already in flight).
/// Calls `on_done` with `Ok(ScreenshotSuccess)` or `Err(ScreenshotFailure)`.
pub fn capture_async<F>(settings: AlcorScreenshotSettings, on_done: F)
where
    F: FnOnce(Result<ScreenshotSuccess, ScreenshotFailure>) + Send + 'static,
{
    if CAPTURING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("alcor-screenshot".into())
        .spawn(move || {
            struct Guard;
            impl Drop for Guard {
                fn drop(&mut self) {
                    CAPTURING.store(false, Ordering::Release);
                }
            }
            let _guard = Guard;
            let res = capture_once(&settings);
            on_done(res);
        });
    if spawned.is_err() {
        CAPTURING.store(false, Ordering::Release);
    }
}

fn capture_once(settings: &AlcorScreenshotSettings) -> Result<ScreenshotSuccess, ScreenshotFailure> {
    let displays = list_connected_displays();
    let cursor = current_cursor_pos();
    let target = resolve_target_monitor(&settings.target_monitor, &displays, cursor).ok_or_else(
        || ScreenshotFailure {
            reason_key: "no_display",
            detail: "No display available".into(),
        },
    )?;

    let include_cursor = settings.cursor_mode == "followScreen";
    let native_hdr = settings.hdr_mode == "nativeHdr";
    let need_sdr_copy = !native_hdr || settings.copy_to_clipboard;

    // Capture upright pixels at native physical resolution.
    // Prefer HDR-aware + rotation-aware one-shot DXGI capture; fall back to GDI BitBlt if busy/blocked.
    let mut frame = capture_dxgi_oneshot(&target, native_hdr, need_sdr_copy)
        .or_else(|_| {
            capture_gdi_oneshot(&target).map(|(rgba, width, height)| CapturedFrame {
                sdr_rgba: Some(rgba),
                hdr_rgba16: None,
                sdr_white_scale: 2.5,
                width,
                height,
            })
        })
        .map_err(|e| ScreenshotFailure {
            reason_key: "capture_failed",
            detail: format!("Screen capture failed: {e}"),
        })?;

    if include_cursor {
        if let Some(ref mut sdr) = frame.sdr_rgba {
            composite_visible_cursor(sdr, frame.width, frame.height, target.rect);
        }
        if let Some(ref mut hdr16) = frame.hdr_rgba16 {
            composite_visible_cursor_u16(
                hdr16,
                frame.width,
                frame.height,
                target.rect,
                frame.sdr_white_scale,
            );
        }
    }

    let base_dir_str =
        ensure_portable_replay_dir(&settings.save_dir, default_screenshot_save_dir());
    let out_dir = resolve_app_archive_dir(Path::new(&base_dir_str), settings.organize_by_app, None);
    if !out_dir.exists() && std::fs::create_dir_all(&out_dir).is_err() {
        return Err(ScreenshotFailure {
            reason_key: "dir_unwritable",
            detail: format!("Cannot create screenshot directory: {}", out_dir.display()),
        });
    }
    let out_path = next_screenshot_path(&out_dir);

    let mut copied_to_clipboard = false;
    if let Some(hdr16) = frame.hdr_rgba16 {
        let hdr_png = encode_hdr16_png_bytes(hdr16, frame.width, frame.height).map_err(|e| {
            ScreenshotFailure {
                reason_key: "encode_failed",
                detail: format!("HDR PNG encode failed: {e}"),
            }
        })?;
        write_png_atomic(&out_path, &hdr_png).map_err(|e| ScreenshotFailure {
            reason_key: "dir_unwritable",
            detail: format!("HDR PNG save failed: {e}"),
        })?;
        if settings.copy_to_clipboard {
            copied_to_clipboard = copy_png_and_dib_to_clipboard(
                &hdr_png,
                frame.sdr_rgba.as_deref(),
                frame.width,
                frame.height,
            )
            .is_ok();
        }
    } else if let Some(ref sdr) = frame.sdr_rgba {
        encode_lossless_png(sdr, frame.width, frame.height, &out_path).map_err(|e| {
            let reason_key = if out_dir.metadata().map(|m| m.permissions().readonly()).unwrap_or(false)
                || e.contains("denied")
                || e.contains("Access")
                || e.contains("system cannot find")
            {
                "dir_unwritable"
            } else {
                "encode_failed"
            };
            ScreenshotFailure {
                reason_key,
                detail: format!("PNG save failed: {e}"),
            }
        })?;
        if settings.copy_to_clipboard {
            copied_to_clipboard = copy_rgba_to_clipboard(sdr, frame.width, frame.height).is_ok();
        }
    } else {
        return Err(ScreenshotFailure {
            reason_key: "capture_failed",
            detail: "Captured frame had no pixel buffer".into(),
        });
    }

    Ok(ScreenshotSuccess {
        path: out_path,
        copied_to_clipboard,
    })
}

struct CapturedFrame {
    /// Tone-mapped or native SDR RGBA8 pixels.
    sdr_rgba: Option<Vec<u8>>,
    /// Native 16-bit BT.2020 ST.2084 PQ RGBA pixels when `nativeHdr` is selected on an HDR display.
    hdr_rgba16: Option<Vec<u16>>,
    sdr_white_scale: f32,
    width: u32,
    height: u32,
}

fn next_screenshot_path(out_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    let stem = unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        format!(
            "Alcor_Screenshot_{:04}{:02}{:02}_{:02}{:02}{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    };
    #[cfg(not(windows))]
    let stem = "Alcor_Screenshot".to_string();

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

fn write_png_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Alcor_Screenshot");
    let tmp = path.with_file_name(format!(".{stem}.{}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

fn encode_lossless_png(rgba: &[u8], width: u32, height: u32, path: &Path) -> Result<(), String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Alcor_Screenshot");
    let tmp = path.with_file_name(format!(".{stem}.{}.tmp.png", std::process::id()));
    if let Err(e) = image::save_buffer_with_format(
        &tmp,
        rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    ) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

/// Converts scRGB linear Rec.709 (1.0 = 80 nits SDR white) into BT.2020 ST.2084 PQ `u16` channels.
fn scrgb_linear_to_bt2020_pq16(r: f32, g: f32, b: f32) -> [u16; 3] {
    // Exact ITU-R BT.709 -> BT.2020 linear matrix.
    let r2020 = (0.6274040 * r + 0.3292820 * g + 0.0433136 * b).max(0.0);
    let g2020 = (0.0690970 * r + 0.9195400 * g + 0.0113612 * b).max(0.0);
    let b2020 = (0.0163916 * r + 0.0880132 * g + 0.8955950 * b).max(0.0);

    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 32.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 128.0;
    const C3: f64 = 2392.0 / 128.0;
    let pq = |lin: f32| -> u16 {
        let l = (f64::from(lin) * (80.0 / 10000.0)).clamp(0.0, 1.0);
        if l <= 0.0 {
            return 0;
        }
        let y = l.powf(M1);
        let v = ((C1 + C2 * y) / (1.0 + C3 * y)).powf(M2);
        (v.clamp(0.0, 1.0) * 65535.0).round() as u16
    };
    [pq(r2020), pq(g2020), pq(b2020)]
}

fn png_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Injects a PNG `cICP` chunk (`BT.2020` primaries = 9, `SMPTE ST 2084 PQ` transfer = 16,
/// `Identity RGB` matrix = 0, `Full range` = 1) immediately after `IHDR` so Windows 11 Photos,
/// Edge/Chrome, and HDR viewers render the 16-bit PNG in true HDR.
fn inject_png_cicp_hdr(png_bytes: &[u8]) -> Result<Vec<u8>, String> {
    // PNG signature (8) + IHDR length(4) + "IHDR"(4) + data(13) + crc(4) = 33 bytes
    if png_bytes.len() < 33 || &png_bytes[0..8] != b"\x89PNG\r\n\x1a\n" || &png_bytes[12..16] != b"IHDR" {
        return Err("invalid PNG header".into());
    }
    let ihdr_len = u32::from_be_bytes([png_bytes[8], png_bytes[9], png_bytes[10], png_bytes[11]]) as usize;
    let insert_at = 8 + 4 + 4 + ihdr_len + 4;
    if insert_at > png_bytes.len() {
        return Err("truncated PNG IHDR".into());
    }
    let cicp_body: [u8; 8] = [b'c', b'I', b'C', b'P', 9, 16, 0, 1];
    let crc = png_crc32(&cicp_body);
    let mut out = Vec::with_capacity(png_bytes.len() + 16);
    out.extend_from_slice(&png_bytes[..insert_at]);
    out.extend_from_slice(&4u32.to_be_bytes());
    out.extend_from_slice(&cicp_body);
    out.extend_from_slice(&crc.to_be_bytes());
    out.extend_from_slice(&png_bytes[insert_at..]);
    Ok(out)
}

fn encode_hdr16_png_bytes(
    rgba16: Vec<u16>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    use std::io::Cursor;
    let img: image::ImageBuffer<image::Rgba<u16>, Vec<u16>> =
        image::ImageBuffer::from_raw(width, height, rgba16)
            .ok_or_else(|| "invalid RGBA16 dimensions".to_string())?;
    let mut raw_png = Cursor::new(Vec::with_capacity((width as usize) * (height as usize) * 4));
    img.write_to(&mut raw_png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    inject_png_cicp_hdr(raw_png.get_ref())
}

fn rotate_rgba16_upright(src: &[u16], src_w: u32, src_h: u32, rot_mode: i32) -> (Vec<u16>, u32, u32) {
    let (sw, sh) = (src_w as usize, src_h as usize);
    match rot_mode {
        2 => {
            let (dw, dh) = (sh, sw);
            let mut dst = vec![0u16; dw * dh * 4];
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
        3 => {
            let mut dst = vec![0u16; sw * sh * 4];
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
        4 => {
            let (dw, dh) = (sh, sw);
            let mut dst = vec![0u16; dw * dh * 4];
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

/// Queries cursor hotspot and actual bitmap patch size (`32..=256`, supporting high-DPI /
/// accessibility cursors without clipping) from `ICONINFO`, freeing the icon bitmaps cleanly.
#[cfg(windows)]
unsafe fn query_cursor_metrics(
    hcursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR,
) -> (i32, i32, i32, i32) {
    use windows::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW};
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};

    let mut icon_info = ICONINFO::default();
    if unsafe { GetIconInfo(hcursor.into(), &mut icon_info) }.is_err() {
        return (0, 0, 64, 64);
    }
    let mut bw = 64i32;
    let mut bh = 64i32;
    let mut bmp = BITMAP::default();
    if !icon_info.hbmColor.is_invalid() {
        if unsafe {
            GetObjectW(
                icon_info.hbmColor.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bmp as *mut BITMAP).cast()),
            )
        } > 0
        {
            bw = bmp.bmWidth.abs().clamp(32, 256);
            bh = bmp.bmHeight.abs().clamp(32, 256);
        }
        unsafe {
            let _ = DeleteObject(icon_info.hbmColor.into());
        }
    } else if !icon_info.hbmMask.is_invalid() {
        if unsafe {
            GetObjectW(
                icon_info.hbmMask.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bmp as *mut BITMAP).cast()),
            )
        } > 0
        {
            bw = bmp.bmWidth.abs().clamp(32, 256);
            bh = (bmp.bmHeight.abs() / 2).clamp(32, 256);
        }
    }
    if !icon_info.hbmMask.is_invalid() {
        unsafe {
            let _ = DeleteObject(icon_info.hbmMask.into());
        }
    }
    (icon_info.xHotspot as i32, icon_info.yHotspot as i32, bw, bh)
}

/// Composites the SDR cursor onto a 16-bit BT.2020 PQ buffer at the display's configured SDR white level,
/// using dual-matte (black + white DIB) alpha recovery so untouched pixels preserve HDR verbatim.
#[cfg(windows)]
fn composite_visible_cursor_u16(
    hdr16: &mut [u16],
    img_w: u32,
    img_h: u32,
    mon_rect: [i32; 4],
    sdr_white_scale: f32,
) {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo,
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
        let (hx, hy, patch_w, patch_h) = query_cursor_metrics(ci.hCursor);
        let cx = ci.ptScreenPos.x - mon_rect[0] - hx;
        let cy = ci.ptScreenPos.y - mon_rect[1] - hy;
        if cx + patch_w <= 0 || cy + patch_h <= 0 || cx >= img_w as i32 || cy >= img_h as i32 {
            return;
        }

        let render_on_bg = |bg_byte: u8| -> Option<Vec<u8>> {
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
                return None;
            };
            let old = SelectObject(mem_dc, hbmp.into());
            let mut out = None;
            if !bits.is_null() {
                let len = (patch_w * patch_h * 4) as usize;
                let slice = std::slice::from_raw_parts_mut(bits as *mut u8, len);
                slice.fill(bg_byte);
                if DrawIconEx(
                    mem_dc,
                    0,
                    0,
                    ci.hCursor.into(),
                    patch_w,
                    patch_h,
                    0,
                    None,
                    DI_NORMAL,
                )
                .is_ok()
                {
                    out = Some(slice.to_vec());
                }
            }
            SelectObject(mem_dc, old);
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(mem_dc);
            out
        };

        let (Some(on_black), Some(on_white)) = (render_on_bg(0), render_on_bg(255)) else {
            return;
        };

        let white_scale = sdr_white_scale.clamp(1.0, 6.0);
        let srgb_to_lin = |c: f32| -> f32 {
            let c = c.clamp(0.0, 1.0);
            let lin = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
            lin * white_scale
        };

        for py in 0..patch_h {
            let sy = cy + py;
            if sy < 0 || sy >= img_h as i32 {
                continue;
            }
            for px in 0..patch_w {
                let sx = cx + px;
                if sx < 0 || sx >= img_w as i32 {
                    continue;
                }
                let si = (py as usize * patch_w as usize + px as usize) * 4;
                // DIB is BGRA
                let (bb, bg, br) = (on_black[si], on_black[si + 1], on_black[si + 2]);
                let (wb, wg, wr) = (on_white[si], on_white[si + 1], on_white[si + 2]);
                if br == 0 && bg == 0 && bb == 0 && wr == 255 && wg == 255 && wb == 255 {
                    continue;
                }
                let diff = (f32::from(wr) - f32::from(br))
                    + (f32::from(wg) - f32::from(bg))
                    + (f32::from(wb) - f32::from(bb));
                let alpha = (1.0 - diff / (3.0 * 255.0)).clamp(0.0, 1.0);
                if alpha <= 0.01 {
                    continue;
                }
                let fr = (f32::from(br) / 255.0 / alpha).clamp(0.0, 1.0);
                let fg = (f32::from(bg) / 255.0 / alpha).clamp(0.0, 1.0);
                let fb = (f32::from(bb) / 255.0 / alpha).clamp(0.0, 1.0);
                let [pr, pg, pb] =
                    scrgb_linear_to_bt2020_pq16(srgb_to_lin(fr), srgb_to_lin(fg), srgb_to_lin(fb));
                let di = (sy as usize * img_w as usize + sx as usize) * 4;
                if alpha >= 0.99 {
                    hdr16[di] = pr;
                    hdr16[di + 1] = pg;
                    hdr16[di + 2] = pb;
                    hdr16[di + 3] = 65535;
                } else {
                    let inv = 1.0 - alpha;
                    hdr16[di] = (f32::from(pr) * alpha + f32::from(hdr16[di]) * inv).round() as u16;
                    hdr16[di + 1] =
                        (f32::from(pg) * alpha + f32::from(hdr16[di + 1]) * inv).round() as u16;
                    hdr16[di + 2] =
                        (f32::from(pb) * alpha + f32::from(hdr16[di + 2]) * inv).round() as u16;
                    hdr16[di + 3] = 65535;
                }
            }
        }
    }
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

/// Queries Windows' configured SDR content white level (in scRGB units where 1.0 = 80 nits)
/// for `device_name`, falling back to 2.5 (200 nits) when unavailable.
#[cfg(windows)]
fn query_sdr_white_level_scale(device_name: &str) -> f32 {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo,
        GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };

    unsafe {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count).0
            != 0
            || path_count == 0
        {
            return 2.5;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
        .0 != 0
        {
            return 2.5;
        }
        for path in paths.iter().take(path_count as usize) {
            let mut src_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut src_name.header) != 0 {
                continue;
            }
            let len = src_name
                .viewGdiDeviceName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(src_name.viewGdiDeviceName.len());
            let gdi = String::from_utf16_lossy(&src_name.viewGdiDeviceName[..len]);
            if !gdi.eq_ignore_ascii_case(device_name) {
                continue;
            }
            let mut sdr_white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut sdr_white.header) == 0
                && sdr_white.SDRWhiteLevel >= 1000
            {
                // SDRWhiteLevel is encoded in 1/1000ths of 80 nits (e.g. 3000 = 240 nits -> 3.0 scRGB).
                return (sdr_white.SDRWhiteLevel as f32 / 1000.0).clamp(1.0, 6.0);
            }
        }
    }
    2.5
}

/// Converts a single scRGB linear HDR float channel (normalized by Windows SDR white level)
/// into sRGB u8 with smooth highlight roll-off so HDR screenshots match SDR desktop brightness.
fn hdr_linear_to_srgb_u8(linear: f32, sdr_white_scale: f32) -> u8 {
    let x = (linear / sdr_white_scale.max(1.0)).max(0.0);
    // Soft Reinhard-extended roll-off above 0.85 preserves SDR colors verbatim while compressing HDR peaks.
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
fn capture_dxgi_oneshot(
    target: &ConnectedDisplay,
    native_hdr: bool,
    need_sdr_copy: bool,
) -> Result<CapturedFrame, String> {
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
        D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        D3D11CreateDevice, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_MODE_ROTATION_ROTATE90,
        DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1,
        IDXGIOutput5, IDXGIOutput6,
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

        let output_is_hdr = output
            .cast::<IDXGIOutput6>()
            .ok()
            .and_then(|o6| o6.GetDesc1().ok())
            .is_some_and(|d1| d1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
        let want_native_hdr = native_hdr && output_is_hdr;

        let dupl = if let Ok(out5) = output.cast::<IDXGIOutput5>() {
            let res = if output_is_hdr {
                let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
                out5.DuplicateOutput1(&device, 0, &formats)
            } else {
                let formats = [DXGI_FORMAT_B8G8R8A8_UNORM];
                out5.DuplicateOutput1(&device, 0, &formats)
            };
            match res {
                Ok(d) => d,
                Err(_) => {
                    let out1 = output.cast::<IDXGIOutput1>().map_err(|e| e.to_string())?;
                    out1.DuplicateOutput(&device).map_err(|e| e.to_string())?
                }
            }
        } else {
            let out1 = output.cast::<IDXGIOutput1>().map_err(|e| e.to_string())?;
            out1.DuplicateOutput(&device).map_err(|e| e.to_string())?
        };
        let dupl_rot = dupl.GetDesc().Rotation.0;
        let rot_mode = if dupl_rot != 0 { dupl_rot } else { rot_mode };

        // Acquire a real desktop frame while guarding against BOTH DXGI quirks:
        // 1. On fresh DuplicateOutput1, attempt 0 with LastPresentTime == 0 may be an empty
        //    metadata-only frame while DWM presents on attempt 1 (~16-50ms later).
        // 2. On a truly static HDR desktop, attempt 0 already holds the valid frame and
        //    subsequent attempts time out.
        // Solution: if attempt 0 has LastPresentTime == 0 && AccumulatedFrames == 0, copy it
        // into a staging texture as a fallback, release the DXGI frame, and probe once more
        // (60ms) for a fresh present. If a fresh frame arrives, copy and use it; otherwise
        // fall back to the already-captured staging copy (never stalling into washed-out GDI).
        let mut staging_out: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)> = None;
        for attempt in 0..3 {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            let wait_ms = if attempt == 0 {
                80
            } else if staging_out.is_some() {
                60
            } else {
                40
            };
            match dupl.AcquireNextFrame(wait_ms, &mut info, &mut res) {
                Ok(()) => {
                    let mut copied_this = false;
                    if let Some(r) = res
                        && let Ok(tex) = r.cast::<ID3D11Texture2D>()
                    {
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
                        let mut stg: Option<ID3D11Texture2D> = None;
                        if device
                            .CreateTexture2D(&staging_desc, None, Some(&mut stg))
                            .is_ok()
                            && let Some(stg_tex) = stg
                        {
                            ctx.CopyResource(&stg_tex, &tex);
                            staging_out = Some((stg_tex, desc));
                            copied_this = true;
                        }
                    }
                    let _ = dupl.ReleaseFrame();
                    if copied_this
                        && (info.LastPresentTime != 0 || info.AccumulatedFrames > 0 || attempt >= 1)
                    {
                        break;
                    }
                }
                Err(_) => {
                    if staging_out.is_some() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }
        let (staging, desc) =
            staging_out.ok_or_else(|| "DXGI AcquireNextFrame returned no frame".to_string())?;

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| e.to_string())?;

        let w = desc.Width as usize;
        let h = desc.Height as usize;
        let pitch = mapped.RowPitch as usize;
        let mut sdr_white_scale = 2.5f32;
        let (mut sdr_rgba, mut hdr_rgba16) = if desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            sdr_white_scale = query_sdr_white_level_scale(&target.device_name);
            let base = mapped.pData as *const u8;
            if want_native_hdr {
                let mut hdr = vec![0u16; w * h * 4];
                // Only build the extra 4K tone-mapped SDR RGBA copy when clipboard copy is enabled.
                let mut sdr = need_sdr_copy.then(|| vec![0u8; w * h * 4]);
                for y in 0..h {
                    let row = base.add(y * pitch) as *const u16;
                    for x in 0..w {
                        let p = row.add(x * 4);
                        let rf = f16_to_f32(*p);
                        let gf = f16_to_f32(*p.add(1));
                        let bf = f16_to_f32(*p.add(2));
                        let [pr, pg, pb] = scrgb_linear_to_bt2020_pq16(rf, gf, bf);
                        let di = (y * w + x) * 4;
                        hdr[di] = pr;
                        hdr[di + 1] = pg;
                        hdr[di + 2] = pb;
                        hdr[di + 3] = 65535;
                        if let Some(ref mut sdr_buf) = sdr {
                            sdr_buf[di] = hdr_linear_to_srgb_u8(rf, sdr_white_scale);
                            sdr_buf[di + 1] = hdr_linear_to_srgb_u8(gf, sdr_white_scale);
                            sdr_buf[di + 2] = hdr_linear_to_srgb_u8(bf, sdr_white_scale);
                            sdr_buf[di + 3] = 255;
                        }
                    }
                }
                (sdr, Some(hdr))
            } else {
                let mut rgba = vec![0u8; w * h * 4];
                for y in 0..h {
                    let row = base.add(y * pitch) as *const u16;
                    for x in 0..w {
                        let p = row.add(x * 4);
                        let r = hdr_linear_to_srgb_u8(f16_to_f32(*p), sdr_white_scale);
                        let g = hdr_linear_to_srgb_u8(f16_to_f32(*p.add(1)), sdr_white_scale);
                        let b = hdr_linear_to_srgb_u8(f16_to_f32(*p.add(2)), sdr_white_scale);
                        let di = (y * w + x) * 4;
                        rgba[di] = r;
                        rgba[di + 1] = g;
                        rgba[di + 2] = b;
                        rgba[di + 3] = 255;
                    }
                }
                (Some(rgba), None)
            }
        } else {
            let mut rgba = vec![0u8; w * h * 4];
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
            (Some(rgba), None)
        };
        ctx.Unmap(&staging, 0);

        // Rotate upright only if DXGI delivered unrotated surface dimensions.
        let needs_rot = (rot_mode == DXGI_MODE_ROTATION_ROTATE90.0
            || rot_mode == DXGI_MODE_ROTATION_ROTATE270.0)
            && (desc.Width != desk_w || desc.Height != desk_h)
            || rot_mode == DXGI_MODE_ROTATION_ROTATE180.0;
        let (mut out_w, mut out_h) = (desc.Width, desc.Height);
        if needs_rot {
            if let Some(sdr) = sdr_rgba.take() {
                let (rot, rw, rh) = rotate_rgba_upright(&sdr, desc.Width, desc.Height, rot_mode);
                sdr_rgba = Some(rot);
                out_w = rw;
                out_h = rh;
            }
            if let Some(hdr) = hdr_rgba16.take() {
                let (rot, rw, rh) = rotate_rgba16_upright(&hdr, desc.Width, desc.Height, rot_mode);
                hdr_rgba16 = Some(rot);
                out_w = rw;
                out_h = rh;
            }
        }
        Ok(CapturedFrame {
            sdr_rgba,
            hdr_rgba16,
            sdr_white_scale,
            width: out_w,
            height: out_h,
        })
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
        CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo,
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
        let (hx, hy, patch_w, patch_h) = query_cursor_metrics(ci.hCursor);
        let cx = ci.ptScreenPos.x - mon_rect[0] - hx;
        let cy = ci.ptScreenPos.y - mon_rect[1] - hy;
        if cx + patch_w <= 0 || cy + patch_h <= 0 || cx >= w as i32 || cy >= h as i32 {
            return;
        }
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
            if DrawIconEx(
                mem_dc,
                0,
                0,
                ci.hCursor.into(),
                patch_w,
                patch_h,
                0,
                None,
                DI_NORMAL,
            )
            .is_ok()
            {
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

/// Places encoded 16-bit HDR PNG bytes (`"PNG"`) AND an optional tone-mapped `CF_DIB` fallback
/// onto the Windows clipboard in one session so both HDR-aware editors and standard chat/doc apps
/// (WeChat, QQ, Paint, Word) paste cleanly.
#[cfg(windows)]
fn copy_png_and_dib_to_clipboard(
    png_bytes: &[u8],
    sdr_rgba: Option<&[u8]>,
    width: u32,
    height: u32,
) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::core::w;

    const CF_DIB: u32 = 8;

    unsafe {
        let cf_png = RegisterClipboardFormatW(w!("PNG"));
        if cf_png == 0 {
            return Err("RegisterClipboardFormatW(PNG) failed".into());
        }
        let hmem_png = GlobalAlloc(GMEM_MOVEABLE, png_bytes.len()).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(hmem_png) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem_png));
            return Err("GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(png_bytes.as_ptr(), ptr, png_bytes.len());
        let _ = GlobalUnlock(hmem_png);

        let mut hmem_dib = None;
        if let Some(rgba) = sdr_rgba {
            let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
            let img_bytes = (width as usize) * (height as usize) * 4;
            if rgba.len() >= img_bytes {
                if let Ok(hd) = GlobalAlloc(GMEM_MOVEABLE, hdr_size + img_bytes) {
                    let p = GlobalLock(hd) as *mut u8;
                    if !p.is_null() {
                        let hdr = BITMAPINFOHEADER {
                            biSize: hdr_size as u32,
                            biWidth: width as i32,
                            biHeight: height as i32,
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            biSizeImage: img_bytes as u32,
                            ..Default::default()
                        };
                        std::ptr::copy_nonoverlapping(&hdr as *const _ as *const u8, p, hdr_size);
                        let dst = std::slice::from_raw_parts_mut(p.add(hdr_size), img_bytes);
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
                        let _ = GlobalUnlock(hd);
                        hmem_dib = Some(hd);
                    } else {
                        let _ = GlobalFree(Some(hd));
                    }
                }
            }
        }

        if OpenClipboard(None).is_err() {
            let _ = GlobalFree(Some(hmem_png));
            if let Some(hd) = hmem_dib {
                let _ = GlobalFree(Some(hd));
            }
            return Err("OpenClipboard failed".into());
        }
        let _ = EmptyClipboard();
        let res_png = SetClipboardData(cf_png, Some(HANDLE(hmem_png.0)));
        if res_png.is_err() {
            let _ = GlobalFree(Some(hmem_png));
        }
        if let Some(hd) = hmem_dib {
            if SetClipboardData(CF_DIB, Some(HANDLE(hd.0))).is_err() {
                let _ = GlobalFree(Some(hd));
            }
        }
        let _ = CloseClipboard();
        res_png.map(|_| ()).map_err(|_| "SetClipboardData(PNG) failed".into())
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
        assert_eq!(hdr_linear_to_srgb_u8(0.0, 1.0), 0);
        let mid = hdr_linear_to_srgb_u8(0.5, 1.0);
        assert!(mid > 175 && mid < 200);
        let peak = hdr_linear_to_srgb_u8(4.0, 1.0);
        assert!(peak >= 245);
    }

    #[test]
    fn hdr16_bt2020_pq_and_cicp_chunk_injection() {
        let black = scrgb_linear_to_bt2020_pq16(0.0, 0.0, 0.0);
        assert_eq!(black, [0, 0, 0]);
        // 1.0 scRGB = 80 nits SDR white (~49% PQ signal)
        let sdr_white = scrgb_linear_to_bt2020_pq16(1.0, 1.0, 1.0);
        assert!(sdr_white[0] > 28000 && sdr_white[0] < 36000);
        // 12.5 scRGB = 1000 nits HDR peak (~75% PQ signal)
        let hdr_peak = scrgb_linear_to_bt2020_pq16(12.5, 12.5, 12.5);
        assert!(hdr_peak[0] > 46000 && hdr_peak[0] < 53000);
        // Verify direct encode_hdr16_png_bytes emits valid PNG with cICP right after IHDR
        let hdr_png = encode_hdr16_png_bytes(
            vec![
                hdr_peak[0], hdr_peak[1], hdr_peak[2], 65535,
                hdr_peak[0], hdr_peak[1], hdr_peak[2], 65535,
                hdr_peak[0], hdr_peak[1], hdr_peak[2], 65535,
                hdr_peak[0], hdr_peak[1], hdr_peak[2], 65535,
            ],
            2,
            2,
        )
        .unwrap();
        assert_eq!(&hdr_png[0..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&hdr_png[37..41], b"cICP");
        assert_eq!(&hdr_png[41..45], &[9, 16, 0, 1]);
    }
}
