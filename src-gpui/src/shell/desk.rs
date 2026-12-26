//! The desktop monitor's window, as the system sees it: never activated by
//! a click, dragged by any point unless locked and never past its
//! display's work area, anchored to the nearest screen corner so resizing or
//! switching presets stays cleanly pinned to the screen edge; above other
//! windows or among them, translucent or not, and passing clicks through when
//! asked. The interface draws its content (`frontend::monitors`).
mod hover;

pub(crate) use hover::{Placed, hovered, shown_rect, spot, spot_count};

use super::RUNTIME;
use crate::settings::{DeskAnchor, DesktopMonitor};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The window cannot be dragged when locked.
static LOCKED: AtomicBool = AtomicBool::new(false);
/// Last layered alpha applied to the desktop monitor window (`0` when unset).
static APPLIED_ALPHA: AtomicU8 = AtomicU8::new(0);
/// Cached DWM backdrop bitmask (`0` = unset, bit 0 = dark, bit 1 = pure_transparent, bit 7 = set).
static APPLIED_BACKDROP: AtomicU8 = AtomicU8::new(0);
/// Suppresses recursive click replay inside `WM_LBUTTONUP`.
static REPLAYING_CLICK: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct Press {
    pointer: POINT,
    origin: POINT,
    moved: bool,
    down_w: usize,
    down_l: isize,
}

/// A press on the window: where the pointer and the window's client area
/// were (screen pixels), and whether it has moved the window yet.
static PRESS: Mutex<Option<Press>> = Mutex::new(None);

/// How far the pointer travels before a press becomes a drag.
fn drag_threshold() -> (i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_CXDRAG).max(1),
            GetSystemMetrics(SM_CYDRAG).max(1),
        )
    }
}

fn cursor() -> POINT {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    point
}

/// The client area's top-left corner on the screen.
fn client_origin(hwnd: HWND) -> POINT {
    let mut origin = POINT::default();
    let _ = unsafe { ClientToScreen(hwnd, &mut origin) };
    origin
}

fn emit(event: crate::native_runtime::DesktopMonitorEvent) {
    if let Some(app) = RUNTIME.host.get() {
        app.emit(crate::native_runtime::HostEvent::DesktopMonitor(event));
    }
}

/// Handles the pointer, rounded corners and activation of the monitor's window before GPUI.
pub(crate) fn install(window: &gpui_kit::gpui::Window) -> super::WindowHandle {
    let hwnd = super::hwnd_of(window);
    APPLIED_ALPHA.store(0, Ordering::Relaxed);
    APPLIED_BACKDROP.store(0, Ordering::Relaxed);
    super::round_corners(hwnd);
    unsafe {
        use windows::Win32::Graphics::Dwm::{
            DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
        };
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            std::mem::size_of_val(&dark) as u32,
        );
        let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        );
        let _ = SetWindowSubclass(hwnd, Some(procedure), 0x44_534B, 0);
    }
    hover::installed(hwnd);
    super::WindowHandle(hwnd)
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if super::ignores_pointer(message) {
        return super::ignored_pointer(message);
    }
    match message {
        // Clicks leave the active window active.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            if REPLAYING_CLICK.load(Ordering::Acquire) {
                return unsafe { DefSubclassProc(hwnd, message, w, l) };
            }
            hover::pressed();
            if !LOCKED.load(Ordering::Relaxed) {
                let pt = cursor();
                let origin = client_origin(hwnd);
                *PRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Press {
                    pointer: pt,
                    origin,
                    moved: false,
                    down_w: w.0,
                    down_l: l.0,
                });
                unsafe { SetCapture(hwnd) };
                return LRESULT(0);
            }
            return unsafe { DefSubclassProc(hwnd, message, w, l) };
        }
        // Without a press, pass move to GPUI without triggering Alcor's legacy hover card.
        WM_MOUSEMOVE if PRESS.lock().unwrap_or_else(|e| e.into_inner()).is_none() => {
            return unsafe { DefSubclassProc(hwnd, message, w, l) };
        }
        WM_MOUSEMOVE => {
            let press_opt = *PRESS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut press) = press_opt
                && !LOCKED.load(Ordering::Relaxed)
            {
                let now = cursor();
                let (dx, dy) = (now.x - press.pointer.x, now.y - press.pointer.y);
                let (tx, ty) = drag_threshold();
                if press.moved || dx.abs() >= tx || dy.abs() >= ty {
                    press.moved = true;
                    *PRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(press);
                    let mut client = RECT::default();
                    let _ = unsafe { GetClientRect(hwnd, &mut client) };
                    let (x, y) = inside(
                        press.origin.x + dx,
                        press.origin.y + dy,
                        client.right,
                        client.bottom,
                        work_area(now.x, now.y),
                    );
                    move_client(hwnd, x, y);
                }
                return LRESULT(0);
            }
        }
        WM_LBUTTONUP => {
            if REPLAYING_CLICK.load(Ordering::Acquire) {
                return unsafe { DefSubclassProc(hwnd, message, w, l) };
            }
            let press = PRESS.lock().unwrap().take();
            unsafe {
                let _ = ReleaseCapture();
            }
            match press {
                Some(press) if press.moved => {
                    emit_moved_with_anchor(hwnd);
                    return LRESULT(0);
                }
                Some(press) => {
                    // Genuine click (not a drag): replay down+up cleanly to GPUI.
                    REPLAYING_CLICK.store(true, Ordering::Release);
                    unsafe {
                        let _ = DefSubclassProc(
                            hwnd,
                            WM_LBUTTONDOWN,
                            WPARAM(press.down_w),
                            LPARAM(press.down_l),
                        );
                        let _ = DefSubclassProc(hwnd, WM_LBUTTONUP, w, l);
                    }
                    REPLAYING_CLICK.store(false, Ordering::Release);
                    return LRESULT(0);
                }
                None => {
                    return unsafe { DefSubclassProc(hwnd, message, w, l) };
                }
            }
        }
        WM_CAPTURECHANGED => {
            // Lost to another window mid-drag: where it got to stays.
            if let Some(press) = PRESS.lock().unwrap().take()
                && press.moved
            {
                emit_moved_with_anchor(hwnd);
            }
        }
        WM_RBUTTONDOWN | WM_RBUTTONUP => {
            hover::pressed();
            return LRESULT(0);
        }
        WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK => return LRESULT(0),
        // Desktop monitor does NOT pop up legacy hover cards on mouse hover.
        windows::Win32::UI::Controls::WM_MOUSELEAVE => {}
        windows::Win32::UI::Controls::WM_MOUSEHOVER => {
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE => {
            super::displays::forget();
            let origin = client_origin(hwnd);
            if origin.x > -16_000 && origin.y > -16_000 {
                let mut client = RECT::default();
                let _ = unsafe { GetClientRect(hwnd, &mut client) };
                if client.right > 0 && client.bottom > 0 {
                    let work = work_area(origin.x + client.right / 2, origin.y);
                    let (x, y) = inside(origin.x, origin.y, client.right, client.bottom, work);
                    if (x, y) != (origin.x, origin.y) {
                        move_client(hwnd, x, y);
                    }
                }
            }
        }
        WM_NCDESTROY => {
            *PRESS.lock().unwrap() = None;
            hover::destroyed(hwnd);
            APPLIED_ALPHA.store(0, Ordering::Relaxed);
            APPLIED_BACKDROP.store(0, Ordering::Relaxed);
            let result = unsafe { DefSubclassProc(hwnd, message, w, l) };
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(procedure), 0x44_534B);
            }
            crate::memory_pressure::decommit_unused_heaps();
            return result;
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

/// Moves the window so that its client area's top-left corner is at (x, y).
fn move_client(hwnd: HWND, x: i32, y: i32) {
    let origin = client_origin(hwnd);
    let mut frame = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut frame) };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            frame.left + x - origin.x,
            frame.top + y - origin.y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Captures the window's final position and nearest screen-corner anchor after a user drag.
fn emit_moved_with_anchor(hwnd: HWND) {
    let origin = client_origin(hwnd);
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let w = client.right.max(1);
    let h = client.bottom.max(1);
    let work = work_area(origin.x + w / 2, origin.y + h / 2);
    let anchor = compute_anchor(origin.x, origin.y, w, h, work);
    emit(crate::native_runtime::DesktopMonitorEvent::Moved {
        position: [origin.x, origin.y],
        anchor,
    });
}

/// Computes the nearest screen corner (`top-left`, `top-right`, `bottom-left`, `bottom-right`)
/// and exact edge margins (in physical pixels) for a window at `(x, y, width, height)` within `work`.
pub fn compute_anchor(x: i32, y: i32, width: i32, height: i32, work: RECT) -> DeskAnchor {
    let w = width.max(1);
    let h = height.max(1);
    let cx = x + w / 2;
    let cy = y + h / 2;
    let mx = work.left + (work.right - work.left) / 2;
    let my = work.top + (work.bottom - work.top) / 2;
    let right = cx > mx;
    let bottom = cy > my;
    let margin_x = if right {
        (work.right - (x + w)).max(0)
    } else {
        (x - work.left).max(0)
    };
    let margin_y = if bottom {
        (work.bottom - (y + h)).max(0)
    } else {
        (y - work.top).max(0)
    };
    DeskAnchor {
        right,
        bottom,
        margin_x,
        margin_y,
    }
}

/// Recomputes `(x, y)` for a new `(width, height)` while keeping the anchored screen corner
/// and edge margins pinned cleanly inside `work` (never floats off-edge or clips off-screen).
pub fn place_from_anchor(anchor: DeskAnchor, width: i32, height: i32, work: RECT) -> (i32, i32) {
    let raw_x = if anchor.right {
        work.right - anchor.margin_x - width
    } else {
        work.left + anchor.margin_x
    };
    let raw_y = if anchor.bottom {
        work.bottom - anchor.margin_y - height
    } else {
        work.top + anchor.margin_y
    };
    inside(raw_x, raw_y, width, height, work)
}

/// Places the desktop monitor for `(width, height)` using its saved 4-corner anchor when available,
/// seamlessly inferring or falling back to top-right when opening for the first time.
pub fn place_anchored(
    position: Option<[i32; 2]>,
    anchor: Option<DeskAnchor>,
    current: Option<(i32, i32, i32, i32)>,
    width: i32,
    height: i32,
    margin: i32,
) -> (i32, i32) {
    if let Some(anc) = anchor {
        // Resolve which monitor owns the monitor window: prefer saved drag position if still valid,
        // else current window center, else primary display.
        let work = if let Some([px, py]) = position {
            let rect = RECT {
                left: px,
                top: py,
                right: px + 16,
                bottom: py + 16,
            };
            let mon = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) };
            if !mon.is_invalid() {
                monitor_work(mon)
            } else {
                monitor_work(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) })
            }
        } else if let Some((cx, cy, cw, ch)) = current {
            work_area(cx + cw / 2, cy + ch / 2)
        } else {
            monitor_work(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) })
        };
        return place_from_anchor(anc, width, height, work);
    }

    // Legacy fallback (no saved DeskAnchor yet): keep nearest corner based on current or saved rect.
    if let Some((x, y, old_w, old_h)) = current {
        let work = work_area(x + old_w / 2, y + old_h / 2);
        let inferred = compute_anchor(x, y, old_w, old_h, work);
        return place_from_anchor(inferred, width, height, work);
    }

    let (x, y) = origin(position, width, height, margin);
    let work = work_area(x + width / 2, y + height / 2);
    inside(x, y, width, height, work)
}

/// Where the monitor opens, physical pixels: where it was left, if that is
/// still on a display, or else `margin` inside the top-right corner of the
/// primary display's work area. `width` and `height` are its client size.
pub fn origin(position: Option<[i32; 2]>, width: i32, height: i32, margin: i32) -> (i32, i32) {
    if let Some([x, y]) = position {
        let rect = RECT {
            left: x,
            top: y,
            right: x + width.max(1),
            bottom: y + height.max(1),
        };
        if !unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_invalid() {
            return (x, y);
        }
    }
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    (info.rcWork.right - width - margin, info.rcWork.top + margin)
}

/// The work area of the display nearest (x, y), physical pixels.
fn work_area(x: i32, y: i32) -> RECT {
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    monitor_work(monitor)
}

/// A display's full monitor area (including taskbar), physical pixels:
/// allows placing the desktop monitor over the taskbar while keeping it strictly inside the display.
fn monitor_work(monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    info.rcMonitor
}

/// The width of the work area of the display at `at`, or the primary
/// display's, physical pixels.
pub fn work_width(at: Option<(i32, i32)>) -> i32 {
    let work = match at {
        Some((x, y)) => work_area(x, y),
        None => {
            monitor_work(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) })
        }
    };
    work.right - work.left
}

/// A client area of `width` × `height` at (x, y) moved the least to lie
/// inside `work`; at its top-left corner when it is larger.
pub fn inside(x: i32, y: i32, width: i32, height: i32, work: RECT) -> (i32, i32) {
    (
        x.min(work.right - width).max(work.left),
        y.min(work.bottom - height).max(work.top),
    )
}

/// Hides the desktop monitor window without destroying it (used when an FPS-only
/// preset auto-hides while no game is running).
pub(crate) fn hide(window: super::WindowHandle) {
    unsafe {
        if IsWindowVisible(window.0).as_bool() {
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                window.0,
                windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
            );
        }
    }
}

/// Where a window at (x, y) goes as its client area turns from
/// `old_width` wide to `width` × `height`: it keeps its right edge when
/// its middle is on the right half of its display, its left edge
/// otherwise, and stays inside that display's work area.
#[cfg(test)]
pub fn resized(x: i32, y: i32, old_width: i32, width: i32, height: i32) -> (i32, i32) {
    let work = work_area(x + old_width / 2, y);
    inside(kept(x, old_width, width, work), y, width, height, work)
}

/// The left edge of a window `old_width` wide at `x` that turns `width`
/// wide, its right edge kept on the right half of `work`.
#[cfg(test)]
pub fn kept(x: i32, old_width: i32, width: i32, work: RECT) -> i32 {
    if x + old_width / 2 > work.left + (work.right - work.left) / 2 {
        x + old_width - width
    } else {
        x
    }
}

/// The window's client area lies inside its display's work area.
pub(crate) fn on_screen(window: super::WindowHandle) -> bool {
    let hwnd = window.0;
    let work = monitor_work(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) });
    let origin = client_origin(hwnd);
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    origin.x >= work.left
        && origin.y >= work.top
        && origin.x + client.right <= work.right
        && origin.y + client.bottom <= work.bottom
}

/// Gives the window a client area of `width` × `height` at (x, y) and the
/// monitor's settings, and shows it without activating it.
pub(crate) fn show(
    window: super::WindowHandle,
    monitor: &DesktopMonitor,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    let hwnd = window.0;
    LOCKED.store(monitor.locked, Ordering::Relaxed);
    let alpha = 255u8;
    let (backdrop_is_dark, pure_transparent) = RUNTIME
        .host
        .get()
        .map(|app| {
            let s = app.settings().get();
            let (theme_str, transparent) = if s.alcor.desktop_minimal_mode {
                let ov = super::alcor_runtime::runtime_desk_preset_override()
                    .and_then(|id| s.alcor.desktop_minimal_presets.iter().find(|p| p.id == id));
                (
                    ov.map(|p| p.bg_theme.as_str())
                        .unwrap_or(s.alcor.desktop_minimal_bg_theme.as_str()),
                    ov.map(|p| p.transparent)
                        .unwrap_or(s.alcor.desktop_minimal_transparent),
                )
            } else {
                let ov = super::alcor_runtime::runtime_desk_preset_override()
                    .and_then(|id| s.alcor.desktop_presets.iter().find(|p| p.id == id));
                (
                    ov.map(|p| p.bg_theme.as_str())
                        .unwrap_or(s.alcor.desktop_bg_theme.as_str()),
                    ov.map(|p| p.transparent)
                        .unwrap_or(s.alcor.desktop_transparent),
                )
            };
            let dark = match theme_str {
                "dark" => true,
                "light" => false,
                _ => super::dark(s.theme),
            };
            (dark, transparent)
        })
        .unwrap_or((true, false));
    unsafe {
        use windows::Win32::Graphics::Dwm::{
            DWM_BB_ENABLE, DWM_BLURBEHIND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
            DWMNCRP_DISABLED, DWMNCRP_ENABLED, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
            DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
            DwmEnableBlurBehindWindow, DwmSetWindowAttribute,
        };
        let backdrop_key: u8 = 0x80
            | if backdrop_is_dark { 0x01 } else { 0 }
            | if pure_transparent { 0x02 } else { 0 };
        if APPLIED_BACKDROP.swap(backdrop_key, Ordering::AcqRel) != backdrop_key {
            let dark_val: i32 = if backdrop_is_dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_val as *const i32).cast(),
                std::mem::size_of_val(&dark_val) as u32,
            );
            // Strip non-client DWM frame, rounded corner glass edge, and shadow completely in pure transparent mode
            let ncrp: i32 = if pure_transparent {
                DWMNCRP_DISABLED.0
            } else {
                DWMNCRP_ENABLED.0
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                (&ncrp as *const i32).cast(),
                std::mem::size_of_val(&ncrp) as u32,
            );
            let corner: DWM_WINDOW_CORNER_PREFERENCE = if pure_transparent {
                DWMWCP_DONOTROUND
            } else {
                DWMWCP_ROUND
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                std::mem::size_of_val(&corner) as u32,
            );
            // Remove Win11's default 1px grey rounded frame border ("不要有边框描边").
            let no_border: u32 = 0xFFFFFFFE; // DWMWA_COLOR_NONE
            let _ = DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(34),
                (&no_border as *const u32).cast(),
                std::mem::size_of_val(&no_border) as u32,
            );
            // Pure Transparent toggles ACCENT_DISABLED (0) + DWMSBT_NONE + blur-behind OFF so wallpaper shows crisp with ZERO frost/shadow!
            let backdrop: DWM_SYSTEMBACKDROP_TYPE = if pure_transparent {
                DWMSBT_NONE
            } else {
                DWMSBT_TRANSIENTWINDOW
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
                std::mem::size_of_val(&backdrop) as u32,
            );
            if pure_transparent {
                let bb = DWM_BLURBEHIND {
                    dwFlags: DWM_BB_ENABLE,
                    fEnable: false.into(),
                    hRgnBlur: Default::default(),
                    fTransitionOnMaximized: false.into(),
                };
                let _ = DwmEnableBlurBehindWindow(hwnd, &bb);
            }
            // Strip WS_CAPTION/WS_THICKFRAME/WS_BORDER so Win11 never paints a top 1px hairline border!
            let win_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let strip_mask = (WS_CAPTION.0 | WS_THICKFRAME.0 | WS_BORDER.0) as isize;
            let clean_style = (win_style & !strip_mask) | (WS_POPUP.0 as isize);
            if clean_style != win_style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, clean_style);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
            super::alcor_render::set_window_composition_acrylic(hwnd, !pure_transparent, 0);
        }

        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let through = WS_EX_TRANSPARENT.0 as isize;
        let layered = WS_EX_LAYERED.0 as isize;
        let wanted = if monitor.click_through {
            style | through | layered
        } else {
            style & !through & !layered
        };
        let style_changed = wanted != style;
        if style_changed {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
        }
        if wanted & layered != 0 {
            let prev = APPLIED_ALPHA.swap(alpha, Ordering::Relaxed);
            if style_changed || prev != alpha {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
            }
        } else {
            APPLIED_ALPHA.store(0, Ordering::Relaxed);
        }
        let mut frame = RECT::default();
        let mut client = RECT::default();
        let _ = GetWindowRect(hwnd, &mut frame);
        let _ = GetClientRect(hwnd, &mut client);
        let origin = client_origin(hwnd);
        let target_x = x - (origin.x - frame.left);
        let target_y = y - (origin.y - frame.top);
        let target_w = width + (frame.right - frame.left) - client.right;
        let target_h = height + (frame.bottom - frame.top) - client.bottom;
        // Desktop monitor always stays topmost in normal runs; test instances stay beneath desktop windows.
        let test = std::env::args().any(|arg| arg == "--test");
        let z_same = !test
            && ((wanted & (WS_EX_TOPMOST.0 as isize)) != 0)
            && IsWindowVisible(hwnd).as_bool()
            && !has_visible_window_above(hwnd);
        if !style_changed
            && z_same
            && frame.left == target_x
            && frame.top == target_y
            && (frame.right - frame.left) == target_w
            && (frame.bottom - frame.top) == target_h
        {
            return;
        }
        let mut flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        if style_changed {
            flags |= SWP_FRAMECHANGED;
        }
        let _ = SetWindowPos(
            hwnd,
            Some(if test { HWND_BOTTOM } else { HWND_TOPMOST }),
            target_x,
            target_y,
            target_w,
            target_h,
            flags,
        );
    }
}

/// Returns `true` if any visible, uncloaked, overlapping non-shell-OSD window sits higher
/// in Z-order than `hwnd` (e.g. a fullscreen game or taskbar overlapping Desktop Monitor).
/// Deliberately ignores DWM-cloaked windows, non-overlapping windows, and Windows 11 native
/// Volume/Brightness/Shell flyouts (`XamlExplorerHostIslandWindow`, `CoreWindow`, etc.) so
/// periodic topmost verification never dismisses system OSDs or spams `SetWindowPos`.
unsafe fn has_visible_window_above(hwnd: HWND) -> bool {
    let mut my_rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut my_rect) }.is_err()
        || my_rect.right <= my_rect.left
        || my_rect.bottom <= my_rect.top
    {
        return false;
    }
    let mut cur = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
    let mut steps = 0usize;
    while let Some(prev) = cur {
        if prev.0.is_null() || steps >= 64 {
            break;
        }
        steps += 1;
        if unsafe { IsWindowVisible(prev).as_bool() } {
            let mut cloaked: u32 = 0;
            let _ = unsafe {
                windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                    prev,
                    windows::Win32::Graphics::Dwm::DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                )
            };
            if cloaked == 0 {
                let mut prev_rect = RECT::default();
                let overlaps = unsafe { GetWindowRect(prev, &mut prev_rect) }.is_ok()
                    && prev_rect.right > prev_rect.left
                    && prev_rect.bottom > prev_rect.top
                    && prev_rect.left < my_rect.right
                    && prev_rect.right > my_rect.left
                    && prev_rect.top < my_rect.bottom
                    && prev_rect.bottom > my_rect.top;
                if overlaps {
                    let mut cls = [0u16; 64];
                    let n = unsafe { GetClassNameW(prev, &mut cls) } as usize;
                    let name = String::from_utf16_lossy(&cls[..n]);
                    if !matches!(
                        name.as_str(),
                        "AlcorDCompPopupClass"
                            | "AlcorMediaFlyoutPopup"
                            | "AlcorMediaTaskbarWidget"
                            | "AlcorTaskbarMonitor"
                            | "XamlExplorerHostIslandWindow"
                            | "NativeHWNDHost"
                            | "Windows.UI.Core.CoreWindow"
                            | "ControlCenterWindow"
                            | "Shell_InputSwitchTopLevelWindow"
                            | "TopLevelWindowForOverflowXamlIsland"
                            | "NotifyIconOverflowWindow"
                            | "TaskListThumbnailWnd"
                            | "EdgeUiInputTopWndClass"
                            | "ForegroundStaging"
                            | "IME"
                            | "MSCTFIME UI"
                    ) {
                        return true;
                    }
                }
            }
        }
        cur = unsafe { GetWindow(prev, GW_HWNDPREV) }.ok();
    }
    false
}

pub(crate) fn reassert_topmost(window: super::WindowHandle, topmost: bool) {
    if !topmost || std::env::args().any(|arg| arg == "--test") {
        return;
    }
    let hwnd = window.0;
    if hwnd.0.is_null() || !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return;
    }
    if unsafe { has_visible_window_above(hwnd) } {
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }
}

/// The client area's top-left corner, physical pixels.
pub(crate) fn position(window: super::WindowHandle) -> (i32, i32) {
    let origin = client_origin(window.0);
    (origin.x, origin.y)
}

/// How long a window that lost its size again is left with the one it has:
/// a program or a driver that insists on another is not fought every frame.
const REFIT_PAUSE: Duration = Duration::from_secs(2);

/// The window's client area, physical pixels; none while it is hidden or
/// minimised, when its size says nothing.
pub(crate) fn client(window: super::WindowHandle) -> Option<(i32, i32)> {
    let mut client = RECT::default();
    unsafe { GetClientRect(window.0, &mut client) }.ok()?;
    (client.right > 0 && client.bottom > 0 && visible(window))
        .then_some((client.right, client.bottom))
}

/// The monitor's client size in physical pixels for logical `(width, height)` at `scale`.
pub(crate) fn client_size(width: f32, height: f32, scale: f32) -> (i32, i32) {
    (
        (width * scale).round() as i32,
        (height * scale).round() as i32,
    )
}

/// Whether a window last given `wanted` is to be given it again, its client
/// area being `client` now. `since`: how long ago that was last done.
pub(crate) fn lost_size(
    client: Option<(i32, i32)>,
    wanted: (i32, i32),
    since: Option<Duration>,
) -> bool {
    client.is_some_and(|client| client != wanted) && since.is_none_or(|since| since >= REFIT_PAUSE)
}

/// Whether the desktop monitor window is currently visible.
pub(crate) fn visible(window: super::WindowHandle) -> bool {
    super::is_visible(window.0)
}

#[cfg(test)]
mod tests {
    use super::{compute_anchor, inside, kept, place_from_anchor};
    use windows::Win32::Foundation::RECT;

    const WORK: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1032,
    };

    #[test]
    fn the_monitor_stays_inside_the_work_area() {
        assert_eq!(inside(100, 100, 264, 300, WORK), (100, 100));
        // Past each edge, back to it.
        assert_eq!(inside(-40, -10, 264, 300, WORK), (0, 0));
        assert_eq!(inside(1800, 900, 264, 300, WORK), (1656, 732));
        // Larger than the work area: its top-left corner shows.
        assert_eq!(inside(50, 50, 2400, 300, WORK), (0, 50));
        // On another display, left of the primary one.
        let left = RECT {
            left: -1280,
            top: 0,
            right: 0,
            bottom: 984,
        };
        assert_eq!(inside(-100, 20, 264, 300, left), (-264, 20));
    }

    #[test]
    fn a_resized_monitor_keeps_its_nearer_edge() {
        // On the right half its right edge stays; on the left, its left.
        assert_eq!(kept(1632, 264, 600, WORK), 1296);
        assert_eq!(kept(24, 264, 600, WORK), 24);
        assert_eq!(kept(1296, 600, 264, WORK), 1632);
    }

    #[test]
    fn four_corner_anchor_prevents_floating_when_switching_tall_and_wide_presets() {
        // Bottom-left: tall narrow preset (240x500) placed 12px from bottom-left corner.
        let bl = compute_anchor(12, WORK.bottom - 12 - 500, 240, 500, WORK);
        assert!(!bl.right && bl.bottom && bl.margin_x == 12 && bl.margin_y == 12);
        // Switching to short wide preset (720x140) stays pinned 12px from bottom & left!
        let (x, y) = place_from_anchor(bl, 720, 140, WORK);
        assert_eq!(x, 12);
        assert_eq!(y + 140, WORK.bottom - 12);
        // Switching back to tall narrow restores exact original pixel coordinates.
        assert_eq!(place_from_anchor(bl, 240, 500, WORK), (12, WORK.bottom - 12 - 500));

        // Bottom-right: tall narrow -> short wide stays pinned 16px from bottom & right!
        let br = compute_anchor(WORK.right - 16 - 240, WORK.bottom - 16 - 500, 240, 500, WORK);
        assert!(br.right && br.bottom && br.margin_x == 16 && br.margin_y == 16);
        let (x, y) = place_from_anchor(br, 720, 140, WORK);
        assert_eq!(x + 720, WORK.right - 16);
        assert_eq!(y + 140, WORK.bottom - 16);

        // Top-left & Top-right stay pinned to top corners.
        let tl = compute_anchor(20, 18, 240, 500, WORK);
        assert!(!tl.right && !tl.bottom);
        assert_eq!(place_from_anchor(tl, 720, 140, WORK), (20, 18));

        let tr = compute_anchor(WORK.right - 20 - 240, 18, 240, 500, WORK);
        assert!(tr.right && !tr.bottom);
        assert_eq!(place_from_anchor(tr, 720, 140, WORK), (WORK.right - 20 - 720, 18));
    }
}
