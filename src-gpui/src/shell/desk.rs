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
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Input::Pointer::{GetPointerInfo, GetPointerType, POINTER_INFO};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Cached `--test` flag so 1 Hz and foreground-switch topmost checks never re-scan `std::env::args()`.
pub(crate) fn is_test_instance() -> bool {
    static IS_TEST: OnceLock<bool> = OnceLock::new();
    *IS_TEST.get_or_init(|| std::env::args().any(|arg| arg == "--test"))
}

/// Zero-allocation exact ASCII comparison against a UTF-16 Win32 class name buffer.
#[inline]
pub(crate) fn utf16_eq_ascii(wide: &[u16], ascii: &[u8]) -> bool {
    wide.len() == ascii.len()
        && wide
            .iter()
            .zip(ascii.iter())
            .all(|(&w, &b)| w == u16::from(b))
}

#[inline]
pub(crate) fn utf16_matches_any(wide: &[u16], names: &[&[u8]]) -> bool {
    names.iter().any(|&n| utf16_eq_ascii(wide, n))
}

/// The window cannot be dragged when locked.
static LOCKED: AtomicBool = AtomicBool::new(false);
/// Whether click-through mode is currently enabled on the desktop monitor window.
static CLICK_THROUGH: AtomicBool = AtomicBool::new(false);
/// Current desktop monitor HWND (`0` when closed), used for event-driven topmost reassertion.
static DESK_HWND: AtomicIsize = AtomicIsize::new(0);
/// Last layered alpha applied to the desktop monitor window (`0` when unset).
static APPLIED_ALPHA: AtomicU8 = AtomicU8::new(0);
/// Cached DWM backdrop bitmask (`0` = unset, bit 0 = dark, bit 1 = pure_transparent, bit 7 = set).
static APPLIED_BACKDROP: AtomicU8 = AtomicU8::new(0);
/// Suppresses recursive click replay inside `WM_LBUTTONUP`.
static REPLAYING_CLICK: AtomicBool = AtomicBool::new(false);
/// Tracks OS higher-band windows that `SetWindowPos(HWND_TOPMOST)` physically cannot surpass,
/// plus rapid Z-order ping-pong backoff against aggressive third-party topmost apps.
static TOPMOST_GUARD: Mutex<TopmostGuard> = Mutex::new(TopmostGuard::new());

/// State machine preventing futile `SetWindowPos(HWND_TOPMOST)` spam against Windows higher
/// Z-order bands (`ZBID_UIACCESS` / system overlays) or aggressive third-party topmost timers,
/// while still promoting immediately over every new normal/game/topmost window and recovering
/// cleanly when a fullscreen game switches mode or after wake/unlock.
pub(crate) struct TopmostGuard {
    /// HWNDs temporarily suppressed until their cooldown expires after 2 consecutive
    /// failed promotions (e.g. immutable higher band or exclusive fullscreen).
    unbeatable: Vec<(isize, Instant)>,
    /// Single failed promotion pending a second confirmation before entering cooldown,
    /// so a one-frame fullscreen/wake glitch never drops Desktop Monitor behind a game.
    pending_unbeatable: Option<(isize, Instant)>,
    /// Last external HWND we successfully promoted above, with rapid-reentry count and cooldown.
    last_blocker: isize,
    rapid_hits: u8,
    last_promote: Option<Instant>,
    cooldown_until: Option<Instant>,
}

const UNBEATABLE_TTL: Duration = Duration::from_secs(15);
const UNBEATABLE_CONFIRM_WINDOW: Duration = Duration::from_secs(6);

impl TopmostGuard {
    pub(crate) const fn new() -> Self {
        Self {
            unbeatable: Vec::new(),
            pending_unbeatable: None,
            last_blocker: 0,
            rapid_hits: 0,
            last_promote: None,
            cooldown_until: None,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.unbeatable.clear();
        self.pending_unbeatable = None;
        self.last_blocker = 0;
        self.rapid_hits = 0;
        self.last_promote = None;
        self.cooldown_until = None;
    }

    pub(crate) fn is_unbeatable(&self, hwnd_raw: isize) -> bool {
        self.is_unbeatable_at(hwnd_raw, Instant::now())
    }

    pub(crate) fn is_unbeatable_at(&self, hwnd_raw: isize, now: Instant) -> bool {
        self.unbeatable
            .iter()
            .any(|&(h, until)| h == hwnd_raw && now < until)
    }

    pub(crate) fn mark_unbeatable(&mut self, hwnd_raw: isize) {
        self.mark_unbeatable_at(hwnd_raw, Instant::now());
    }

    pub(crate) fn mark_unbeatable_at(&mut self, hwnd_raw: isize, now: Instant) {
        if hwnd_raw == 0 {
            return;
        }
        // Require 2 consecutive failures within UNBEATABLE_CONFIRM_WINDOW so a single
        // transient wake / mode-switch frame never suppresses topmost promotion.
        let confirmed = self.pending_unbeatable.is_some_and(|(prev, at)| {
            prev == hwnd_raw && now.saturating_duration_since(at) <= UNBEATABLE_CONFIRM_WINDOW
        });
        if !confirmed {
            self.pending_unbeatable = Some((hwnd_raw, now));
            return;
        }
        self.pending_unbeatable = None;
        let until = now + UNBEATABLE_TTL;
        if let Some(slot) = self.unbeatable.iter_mut().find(|(h, _)| *h == hwnd_raw) {
            slot.1 = until;
            return;
        }
        if self.unbeatable.len() >= 16 {
            self.unbeatable.remove(0);
        }
        self.unbeatable.push((hwnd_raw, until));
    }

    pub(crate) fn prune_unbeatable<F: Fn(isize) -> bool>(&mut self, still_valid: F) {
        let now = Instant::now();
        self.unbeatable
            .retain(|&(h, until)| now < until && still_valid(h));
        if let Some((h, at)) = self.pending_unbeatable
            && (now.saturating_duration_since(at) > UNBEATABLE_CONFIRM_WINDOW || !still_valid(h))
        {
            self.pending_unbeatable = None;
        }
    }

    /// Returns `true` if we should skip promoting right now because `blocker` is actively
    /// ping-ponging `SetWindowPos(HWND_TOPMOST)` against us.
    pub(crate) fn in_ping_pong_cooldown(&self, blocker: isize, now: Instant) -> bool {
        self.last_blocker == blocker && self.cooldown_until.is_some_and(|until| now < until)
    }

    /// Records a successful promotion over `blocker` and engages progressive backoff only
    /// if the exact same HWND keeps jumping back above us within 8 seconds.
    pub(crate) fn record_success(&mut self, blocker: isize, now: Instant) {
        const RAPID_WINDOW: Duration = Duration::from_secs(8);
        if self.last_blocker == blocker
            && self
                .last_promote
                .is_some_and(|prev| now.saturating_duration_since(prev) <= RAPID_WINDOW)
        {
            self.rapid_hits = self.rapid_hits.saturating_add(1);
            if self.rapid_hits >= 3 {
                let secs = match self.rapid_hits {
                    3 => 6,
                    4 => 15,
                    _ => 30,
                };
                self.cooldown_until = Some(now + Duration::from_secs(secs));
            }
        } else {
            self.last_blocker = blocker;
            self.rapid_hits = 1;
            self.cooldown_until = None;
        }
        self.last_promote = Some(now);
    }
}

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
    DESK_HWND.store(hwnd.0 as isize, Ordering::Release);
    APPLIED_ALPHA.store(0, Ordering::Relaxed);
    APPLIED_BACKDROP.store(0, Ordering::Relaxed);
    if let Ok(mut g) = TOPMOST_GUARD.lock() {
        g.reset();
    }
    super::round_corners(hwnd);
    unsafe {
        use windows::Win32::Graphics::Dwm::{
            DWM_SYSTEMBACKDROP_TYPE, DWMSBT_NONE, DWMWA_SYSTEMBACKDROP_TYPE,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
        };
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            std::mem::size_of_val(&dark) as u32,
        );
        // Keep DWMWA_SYSTEMBACKDROP_TYPE disabled on this borderless WS_EX_NOACTIVATE popup so
        // we never stack Win11 SystemBackdrop on top of WCA acrylic blur (double-acrylic causes
        // MPO cursor flicker, and DWMSBT_TRANSIENTWINDOW turns opaque grey when inactive).
        let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_NONE;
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

#[derive(Clone, Copy)]
struct TouchPress {
    pointer_id: u32,
    pointer: POINT,
    origin: POINT,
    moved: bool,
}

static TOUCH_PRESS: Mutex<Option<TouchPress>> = Mutex::new(None);

fn touch_screen_point(w: WPARAM, l: LPARAM) -> Option<(u32, POINT)> {
    let pid = (w.0 & 0xFFFF) as u32;
    let mut kind = POINTER_INPUT_TYPE::default();
    if unsafe { GetPointerType(pid, &mut kind) }.is_err() || kind != PT_TOUCH {
        return None;
    }
    let mut info = POINTER_INFO::default();
    let pt = if unsafe { GetPointerInfo(pid, &mut info) }.is_ok() {
        if info.ptPixelLocationRaw.x != 0 || info.ptPixelLocationRaw.y != 0 {
            info.ptPixelLocationRaw
        } else {
            info.ptPixelLocation
        }
    } else {
        POINT {
            x: (l.0 & 0xFFFF) as i16 as i32,
            y: ((l.0 >> 16) & 0xFFFF) as i16 as i32,
        }
    };
    Some((pid, pt))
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
        // Click-through overlay never captures hit-tests or alters the system cursor.
        WM_NCHITTEST if CLICK_THROUGH.load(Ordering::Relaxed) => {
            return LRESULT(HTTRANSPARENT as isize);
        }
        WM_SETCURSOR if CLICK_THROUGH.load(Ordering::Relaxed) => {
            return LRESULT(0);
        }
        // Clicks and touches leave the active window active.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_POINTERACTIVATE => return LRESULT(PA_NOACTIVATE as isize),
        WM_POINTERDOWN
            if !LOCKED.load(Ordering::Relaxed) && !CLICK_THROUGH.load(Ordering::Relaxed) =>
        {
            if let Some((pid, pt)) = touch_screen_point(w, l) {
                let mut guard = TOUCH_PRESS.lock().unwrap_or_else(|e| e.into_inner());
                if guard.is_some() {
                    // Ignore secondary finger while primary drag/tap is active.
                    return LRESULT(0);
                }
                hover::pressed();
                let origin = client_origin(hwnd);
                *guard = Some(TouchPress {
                    pointer_id: pid,
                    pointer: pt,
                    origin,
                    moved: false,
                });
                return LRESULT(0);
            }
        }
        WM_POINTERUPDATE
            if !LOCKED.load(Ordering::Relaxed) && !CLICK_THROUGH.load(Ordering::Relaxed) =>
        {
            if let Some((pid, now)) = touch_screen_point(w, l) {
                let mut guard = TOUCH_PRESS.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(press) = guard.as_mut()
                    && press.pointer_id == pid
                {
                    let (dx, dy) = (now.x - press.pointer.x, now.y - press.pointer.y);
                    let (tx, ty) = drag_threshold();
                    if press.moved || dx.abs() >= tx.max(6) || dy.abs() >= ty.max(6) {
                        press.moved = true;
                        let origin = press.origin;
                        drop(guard);
                        let mut client = RECT::default();
                        let _ = unsafe { GetClientRect(hwnd, &mut client) };
                        let (x, y) = inside(
                            origin.x + dx,
                            origin.y + dy,
                            client.right,
                            client.bottom,
                            work_area(now.x, now.y),
                        );
                        move_client(hwnd, x, y);
                    }
                    return LRESULT(0);
                }
            }
        }
        WM_POINTERUP | WM_POINTERCAPTURECHANGED => {
            let pid = (w.0 & 0xFFFF) as u32;
            let cancelled = message == WM_POINTERCAPTURECHANGED || ((w.0 >> 16) & 0x8000) != 0;
            let taken = {
                let mut guard = TOUCH_PRESS.lock().unwrap_or_else(|e| e.into_inner());
                if guard.is_some_and(|p| p.pointer_id == pid) {
                    guard.take()
                } else {
                    None
                }
            };
            if let Some(press) = taken {
                if press.moved {
                    emit_moved_with_anchor(hwnd);
                } else if !cancelled {
                    // Replay non-drag tap as a click so interactive Desk Monitor controls receive it.
                    let mut client_pt = press.pointer;
                    let _ = unsafe {
                        windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut client_pt)
                    };
                    let l_client = LPARAM(
                        ((client_pt.x as i16 as u16) as isize)
                            | (((client_pt.y as i16 as u16) as isize) << 16),
                    );
                    REPLAYING_CLICK.store(true, Ordering::Release);
                    unsafe {
                        let _ = DefSubclassProc(hwnd, WM_LBUTTONDOWN, WPARAM(1), l_client);
                        let _ = DefSubclassProc(hwnd, WM_LBUTTONUP, WPARAM(0), l_client);
                    }
                    REPLAYING_CLICK.store(false, Ordering::Release);
                }
                return LRESULT(0);
            }
        }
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
            let press = PRESS.lock().unwrap_or_else(|e| e.into_inner()).take();
            if press.is_some() {
                unsafe {
                    let _ = ReleaseCapture();
                }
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
            if let Some(press) = PRESS.lock().unwrap_or_else(|e| e.into_inner()).take()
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
            clamp_desk_to_work_area(hwnd);
        }
        WM_DPICHANGED => {
            super::displays::forget();
            let result = unsafe { DefSubclassProc(hwnd, message, w, l) };
            clamp_desk_to_work_area(hwnd);
            return result;
        }
        WM_SETTINGCHANGE if w.0 == SPI_SETWORKAREA.0 as usize => {
            super::displays::forget();
            clamp_desk_to_work_area(hwnd);
        }
        WM_NCDESTROY => {
            *PRESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
            *TOUCH_PRESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if DESK_HWND
                .compare_exchange(hwnd.0 as isize, 0, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                CLICK_THROUGH.store(false, Ordering::Relaxed);
                if let Ok(mut g) = TOPMOST_GUARD.lock() {
                    g.reset();
                }
                APPLIED_ALPHA.store(0, Ordering::Relaxed);
                APPLIED_BACKDROP.store(0, Ordering::Relaxed);
            }
            hover::destroyed(hwnd);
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

/// Clears `DESK_HWND` if it still points to `window`, preventing focus hooks
/// from re-promoting a closing desktop monitor window.
pub(crate) fn clear_hwnd_if(window: super::WindowHandle) {
    if DESK_HWND
        .compare_exchange(window.raw(), 0, Ordering::AcqRel, Ordering::Relaxed)
        .is_ok()
    {
        CLICK_THROUGH.store(false, Ordering::Relaxed);
        APPLIED_ALPHA.store(0, Ordering::Relaxed);
        APPLIED_BACKDROP.store(0, Ordering::Relaxed);
    }
}

/// Clamps the Desktop Monitor window cleanly inside the nearest display's work
/// area after display hotplug, DPI changes, or work-area updates so mixed-DPI
/// transitions never strand the overlay off-screen.
fn clamp_desk_to_work_area(hwnd: HWND) {
    let origin = client_origin(hwnd);
    if origin.x <= -16_000 || origin.y <= -16_000 {
        return;
    }
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    if client.right <= 0 || client.bottom <= 0 {
        return;
    }
    let work = work_area(origin.x + client.right / 2, origin.y + client.bottom / 2);
    let (x, y) = inside(origin.x, origin.y, client.right, client.bottom, work);
    if (x, y) != (origin.x, origin.y) {
        move_client(hwnd, x, y);
        // Avoid overwriting saved desktop position during temporary fullscreen resolution changes.
        if !alcor_core::qos::is_fullscreen_active() {
            emit_moved_with_anchor(hwnd);
        }
    }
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
    if let Ok(mut g) = TOPMOST_GUARD.lock() {
        g.reset();
    }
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
            } else if let Some((cx, cy, cw, ch)) = current {
                work_area(cx + cw / 2, cy + ch / 2)
            } else {
                monitor_work(unsafe {
                    MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
                })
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
    backdrop_override: Option<(bool, bool)>,
) {
    let hwnd = window.0;
    LOCKED.store(monitor.locked, Ordering::Relaxed);
    CLICK_THROUGH.store(monitor.click_through, Ordering::Relaxed);
    let alpha = 255u8;
    let (backdrop_is_dark, pure_transparent) = backdrop_override.unwrap_or_else(|| {
        RUNTIME
            .host
            .get()
            .map(|app| {
                app.settings().with(|s| {
                    let resolved_ov = super::alcor_runtime::runtime_desk_preset_override()
                        .and_then(|id| s.alcor.resolve_desk_preset_ref(&id));
                    let (theme_str, transparent) = match resolved_ov {
                        Some(crate::settings::ResolvedDeskPreset::Standard(p)) => {
                            (p.bg_theme.as_str(), p.transparent)
                        }
                        Some(crate::settings::ResolvedDeskPreset::Minimal(p)) => {
                            (p.bg_theme.as_str(), p.transparent)
                        }
                        None if s.alcor.desktop_minimal_mode => {
                            let form = s.alcor.desktop_minimal_form;
                            (
                                s.alcor.minimal_bg_theme(form),
                                s.alcor.minimal_transparent(form),
                            )
                        }
                        None => (
                            s.alcor.desktop_bg_theme.as_str(),
                            s.alcor.desktop_transparent,
                        ),
                    };
                    let dark = match theme_str {
                        "dark" => true,
                        "light" => false,
                        _ => super::dark(s.theme),
                    };
                    (dark, transparent)
                })
            })
            .unwrap_or((true, false))
    });
    unsafe {
        use windows::Win32::Graphics::Dwm::{
            DWM_BB_ENABLE, DWM_BLURBEHIND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
            DWMNCRP_DISABLED, DWMNCRP_ENABLED, DWMSBT_NONE, DWMWA_NCRENDERING_POLICY,
            DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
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
            // Always keep DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_NONE and use single-pipeline WCA
            // acrylic in frosted mode (matching GPUI's Blurred appearance):
            // 1. Unlike DWMSBT_TRANSIENTWINDOW, WCA acrylic stays genuinely blurred on a
            //    borderless WS_POPUP + WS_EX_NOACTIVATE overlay (never turns flat grey when inactive).
            // 2. Keeping DWMSBT_NONE prevents double-acrylic DWM/MPO hardware cursor flicker.
            let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_NONE;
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
        let test = is_test_instance();
        let geom_same = frame.left == target_x
            && frame.top == target_y
            && (frame.right - frame.left) == target_w
            && (frame.bottom - frame.top) == target_h;
        if !geom_same {
            if let Ok(mut g) = TOPMOST_GUARD.lock() {
                g.reset();
            }
        }
        let blocker = if !test
            && ((wanted & (WS_EX_TOPMOST.0 as isize)) != 0)
            && IsWindowVisible(hwnd).as_bool()
        {
            find_overlapping_blocker_above(hwnd)
        } else {
            None
        };
        let z_same = !test
            && ((wanted & (WS_EX_TOPMOST.0 as isize)) != 0)
            && IsWindowVisible(hwnd).as_bool()
            && blocker.is_none();
        if !style_changed && z_same && geom_same {
            return;
        }
        let already_visible = IsWindowVisible(hwnd).as_bool();
        let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        if !already_visible {
            flags |= SWP_SHOWWINDOW;
        }
        if style_changed {
            flags |= SWP_FRAMECHANGED;
        }
        let need_z_change = !already_visible || test || !z_same;
        let insert_after = if need_z_change {
            Some(if test { HWND_BOTTOM } else { HWND_TOPMOST })
        } else {
            flags |= SWP_NOZORDER;
            None
        };
        let _ = SetWindowPos(
            hwnd,
            insert_after,
            target_x,
            target_y,
            target_w,
            target_h,
            flags,
        );
        if !test && let Some(blocker_hwnd) = blocker {
            verify_post_promote(hwnd, blocker_hwnd);
        }
    }
}

/// Returns `true` if `candidate` is still strictly above `hwnd` in Z-order.
pub(crate) unsafe fn is_window_above(hwnd: HWND, candidate: HWND) -> bool {
    let mut cur = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
    let mut steps = 0usize;
    while let Some(prev) = cur {
        if prev.0.is_null() || steps >= 64 {
            break;
        }
        if prev == candidate {
            return true;
        }
        steps += 1;
        cur = unsafe { GetWindow(prev, GW_HWNDPREV) }.ok();
    }
    false
}

/// Returns the first visible, uncloaked, overlapping window sitting above `hwnd` that is NOT
/// a transient OS shell OSD/menu/IME, an Alcor popup, or a previously verified unbeatable
/// OS higher-band window (or currently in ping-pong cooldown).
unsafe fn find_overlapping_blocker_above(hwnd: HWND) -> Option<HWND> {
    let mut my_rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut my_rect) }.is_err()
        || my_rect.right <= my_rect.left
        || my_rect.bottom <= my_rect.top
    {
        return None;
    }
    let now = Instant::now();
    if let Ok(mut g) = TOPMOST_GUARD.lock() {
        g.prune_unbeatable(|raw| {
            let h = HWND(raw as *mut _);
            unsafe { IsWindow(Some(h)).as_bool() && IsWindowVisible(h).as_bool() }
        });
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
                    let exempt_transient = super::flyout::is_active_flyout(prev.0 as isize)
                        || utf16_matches_any(
                            &cls[..n],
                            &[
                                b"AlcorDCompPopupClass",
                                b"AlcorMediaFlyoutPopup",
                                b"AlcorMediaTaskbarWidget",
                                b"AlcorTaskbarMonitor",
                                b"AlcorWindowPickerOverlay",
                                b"Shell_TrayWnd",
                                b"Shell_SecondaryTrayWnd",
                                b"#32768",
                                b"tooltips_class32",
                                b"XamlExplorerHostIslandWindow",
                                b"NativeHWNDHost",
                                b"Windows.UI.Core.CoreWindow",
                                b"ControlCenterWindow",
                                b"Shell_InputSwitchTopLevelWindow",
                                b"TopLevelWindowForOverflowXamlIsland",
                                b"NotifyIconOverflowWindow",
                                b"TaskListThumbnailWnd",
                                b"EdgeUiInputTopWndClass",
                                b"ForegroundStaging",
                                b"IME",
                                b"MSCTFIME UI",
                            ],
                        );
                    if !exempt_transient {
                        let raw = prev.0 as isize;
                        let skip = TOPMOST_GUARD.lock().is_ok_and(|g| {
                            g.is_unbeatable(raw) || g.in_ping_pong_cooldown(raw, now)
                        });
                        if !skip {
                            return Some(prev);
                        }
                    }
                }
            }
        }
        cur = unsafe { GetWindow(prev, GW_HWNDPREV) }.ok();
    }
    None
}

unsafe fn verify_post_promote(hwnd: HWND, blocker: HWND) {
    let still_above = unsafe { is_window_above(hwnd, blocker) };
    let now = Instant::now();
    if let Ok(mut g) = TOPMOST_GUARD.lock() {
        if still_above {
            // OS refused to place us above `blocker` (higher Z-order band, e.g. UIAccess /
            // shell band): stop spamming `SetWindowPos` every second against an immutable band.
            g.mark_unbeatable(blocker.0 as isize);
        } else {
            g.record_success(blocker.0 as isize, now);
        }
    }
}

pub(crate) fn reassert_topmost(window: super::WindowHandle, topmost: bool) {
    if !topmost
        || is_test_instance()
        || !alcor_core::qos::is_display_on()
        || alcor_core::qos::is_session_locked()
    {
        return;
    }
    let hwnd = window.0;
    if hwnd.0.is_null() || !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return;
    }
    let missing_topmost_bit =
        (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & (WS_EX_TOPMOST.0 as isize)) == 0;
    let blocker = unsafe { find_overlapping_blocker_above(hwnd) };
    if !missing_topmost_bit && blocker.is_none() {
        return;
    }
    let owner_tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let cross_thread = owner_tid != 0
        && owner_tid != unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    let mut flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    if cross_thread {
        // Never synchronously block the WinEvent foreground hook or worker threads on the UI thread.
        flags |= SWP_ASYNCWINDOWPOS;
    }
    let _ = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
    // Only verify Z-order synchronously when executed on the owner thread; cross-thread async
    // promotions haven't applied yet, and the 1s owner-thread pass will verify any persistent blocker.
    if !cross_thread && let Some(blocker_hwnd) = blocker {
        unsafe { verify_post_promote(hwnd, blocker_hwnd) };
    }
}

/// Clears cached unbeatable/ping-pong cooldowns (called on wake, session unlock, and
/// display/mode changes so Desktop Monitor immediately re-promotes over games).
pub(crate) fn reset_topmost_guard() {
    if let Ok(mut g) = TOPMOST_GUARD.lock() {
        g.reset();
    }
}

/// Event-driven topmost reassertion called on `EVENT_SYSTEM_FOREGROUND` so Desktop Monitor
/// stays instantaneously above newly focused games/windows without waiting for the 1s tick.
pub(crate) fn reassert_topmost_current() {
    let raw = DESK_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    reassert_topmost(super::WindowHandle(HWND(raw as *mut _)), true);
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
        assert_eq!(
            place_from_anchor(bl, 240, 500, WORK),
            (12, WORK.bottom - 12 - 500)
        );

        // Bottom-right: tall narrow -> short wide stays pinned 16px from bottom & right!
        let br = compute_anchor(
            WORK.right - 16 - 240,
            WORK.bottom - 16 - 500,
            240,
            500,
            WORK,
        );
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
        assert_eq!(
            place_from_anchor(tr, 720, 140, WORK),
            (WORK.right - 20 - 720, 18)
        );
    }

    #[test]
    fn topmost_guard_caches_unbeatable_band_and_backs_off_ping_pong() {
        use super::TopmostGuard;
        use std::time::{Duration, Instant};

        let mut guard = TopmostGuard::new();
        let t0 = Instant::now();

        // A single transient promotion failure (e.g. fullscreen mode transition / wake)
        // must NOT suppress topmost; 2 consecutive failures enter a 15 s temporary cooldown
        // and expire automatically (or immediately on prune/reset).
        assert!(!guard.is_unbeatable_at(0x1001, t0));
        guard.mark_unbeatable_at(0x1001, t0);
        assert!(!guard.is_unbeatable_at(0x1001, t0 + Duration::from_secs(1)));
        guard.mark_unbeatable_at(0x1001, t0 + Duration::from_secs(1));
        assert!(guard.is_unbeatable_at(0x1001, t0 + Duration::from_secs(2)));
        assert!(!guard.is_unbeatable_at(0x1001, t0 + Duration::from_secs(17)));
        guard.mark_unbeatable_at(0x1001, t0 + Duration::from_secs(20));
        guard.mark_unbeatable_at(0x1001, t0 + Duration::from_secs(21));
        assert!(guard.is_unbeatable_at(0x1001, t0 + Duration::from_secs(22)));
        guard.prune_unbeatable(|h| h != 0x1001);
        assert!(!guard.is_unbeatable_at(0x1001, t0 + Duration::from_secs(22)));

        // 1st and 2nd promotions against the same external HWND do NOT enter cooldown.
        guard.record_success(0x2002, t0);
        assert!(!guard.in_ping_pong_cooldown(0x2002, t0 + Duration::from_secs(1)));
        guard.record_success(0x2002, t0 + Duration::from_secs(1));
        assert!(!guard.in_ping_pong_cooldown(0x2002, t0 + Duration::from_secs(2)));

        // 3rd rapid hit within 8s triggers cooldown for that colliding HWND ONLY.
        guard.record_success(0x2002, t0 + Duration::from_secs(2));
        assert!(guard.in_ping_pong_cooldown(0x2002, t0 + Duration::from_secs(3)));
        // A different new window (e.g. launching a game) is NEVER throttled!
        assert!(!guard.in_ping_pong_cooldown(0x3003, t0 + Duration::from_secs(3)));
        // After cooldown expires (6s), promotion is allowed again.
        assert!(!guard.in_ping_pong_cooldown(0x2002, t0 + Duration::from_secs(9)));

        guard.reset();
        assert!(!guard.in_ping_pong_cooldown(0x2002, t0 + Duration::from_secs(3)));
    }
}
