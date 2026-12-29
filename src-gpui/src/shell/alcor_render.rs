//! High-DPI premultiplied software canvas & Win32 layered-window presenter
//! shared by Alcor's FluentFlyout taskbar player, media flyout card, lock keys
//! pill, and always-topmost system status flyout.

use super::taskbar_draw::Painter;
use alcor_media::smtc::DecodedBitmap;
use windows::Win32::Foundation::{HWND, LUID, POINT, SIZE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter1, IDXGIDevice,
    IDXGIDevice3, IDXGIFactory1, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, HMONITOR, ReleaseDC, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::Interface;

pub type Rgb = [f32; 3];

pub fn rgb_hex(v: u32) -> Rgb {
    [
        ((v >> 16) & 255) as f32 / 255.0,
        ((v >> 8) & 255) as f32 / 255.0,
        (v & 255) as f32 / 255.0,
    ]
}

static ACCENT_CACHE: std::sync::Mutex<Option<(std::time::Instant, Rgb, Rgb)>> =
    std::sync::Mutex::new(None);

/// Clears the cached Windows system accent color (called on `WM_SETTINGCHANGE` / theme sync).
pub fn invalidate_system_accent_cache() {
    if let Ok(mut g) = ACCENT_CACHE.lock() {
        *g = None;
    }
}

fn read_system_accent_pair() -> (Rgb, Rgb) {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    if let Ok(ui) = UISettings::new() {
        let light = ui
            .GetColorValue(UIColorType::Accent)
            .ok()
            .map(|c| [c.R as f32 / 255.0, c.G as f32 / 255.0, c.B as f32 / 255.0]);
        let dark = ui
            .GetColorValue(UIColorType::AccentLight2)
            .ok()
            .map(|c| [c.R as f32 / 255.0, c.G as f32 / 255.0, c.B as f32 / 255.0]);
        if let (Some(l), Some(d)) = (light, dark) {
            return (l, d);
        }
    }
    // Registry fallback: HKCU\Software\Microsoft\Windows\DWM\AccentColor (ABGR u32)
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut abgr = 0u32;
    let mut size = 4u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut abgr).cast()),
            Some(&mut size),
        )
        .is_ok()
    };
    if ok && abgr != 0 {
        let r = (abgr & 0xFF) as f32 / 255.0;
        let g = ((abgr >> 8) & 0xFF) as f32 / 255.0;
        let b = ((abgr >> 16) & 0xFF) as f32 / 255.0;
        let dark = [
            (r + (1.0 - r) * 0.28).clamp(0.0, 1.0),
            (g + (1.0 - g) * 0.28).clamp(0.0, 1.0),
            (b + (1.0 - b) * 0.28).clamp(0.0, 1.0),
        ];
        return ([r, g, b], dark);
    }
    (rgb_hex(0x0067C0), rgb_hex(0x60CDFF))
}

/// Reads the live Windows system accent color (`AccentLight2` on dark surfaces,
/// `Accent` on light surfaces) with a 5-second cache so per-frame paints never
/// re-activate WinRT `UISettings` over RPC.
pub fn system_accent_rgb(on_dark_surface: bool) -> Rgb {
    if let Ok(g) = ACCENT_CACHE.lock() {
        if let Some((at, light, dark)) = *g {
            if at.elapsed() < std::time::Duration::from_secs(5) {
                return if on_dark_surface { dark } else { light };
            }
        }
    }
    let (light, dark) = read_system_accent_pair();
    if let Ok(mut g) = ACCENT_CACHE.lock() {
        *g = Some((std::time::Instant::now(), light, dark));
    }
    if on_dark_surface { dark } else { light }
}

/// Premultiplied linear-ish float canvas (R, G, B, A) matching `taskbar_draw::Painter`.
pub struct Canvas {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<[f32; 4]>,
}

impl Canvas {
    pub fn empty() -> Self {
        Self {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        }
    }

    pub fn new(width: i32, height: i32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        Self {
            width: w,
            height: h,
            pixels: vec![[0.0; 4]; (w * h) as usize],
        }
    }

    /// Reuses the existing pixel allocation when dimensions match, clearing to transparent black.
    pub fn reset(&mut self, width: i32, height: i32) {
        let w = width.max(1);
        let h = height.max(1);
        self.width = w;
        self.height = h;
        let len = (w * h) as usize;
        if self.pixels.len() == len {
            self.pixels.fill([0.0; 4]);
        } else {
            self.pixels.clear();
            self.pixels.resize(len, [0.0; 4]);
        }
    }

    #[inline]
    fn blend_at(&mut self, x: i32, y: i32, color: Rgb, a: f32) {
        if a <= 0.0001 || x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let a = a.min(1.0);
        let p = &mut self.pixels[(y * self.width + x) as usize];
        for c in 0..3 {
            p[c] = color[c] * a + p[c] * (1.0 - a);
        }
        p[3] = a + p[3] * (1.0 - a);
    }

    pub fn fill_rounded_rect(&mut self, rect: [f32; 4], radius: f32, color: Rgb, alpha: f32) {
        if alpha <= 0.0001 {
            return;
        }
        let [l, t, r, b] = rect;
        let x0 = (l.floor() as i32).max(0);
        let y0 = (t.floor() as i32).max(0);
        let x1 = (r.ceil() as i32).min(self.width);
        let y1 = (b.ceil() as i32).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let a = alpha.min(1.0);
        let inv_a = 1.0 - a;
        let src_r = color[0] * a;
        let src_g = color[1] * a;
        let src_b = color[2] * a;

        // Interior rectangle strictly inside the corner radius + 1px AA margin has exact cov == 1.0,
        // bypassing per-pixel `sqrt()` evaluation for ~85% of pixels in cards/pills.
        let r_pad = radius.max(0.0) + 1.0;
        let in_x0 = ((l + r_pad).ceil() as i32).clamp(x0, x1);
        let in_x1 = ((r - r_pad).floor() as i32).clamp(in_x0, x1);
        let in_y0 = ((t + r_pad).ceil() as i32).clamp(y0, y1);
        let in_y1 = ((b - r_pad).floor() as i32).clamp(in_y0, y1);
        let w = self.width as usize;

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            if y >= in_y0 && y < in_y1 && in_x1 > in_x0 {
                for x in x0..in_x0 {
                    let cov = rounded_cov(x as f32 + 0.5, py, rect, radius);
                    if cov > 0.0 {
                        self.blend_at(x, y, color, a * cov);
                    }
                }
                let row = y as usize * w;
                for p in &mut self.pixels[row + in_x0 as usize..row + in_x1 as usize] {
                    p[0] = src_r + p[0] * inv_a;
                    p[1] = src_g + p[1] * inv_a;
                    p[2] = src_b + p[2] * inv_a;
                    p[3] = a + p[3] * inv_a;
                }
                for x in in_x1..x1 {
                    let cov = rounded_cov(x as f32 + 0.5, py, rect, radius);
                    if cov > 0.0 {
                        self.blend_at(x, y, color, a * cov);
                    }
                }
            } else {
                for x in x0..x1 {
                    let cov = rounded_cov(x as f32 + 0.5, py, rect, radius);
                    if cov > 0.0 {
                        self.blend_at(x, y, color, a * cov);
                    }
                }
            }
        }
    }

    pub fn stroke_rounded_rect(
        &mut self,
        rect: [f32; 4],
        radius: f32,
        thickness: f32,
        color: Rgb,
        alpha: f32,
    ) {
        if alpha <= 0.0001 || thickness <= 0.0 {
            return;
        }
        let [l, t, r, b] = rect;
        let inner = [l + thickness, t + thickness, r - thickness, b - thickness];
        let inner_r = (radius - thickness).max(0.0);
        let x0 = (l.floor() as i32).max(0);
        let y0 = (t.floor() as i32).max(0);
        let x1 = (r.ceil() as i32).min(self.width);
        let y1 = (b.ceil() as i32).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // Interior strictly inside the inner rounded rect has outer == 1 && inside == 1 (ring == 0).
        // Skipping it avoids ~95% of redundant per-pixel sqrt() calls on cards and borders.
        let pad = thickness + inner_r + 1.5;
        let in_x0 = ((l + pad).ceil() as i32).clamp(x0, x1);
        let in_x1 = ((r - pad).floor() as i32).clamp(in_x0, x1);
        let in_y0 = ((t + pad).ceil() as i32).clamp(y0, y1);
        let in_y1 = ((b - pad).floor() as i32).clamp(in_y0, y1);

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            if y >= in_y0 && y < in_y1 && in_x1 > in_x0 {
                for x in x0..in_x0 {
                    let px = x as f32 + 0.5;
                    let outer = rounded_cov(px, py, rect, radius);
                    let inside = rounded_cov(px, py, inner, inner_r);
                    let ring = (outer - inside).clamp(0.0, 1.0);
                    if ring > 0.0 {
                        self.blend_at(x, y, color, alpha * ring);
                    }
                }
                for x in in_x1..x1 {
                    let px = x as f32 + 0.5;
                    let outer = rounded_cov(px, py, rect, radius);
                    let inside = rounded_cov(px, py, inner, inner_r);
                    let ring = (outer - inside).clamp(0.0, 1.0);
                    if ring > 0.0 {
                        self.blend_at(x, y, color, alpha * ring);
                    }
                }
            } else {
                for x in x0..x1 {
                    let px = x as f32 + 0.5;
                    let outer = rounded_cov(px, py, rect, radius);
                    let inside = rounded_cov(px, py, inner, inner_r);
                    let ring = (outer - inside).clamp(0.0, 1.0);
                    if ring > 0.0 {
                        self.blend_at(x, y, color, alpha * ring);
                    }
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgb, alpha: f32) {
        self.fill_rounded_rect(
            [cx - radius, cy - radius, cx + radius, cy + radius],
            radius,
            color,
            alpha,
        );
    }

    pub fn draw_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        color: Rgb,
        alpha: f32,
    ) {
        let half = width * 0.5;
        let min_x = ((x0.min(x1) - half - 1.0).floor() as i32).max(0);
        let max_x = ((x0.max(x1) + half + 1.0).ceil() as i32).min(self.width);
        let min_y = ((y0.min(y1) - half - 1.0).floor() as i32).max(0);
        let max_y = ((y0.max(y1) + half + 1.0).ceil() as i32).min(self.height);
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len2 = (dx * dx + dy * dy).max(0.0001);
        for y in min_y..max_y {
            for x in min_x..max_x {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let t = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
                let proj_x = x0 + t * dx;
                let proj_y = y0 + t * dy;
                let d = ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt();
                let cov = (0.5 + half - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_at(x, y, color, alpha * cov);
                }
            }
        }
    }

    pub fn fill_triangle(&mut self, a: [f32; 2], b: [f32; 2], c: [f32; 2], color: Rgb, alpha: f32) {
        let min_x = (a[0].min(b[0]).min(c[0]).floor() as i32 - 1).max(0);
        let max_x = (a[0].max(b[0]).max(c[0]).ceil() as i32 + 1).min(self.width);
        let min_y = (a[1].min(b[1]).min(c[1]).floor() as i32 - 1).max(0);
        let max_y = (a[1].max(b[1]).max(c[1]).ceil() as i32 + 1).min(self.height);
        for y in min_y..max_y {
            for x in min_x..max_x {
                // 4x4 supersampling for razor-sharp crisp icons
                let mut hits = 0u32;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let px = x as f32 + (sx as f32 + 0.5) * 0.25;
                        let py = y as f32 + (sy as f32 + 0.5) * 0.25;
                        if point_in_tri([px, py], a, b, c) {
                            hits += 1;
                        }
                    }
                }
                if hits > 0 {
                    self.blend_at(x, y, color, alpha * (hits as f32 / 16.0));
                }
            }
        }
    }

    /// Draws a decoded premultiplied BGRA album cover scaled with bilinear filtering and rounded corners.
    pub fn draw_rounded_bitmap(
        &mut self,
        bmp: &DecodedBitmap,
        rect: [f32; 4],
        radius: f32,
        alpha: f32,
    ) {
        if bmp.width == 0 || bmp.height == 0 || alpha <= 0.0001 {
            return;
        }
        let [l, t, r, b] = rect;
        let rw = (r - l).max(1.0);
        let rh = (b - t).max(1.0);
        // Center-crop square/aspect fill
        let src_aspect = bmp.width as f32 / bmp.height as f32;
        let dst_aspect = rw / rh;
        let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
            let w = bmp.height as f32 * dst_aspect;
            ((bmp.width as f32 - w) * 0.5, 0.0, w, bmp.height as f32)
        } else {
            let h = bmp.width as f32 / dst_aspect;
            (0.0, (bmp.height as f32 - h) * 0.5, bmp.width as f32, h)
        };

        let x0 = (l.floor() as i32).max(0);
        let y0 = (t.floor() as i32).max(0);
        let x1 = (r.ceil() as i32).min(self.width);
        let y1 = (b.ceil() as i32).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let r_pad = radius.max(0.0) + 1.0;
        let in_x0 = ((l + r_pad).ceil() as i32).clamp(x0, x1);
        let in_x1 = ((r - r_pad).floor() as i32).clamp(in_x0, x1);
        let in_y0 = ((t + r_pad).ceil() as i32).clamp(y0, y1);
        let in_y1 = ((b - r_pad).floor() as i32).clamp(in_y0, y1);
        let inv_rw = 1.0 / rw;
        let inv_rh = 1.0 / rh;
        let max_sx = (bmp.width - 1) as f32;
        let max_sy = (bmp.height - 1) as f32;
        let w = self.width as usize;

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let v = ((py - t) * inv_rh).clamp(0.0, 1.0);
            let sy = (crop_y + v * crop_h - 0.5).clamp(0.0, max_sy);
            let y_inner = y >= in_y0 && y < in_y1;
            let row = y as usize * w;
            for x in x0..x1 {
                let cov = if y_inner && x >= in_x0 && x < in_x1 {
                    1.0
                } else {
                    rounded_cov(x as f32 + 0.5, py, rect, radius)
                };
                if cov <= 0.0 {
                    continue;
                }
                let u = ((x as f32 + 0.5 - l) * inv_rw).clamp(0.0, 1.0);
                let sx = (crop_x + u * crop_w - 0.5).clamp(0.0, max_sx);
                let [sr, sg, sb, sa] = sample_pbgra_bilinear(bmp, sx, sy);
                let mask = cov * alpha;
                let a = sa * mask;
                let inv_a = 1.0 - a;
                let dst = &mut self.pixels[row + x as usize];
                dst[0] = sr * mask + dst[0] * inv_a;
                dst[1] = sg * mask + dst[1] * inv_a;
                dst[2] = sb * mask + dst[2] * inv_a;
                dst[3] = a + dst[3] * inv_a;
            }
        }
    }

    /// Subtle ambient radial glow extracted from album art's average color (FluentFlyout MainWindow).
    pub fn fill_ambient_glow(&mut self, rect: [f32; 4], radius: f32, glow_rgb: Rgb, strength: f32) {
        if strength <= 0.0001 {
            return;
        }
        let [l, t, r, b] = rect;
        let cx = l + (r - l) * 0.25;
        let cy = t + (b - t) * 0.45;
        let rad = (r - l).max(b - t) * 0.75;
        if rad <= 0.001 {
            return;
        }
        let rad2 = rad * rad;
        let inv_rad = 1.0 / rad;
        let x0 = (l.floor() as i32).max(0);
        let y0 = (t.floor() as i32).max(0);
        let x1 = (r.ceil() as i32).min(self.width);
        let y1 = (b.ceil() as i32).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let r_pad = radius.max(0.0) + 1.0;
        let in_x0 = ((l + r_pad).ceil() as i32).clamp(x0, x1);
        let in_x1 = ((r - r_pad).floor() as i32).clamp(in_x0, x1);
        let in_y0 = ((t + r_pad).ceil() as i32).clamp(y0, y1);
        let in_y1 = ((b - r_pad).floor() as i32).clamp(in_y0, y1);
        let no_radius = radius <= 0.0;
        let w = self.width as usize;

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = py - cy;
            let dy2 = dy * dy;
            if dy2 >= rad2 {
                continue;
            }
            let y_inner = no_radius || (y >= in_y0 && y < in_y1);
            let row = y as usize * w;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let dx = px - cx;
                let d2 = dx * dx + dy2;
                if d2 >= rad2 {
                    continue;
                }
                let cov = if no_radius || (y_inner && x >= in_x0 && x < in_x1) {
                    1.0
                } else {
                    rounded_cov(px, py, rect, radius)
                };
                if cov <= 0.0 {
                    continue;
                }
                let t_fall = 1.0 - d2.sqrt() * inv_rad;
                let falloff = t_fall * t_fall;
                if falloff > 0.001 {
                    let a = (cov * strength * falloff).min(1.0);
                    let inv_a = 1.0 - a;
                    let p = &mut self.pixels[row + x as usize];
                    p[0] = glow_rgb[0] * a + p[0] * inv_a;
                    p[1] = glow_rgb[1] * a + p[1] * inv_a;
                    p[2] = glow_rgb[2] * a + p[2] * inv_a;
                    p[3] = a + p[3] * inv_a;
                }
            }
        }
    }

    /// Vector transport icons (Prev, Play, Pause, Next, Repeat, Shuffle, Padlock).
    pub fn draw_icon_prev(&mut self, cx: f32, cy: f32, sz: f32, color: Rgb, alpha: f32) {
        let h = sz * 0.44;
        let bar_w = (sz * 0.12).max(1.5);
        self.fill_rounded_rect(
            [cx - sz * 0.36, cy - h, cx - sz * 0.36 + bar_w, cy + h],
            bar_w * 0.4,
            color,
            alpha,
        );
        self.fill_triangle(
            [cx - sz * 0.20, cy],
            [cx + sz * 0.34, cy - h],
            [cx + sz * 0.34, cy + h],
            color,
            alpha,
        );
    }

    pub fn draw_icon_next(&mut self, cx: f32, cy: f32, sz: f32, color: Rgb, alpha: f32) {
        let h = sz * 0.44;
        let bar_w = (sz * 0.12).max(1.5);
        self.fill_triangle(
            [cx + sz * 0.20, cy],
            [cx - sz * 0.34, cy - h],
            [cx - sz * 0.34, cy + h],
            color,
            alpha,
        );
        self.fill_rounded_rect(
            [cx + sz * 0.36 - bar_w, cy - h, cx + sz * 0.36, cy + h],
            bar_w * 0.4,
            color,
            alpha,
        );
    }

    pub fn draw_icon_play(&mut self, cx: f32, cy: f32, sz: f32, color: Rgb, alpha: f32) {
        let h = sz * 0.46;
        let ox = sz * 0.05;
        self.fill_triangle(
            [cx - sz * 0.32 + ox, cy - h],
            [cx - sz * 0.32 + ox, cy + h],
            [cx + sz * 0.42 + ox, cy],
            color,
            alpha,
        );
    }

    pub fn draw_icon_pause(&mut self, cx: f32, cy: f32, sz: f32, color: Rgb, alpha: f32) {
        let h = sz * 0.44;
        let bw = (sz * 0.17).max(2.0);
        let gap = sz * 0.16;
        self.fill_rounded_rect(
            [cx - gap - bw, cy - h, cx - gap, cy + h],
            bw * 0.4,
            color,
            alpha,
        );
        self.fill_rounded_rect(
            [cx + gap, cy - h, cx + gap + bw, cy + h],
            bw * 0.4,
            color,
            alpha,
        );
    }

    pub fn draw_icon_repeat(
        &mut self,
        cx: f32,
        cy: f32,
        sz: f32,
        color: Rgb,
        alpha: f32,
        one: bool,
    ) {
        let rx = sz * 0.36;
        let ry = sz * 0.25;
        let stroke = (sz * 0.10).max(1.4);
        self.stroke_rounded_rect(
            [cx - rx, cy - ry, cx + rx, cy + ry],
            ry * 0.7,
            stroke,
            color,
            alpha,
        );
        self.fill_triangle(
            [cx + rx + stroke * 1.4, cy - ry],
            [cx + rx - stroke * 1.6, cy - ry - stroke * 1.8],
            [cx + rx - stroke * 1.6, cy - ry + stroke * 1.8],
            color,
            alpha,
        );
        if one {
            self.fill_circle(cx, cy, stroke * 1.1, color, alpha);
        }
    }

    pub fn draw_icon_shuffle(&mut self, cx: f32, cy: f32, sz: f32, color: Rgb, alpha: f32) {
        let rx = sz * 0.36;
        let ry = sz * 0.24;
        let stroke = (sz * 0.11).max(1.4);
        self.draw_line(cx - rx, cy - ry, cx + rx, cy + ry, stroke, color, alpha);
        self.draw_line(cx - rx, cy + ry, cx + rx, cy - ry, stroke, color, alpha);
    }

    /// FluentFlyout `LockWindow.xaml` exact outline padlock icon (22x22 viewbox geometry:
    /// rounded outline body, central keyhole dot, arched top shackle).
    pub fn draw_icon_padlock(
        &mut self,
        cx: f32,
        cy: f32,
        sz: f32,
        locked: bool,
        color: Rgb,
        alpha: f32,
    ) {
        let u = sz / 24.0;
        let ox = cx - sz * 0.5;
        let oy = cy - sz * 0.5;
        let stroke = (1.6 * u).max(1.4);

        // Outline body: (4, 7) to (20, 21), corner radius 3.25
        self.stroke_rounded_rect(
            [ox + 4.0 * u, oy + 7.5 * u, ox + 20.0 * u, oy + 21.0 * u],
            3.25 * u,
            stroke,
            color,
            alpha,
        );
        // Keyhole center dot: (12, 14) radius 1.65
        self.fill_circle(ox + 12.0 * u, oy + 14.2 * u, 1.65 * u, color, alpha);

        // Top shackle arc: closed (8..16, y 1.5..7.5) or lifted/shifted open when unlocked
        let lift = if locked { 0.0 } else { -1.6 * u };
        let shift_x = if locked { 0.0 } else { 2.4 * u };
        let sx0 = ox + 8.0 * u + shift_x;
        let sx1 = ox + 16.0 * u + shift_x;
        let sy0 = oy + 1.5 * u + lift;
        let sy1 = oy + 8.6 * u + lift;
        // Draw top half-arch (clip bottom at body top so shackle meets body cleanly)
        let body_top = oy + 8.2 * u;
        let rad = (sx1 - sx0) * 0.5;
        let outer = [sx0, sy0, sx1, sy1];
        let inner = [sx0 + stroke, sy0 + stroke, sx1 - stroke, sy1 - stroke];
        let x0 = (sx0.floor() as i32 - 1).max(0);
        let x1 = (sx1.ceil() as i32 + 1).min(self.width);
        let y0 = (sy0.floor() as i32 - 1).max(0);
        let y1 = (body_top.ceil() as i32).min(self.height);
        for y in y0..y1 {
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                if py > body_top {
                    continue;
                }
                let o = rounded_cov(px, py, outer, rad);
                let i = rounded_cov(px, py, inner, (rad - stroke).max(0.0));
                let ring = (o - i).clamp(0.0, 1.0);
                if ring > 0.0 {
                    self.blend_at(x, y, color, alpha * ring);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        painter: &Painter,
        text: &str,
        size: i32,
        bold: bool,
        origin: [f32; 2],
        color: Rgb,
        alpha: f32,
    ) {
        painter.draw_text_f32(
            &mut self.pixels,
            self.width,
            self.height,
            text,
            size,
            bold,
            origin,
            color,
            alpha,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_clipped(
        &mut self,
        painter: &Painter,
        text: &str,
        size: i32,
        bold: bool,
        origin: [f32; 2],
        clip: [f32; 4],
        fade_left_px: f32,
        fade_right_px: f32,
        color: Rgb,
        alpha: f32,
    ) {
        painter.draw_text_clipped_fade(
            &mut self.pixels,
            self.width,
            self.height,
            text,
            size,
            bold,
            origin,
            clip,
            fade_left_px,
            fade_right_px,
            color,
            alpha,
        );
    }

    pub fn write_bgra_into_slice(
        &self,
        dst: &mut [u8],
        hit_testable: bool,
        alpha_scale: f32,
    ) -> bool {
        let scale = alpha_scale.clamp(0.0, 1.0) * 255.0;
        let mut changed = false;
        if hit_testable {
            for (&[r, g, b, a], chunk) in self.pixels.iter().zip(dst.chunks_exact_mut(4)) {
                let nb = (b * scale + 0.5).clamp(0.0, 255.0) as u8;
                let ng = (g * scale + 0.5).clamp(0.0, 255.0) as u8;
                let nr = (r * scale + 0.5).clamp(0.0, 255.0) as u8;
                let na = ((a * scale + 0.5).clamp(0.0, 255.0) as u8).max(1);
                if chunk[0] != nb || chunk[1] != ng || chunk[2] != nr || chunk[3] != na {
                    chunk[0] = nb;
                    chunk[1] = ng;
                    chunk[2] = nr;
                    chunk[3] = na;
                    changed = true;
                }
            }
        } else {
            for (&[r, g, b, a], chunk) in self.pixels.iter().zip(dst.chunks_exact_mut(4)) {
                let nb = (b * scale + 0.5).clamp(0.0, 255.0) as u8;
                let ng = (g * scale + 0.5).clamp(0.0, 255.0) as u8;
                let nr = (r * scale + 0.5).clamp(0.0, 255.0) as u8;
                let na = (a * scale + 0.5).clamp(0.0, 255.0) as u8;
                if chunk[0] != nb || chunk[1] != ng || chunk[2] != nr || chunk[3] != na {
                    chunk[0] = nb;
                    chunk[1] = ng;
                    chunk[2] = nr;
                    chunk[3] = na;
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn to_bgra_bytes_alpha_into(
        &self,
        out: &mut Vec<u8>,
        hit_testable: bool,
        alpha_scale: f32,
    ) {
        let needed = self.pixels.len() * 4;
        out.resize(needed, 0);
        self.write_bgra_into_slice(out, hit_testable, alpha_scale);
    }
}

pub fn average_artwork_rgb(bmp: &DecodedBitmap) -> Rgb {
    if bmp.pixels.len() < 4 {
        return [0.22, 0.45, 0.72];
    }
    let step = ((bmp.width * bmp.height) / 128).max(1) as usize;
    let (mut r, mut g, mut b, mut n) = (0f32, 0f32, 0f32, 0f32);
    for idx in (0..(bmp.pixels.len() / 4)).step_by(step) {
        let base = idx * 4;
        let a = bmp.pixels[base + 3] as f32 / 255.0;
        if a > 0.1 {
            b += bmp.pixels[base] as f32 / 255.0;
            g += bmp.pixels[base + 1] as f32 / 255.0;
            r += bmp.pixels[base + 2] as f32 / 255.0;
            n += a;
        }
    }
    if n < 0.5 {
        return [0.22, 0.45, 0.72];
    }
    [
        (r / n).clamp(0.0, 1.0),
        (g / n).clamp(0.0, 1.0),
        (b / n).clamp(0.0, 1.0),
    ]
}

fn sample_pbgra_bilinear(bmp: &DecodedBitmap, x: f32, y: f32) -> [f32; 4] {
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(bmp.width - 1);
    let y1 = (y0 + 1).min(bmp.height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let px = |ix: u32, iy: u32| -> [f32; 4] {
        let i = ((iy * bmp.width + ix) * 4) as usize;
        [
            bmp.pixels[i + 2] as f32 / 255.0,
            bmp.pixels[i + 1] as f32 / 255.0,
            bmp.pixels[i] as f32 / 255.0,
            bmp.pixels[i + 3] as f32 / 255.0,
        ]
    };
    let c00 = px(x0, y0);
    let c10 = px(x1, y0);
    let c01 = px(x0, y1);
    let c11 = px(x1, y1);
    let mut out = [0f32; 4];
    for c in 0..4 {
        let top = c00[c] * (1.0 - fx) + c10[c] * fx;
        let bot = c01[c] * (1.0 - fx) + c11[c] * fx;
        out[c] = top * (1.0 - fy) + bot * fy;
    }
    out
}

fn rounded_cov(x: f32, y: f32, rect: [f32; 4], radius: f32) -> f32 {
    let [l, t, r, b] = rect;
    let hw = (r - l) * 0.5;
    let hh = (b - t) * 0.5;
    if hw <= 0.0 || hh <= 0.0 {
        return 0.0;
    }
    let rad = radius.min(hw).min(hh).max(0.0);
    let qx = (x - (l + hw)).abs() - (hw - rad);
    let qy = (y - (t + hh)).abs() - (hh - rad);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let dist = outside + qx.max(qy).min(0.0) - rad;
    (0.5 - dist).clamp(0.0, 1.0)
}

fn point_in_tri(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let sign = |p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]| {
        (p1[0] - p3[0]) * (p2[1] - p3[1]) - (p2[0] - p3[0]) * (p1[1] - p3[1])
    };
    let d1 = sign(p, a, b);
    let d2 = sign(p, b, c);
    let d3 = sign(p, c, a);
    let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
    let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
    !(has_neg && has_pos)
}

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut std::ffi::c_void,
    cb_data: usize,
}

/// Calls Windows `SetWindowCompositionAttribute(WCA_ACCENT_POLICY = 19)` — the exact
/// mechanism GPUI uses for `WindowBackgroundAppearance::Blurred` (`state=4` Acrylic blur)
/// and `Opaque/None` (`state=0` disables blur completely for crystal-clear transparency).
pub fn set_window_composition_acrylic(hwnd: HWND, enable: bool, abgr_tint: u32) {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::core::{BOOL, PCSTR};
    unsafe {
        let Ok(user32) = GetModuleHandleA(PCSTR(c"user32.dll".as_ptr().cast())) else {
            return;
        };
        let Some(proc) = GetProcAddress(
            user32,
            PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast()),
        ) else {
            return;
        };
        type SetWcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;
        let func: SetWcaFn = std::mem::transmute(proc);
        let mut policy = if enable {
            AccentPolicy {
                accent_state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
                accent_flags: 0,
                gradient_color: if (abgr_tint >> 24) == 0 {
                    (abgr_tint & 0x00FF_FFFF) | 0x0100_0000
                } else {
                    abgr_tint
                },
                animation_id: 0,
            }
        } else {
            AccentPolicy {
                accent_state: 0, // ACCENT_DISABLED
                accent_flags: 2,
                gradient_color: 0,
                animation_id: 0,
            }
        };
        let mut data = WindowCompositionAttribData {
            attrib: 19, // WCA_ACCENT_POLICY
            pv_data: (&raw mut policy).cast(),
            cb_data: std::mem::size_of::<AccentPolicy>(),
        };
        let _ = func(hwnd, &mut data);
    }
}

/// Applies lightweight Win11 native transient backdrop + rounded corners to a popup HWND
/// backed by `DirectComposition` (`WS_EX_NOREDIRECTIONBITMAP`) matching native Win11 flyouts
/// without costly legacy per-frame `SetWindowCompositionAttribute` over-blur.
pub fn apply_win11_acrylic_popup(hwnd: HWND, dark: bool, acrylic: bool) {
    unsafe {
        let dark_val: i32 = if dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_val as *const i32).cast(),
            std::mem::size_of_val(&dark_val) as u32,
        );
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
        let backdrop: DWM_SYSTEMBACKDROP_TYPE = if acrylic {
            DWMSBT_TRANSIENTWINDOW
        } else {
            DWMSBT_NONE
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        );
        // Subtle Win11 flyout hairline border (matches native Volume HUD instead of dark grey frame)
        let border_color: u32 = if dark { 0x00453E3B } else { 0x00E4E2E2 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(34), // DWMWA_BORDER_COLOR
            (&border_color as *const u32).cast(),
            std::mem::size_of_val(&border_color) as u32,
        );
        // Explicitly clear any legacy ACCENT_ENABLE_ACRYLICBLURBEHIND so DWM handles composition cleanly.
        set_window_composition_acrylic(hwnd, false, 0);
    }
}

static MONITOR_LUID_CACHE: std::sync::Mutex<Vec<(isize, LUID)>> = std::sync::Mutex::new(Vec::new());

/// Invalidates the cached `HMONITOR -> LUID` mapping on `WM_DISPLAYCHANGE`.
pub fn invalidate_monitor_adapter_cache() {
    if let Ok(mut g) = MONITOR_LUID_CACHE.lock() {
        g.clear();
    }
}

/// Finds the exact hardware DXGI adapter physically driving `hmon` (zero cross-GPU copy:
/// dGPU-connected displays use that dGPU directly; iGPU-connected laptop panels use the iGPU).
/// Cached per `HMONITOR` until `WM_DISPLAYCHANGE` so toast hovers and 1 Hz badges never
/// recreate `IDXGIFactory1` or wake a sleeping Optimus dGPU.
pub fn adapter_luid_for_monitor(hmon: HMONITOR) -> Option<LUID> {
    let key = hmon.0 as isize;
    if key != 0
        && let Ok(g) = MONITOR_LUID_CACHE.lock()
        && let Some((_, luid)) = g.iter().find(|(k, _)| *k == key)
    {
        return Some(*luid);
    }
    let luid = unsafe { pick_adapter_for_monitor(hmon) }.map(|(_, luid)| luid)?;
    if key != 0
        && let Ok(mut g) = MONITOR_LUID_CACHE.lock()
    {
        if let Some(entry) = g.iter_mut().find(|(k, _)| *k == key) {
            entry.1 = luid;
        } else {
            if g.len() >= 16 {
                g.clear();
            }
            g.push((key, luid));
        }
    }
    Some(luid)
}

unsafe fn pick_adapter_for_monitor(hmon: HMONITOR) -> Option<(IDXGIAdapter1, LUID)> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
    let mut fallback: Option<(IDXGIAdapter1, LUID)> = None;
    let mut adapter_idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_idx) } {
        adapter_idx += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }
        let mut out_idx = 0u32;
        while let Ok(output) = unsafe { adapter.EnumOutputs(out_idx) } {
            out_idx += 1;
            if let Ok(odesc) = unsafe { output.GetDesc() } {
                if odesc.Monitor == hmon {
                    return Some((adapter, desc.AdapterLuid));
                }
                if fallback.is_none() {
                    fallback = Some((adapter.clone(), desc.AdapterLuid));
                }
            }
        }
    }
    fallback
}

/// DirectComposition + DXGI premultiplied alpha SwapChain presenter for genuine Win11 Acrylic popups,
/// always bound directly to the GPU driving the monitor where the popup is displayed (zero cross-GPU).
pub struct DCompSurface {
    // Declare children before parents so COM drop order releases swapchain/visual/target before devices.
    swap_chain: IDXGISwapChain1,
    _visual: IDCompositionVisual,
    _target: IDCompositionTarget,
    dcomp_device: IDCompositionDevice,
    d3d_context: ID3D11DeviceContext,
    _d3d_device: ID3D11Device,
    adapter_luid: LUID,
    width: i32,
    height: i32,
}

impl Drop for DCompSurface {
    fn drop(&mut self) {
        unsafe {
            let _ = self._visual.SetContent(None);
            let _ = self._target.SetRoot(None);
            let _ = self.dcomp_device.Commit();
        }
    }
}

impl DCompSurface {
    pub fn new_for_monitor(
        hwnd: HWND,
        hmon: HMONITOR,
        width: i32,
        height: i32,
    ) -> anyhow::Result<Self> {
        let w = width.max(1) as u32;
        let h = height.max(1) as u32;
        unsafe {
            let mut device = None;
            let mut context = None;
            let chosen = pick_adapter_for_monitor(hmon);
            let mut chosen_luid = chosen.as_ref().map(|(_, l)| *l).unwrap_or_default();
            let create_res = if let Some((ref adapter, _)) = chosen {
                D3D11CreateDevice(
                    adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            } else {
                Err(windows::core::Error::empty())
            };
            if create_res.is_err() || device.is_none() {
                device = None;
                context = None;
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
            }
            let d3d_device = device.ok_or_else(|| anyhow::anyhow!("D3D11 device null"))?;
            let d3d_context = context.ok_or_else(|| anyhow::anyhow!("D3D11 context null"))?;
            let dxgi_device: IDXGIDevice = d3d_device.cast()?;
            let adapter = dxgi_device.GetAdapter()?;
            if let Ok(desc) = adapter.GetDesc() {
                chosen_luid = desc.AdapterLuid;
            }
            let factory: IDXGIFactory2 = adapter.GetParent()?;

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: windows::Win32::Graphics::Dxgi::DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swap_chain = factory.CreateSwapChainForComposition(&d3d_device, &desc, None)?;
            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
            let target = dcomp_device.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp_device.CreateVisual()?;
            visual.SetContent(&swap_chain)?;
            target.SetRoot(&visual)?;
            dcomp_device.Commit()?;

            Ok(Self {
                _d3d_device: d3d_device,
                d3d_context,
                dcomp_device,
                _target: target,
                _visual: visual,
                swap_chain,
                adapter_luid: chosen_luid,
                width: w as i32,
                height: h as i32,
            })
        }
    }

    pub fn matches_monitor(&self, hmon: HMONITOR) -> bool {
        let Some(target) = adapter_luid_for_monitor(hmon) else {
            return true;
        };
        self.adapter_luid.LowPart == target.LowPart && self.adapter_luid.HighPart == target.HighPart
    }

    /// Creates a second `DCompSurface` sharing this surface's `ID3D11Device`,
    /// `ID3D11DeviceContext`, and `IDCompositionDevice` (only when targeting the same GPU).
    pub fn share_for_hwnd(&self, hwnd: HWND, width: i32, height: i32) -> anyhow::Result<Self> {
        let w = width.max(1) as u32;
        let h = height.max(1) as u32;
        unsafe {
            let dxgi_device: IDXGIDevice = self._d3d_device.cast()?;
            let adapter = dxgi_device.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: windows::Win32::Graphics::Dxgi::DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swap_chain =
                factory.CreateSwapChainForComposition(&self._d3d_device, &desc, None)?;
            let target = self.dcomp_device.CreateTargetForHwnd(hwnd, true)?;
            let visual = self.dcomp_device.CreateVisual()?;
            visual.SetContent(&swap_chain)?;
            target.SetRoot(&visual)?;
            self.dcomp_device.Commit()?;

            Ok(Self {
                _d3d_device: self._d3d_device.clone(),
                d3d_context: self.d3d_context.clone(),
                dcomp_device: self.dcomp_device.clone(),
                _target: target,
                _visual: visual,
                swap_chain,
                adapter_luid: self.adapter_luid,
                width: w as i32,
                height: h as i32,
            })
        }
    }

    /// Presents a premultiplied BGRA buffer; returns `false` if the swap chain/device failed
    /// (e.g. GPU TDR / `DXGI_ERROR_DEVICE_REMOVED`) so the caller can drop and recreate it.
    pub fn present(&mut self, width: i32, height: i32, bgra: &[u8]) -> bool {
        let w = width.max(1);
        let h = height.max(1);
        if bgra.len() < (w * h * 4) as usize {
            return true;
        }
        unsafe {
            if w != self.width || h != self.height {
                if self
                    .swap_chain
                    .ResizeBuffers(
                        2,
                        w as u32,
                        h as u32,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG(0),
                    )
                    .is_err()
                {
                    return false;
                }
                self.width = w;
                self.height = h;
                let _ = self.dcomp_device.Commit();
            }
            let Ok(back) = self.swap_chain.GetBuffer::<ID3D11Texture2D>(0) else {
                return false;
            };
            self.d3d_context.UpdateSubresource(
                &back,
                0,
                None,
                bgra.as_ptr().cast(),
                (w * 4) as u32,
                0,
            );
            self.swap_chain
                .Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0))
                .is_ok()
        }
    }

    /// Releases transient driver/DXGI working memory when a popup returns to hidden state.
    pub fn trim(&self) {
        if let Ok(dxgi3) = self._d3d_device.cast::<IDXGIDevice3>() {
            unsafe { dxgi3.Trim() };
        }
    }
}

/// Reusable GDI DIBSection + Memory DC surface for zero-allocation `UpdateLayeredWindow`
/// updates (eliminates per-frame `CreateDIBSection` / `CreateCompatibleDC` / `Vec` churn
/// during taskbar widget marquee scrolling and hover highlights).
pub struct LayeredSurface {
    mem_dc: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
    presented_hwnd: isize,
}

impl Default for LayeredSurface {
    fn default() -> Self {
        Self {
            mem_dc: HDC::default(),
            hbmp: HBITMAP::default(),
            old_obj: HGDIOBJ::default(),
            bits: std::ptr::null_mut(),
            width: 0,
            height: 0,
            presented_hwnd: 0,
        }
    }
}

impl LayeredSurface {
    pub fn release(&mut self) {
        unsafe {
            if !self.mem_dc.0.is_null() {
                if !self.old_obj.0.is_null() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                    self.old_obj = HGDIOBJ::default();
                }
                if !self.hbmp.0.is_null() {
                    let _ = DeleteObject(self.hbmp.into());
                    self.hbmp = HBITMAP::default();
                }
                let _ = DeleteDC(self.mem_dc);
                self.mem_dc = HDC::default();
            } else if !self.hbmp.0.is_null() {
                let _ = DeleteObject(self.hbmp.into());
                self.hbmp = HBITMAP::default();
            }
        }
        self.bits = std::ptr::null_mut();
        self.width = 0;
        self.height = 0;
        self.presented_hwnd = 0;
    }

    fn ensure_size(&mut self, screen_dc: HDC, width: i32, height: i32) -> bool {
        if width <= 0 || height <= 0 {
            return false;
        }
        if !self.bits.is_null() && self.width == width && self.height == height {
            return true;
        }
        self.release();
        unsafe {
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.0.is_null() {
                return false;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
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
                return false;
            };
            if bits.is_null() {
                let _ = DeleteObject(hbmp.into());
                let _ = DeleteDC(mem_dc);
                return false;
            }
            let old_obj = SelectObject(mem_dc, hbmp.into());
            self.mem_dc = mem_dc;
            self.hbmp = hbmp;
            self.old_obj = old_obj;
            self.bits = bits as *mut u8;
            self.width = width;
            self.height = height;
            true
        }
    }

    pub fn present_canvas(
        &mut self,
        hwnd: HWND,
        dst: Option<POINT>,
        canvas: &Canvas,
        hit_testable: bool,
    ) {
        let width = canvas.width;
        let height = canvas.height;
        if width <= 0 || height <= 0 {
            return;
        }
        unsafe {
            let same_surface = !self.bits.is_null()
                && self.width == width
                && self.height == height
                && self.presented_hwnd == hwnd.0 as isize;
            if same_surface {
                let byte_len = (width * height * 4) as usize;
                let dst_slice = std::slice::from_raw_parts_mut(self.bits, byte_len);
                let changed = canvas.write_bgra_into_slice(dst_slice, hit_testable, 1.0);
                // Skip GDI GetDC + UpdateLayeredWindow completely when pixels & origin are identical.
                if !changed && dst.is_none() {
                    return;
                }
                let screen_dc = GetDC(None);
                if screen_dc.is_invalid() {
                    self.presented_hwnd = 0;
                    return;
                }
                let size = SIZE {
                    cx: width,
                    cy: height,
                };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let dst_ptr = dst.as_ref().map(|p| p as *const POINT);
                if UpdateLayeredWindow(
                    hwnd,
                    Some(screen_dc),
                    dst_ptr,
                    Some(&size),
                    Some(self.mem_dc),
                    Some(&src),
                    windows::Win32::Foundation::COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
                .is_err()
                {
                    self.presented_hwnd = 0;
                }
                ReleaseDC(None, screen_dc);
                return;
            }
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                self.presented_hwnd = 0;
                return;
            }
            if self.ensure_size(screen_dc, width, height) {
                let byte_len = (width * height * 4) as usize;
                let dst_slice = std::slice::from_raw_parts_mut(self.bits, byte_len);
                let _ = canvas.write_bgra_into_slice(dst_slice, hit_testable, 1.0);
                let size = SIZE {
                    cx: width,
                    cy: height,
                };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let dst_ptr = dst.as_ref().map(|p| p as *const POINT);
                if UpdateLayeredWindow(
                    hwnd,
                    Some(screen_dc),
                    dst_ptr,
                    Some(&size),
                    Some(self.mem_dc),
                    Some(&src),
                    windows::Win32::Foundation::COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
                .is_ok()
                {
                    self.presented_hwnd = hwnd.0 as isize;
                }
            }
            ReleaseDC(None, screen_dc);
        }
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        self.release();
    }
}
