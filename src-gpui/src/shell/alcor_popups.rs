//! Genuine Windows 11 DWM Acrylic floating popup windows (`DirectComposition` +
//! `ACCENT_ENABLE_ACRYLICBLURBEHIND` + `DWMWCP_ROUND`) with smooth 60fps slide+fade animations:
//! 1. **Lock Keys Flyout** — 1:1 FluentFlyout `LockWindow.xaml` replica (`160 × 50 DIP`,
//!    outline padlock + centered 14px label + `60 × 3 DIP` system-accent bar, slide+fade
//!    enter/exit cubic easing, suppressed in fullscreen games).
//! 2. **Always-Topmost System Status & Interactive Battery Notification Flyout** (spec §4.6):
//!    Pinned `HWND_TOPMOST` (NEVER suppressed in fullscreen), adaptive width, smooth slide-down
//!    enter & slide-up exit animations, and clickable action buttons on laptop battery alert.

use super::alcor_render::{
    Canvas, DCompSurface, apply_win11_acrylic_popup, rgb_hex, system_accent_rgb,
};
use super::taskbar_draw::Painter;
use alcor_media::lock_keys::{LockKeyEvent, LockKeyKind};
use crate::settings::PopupPosition;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW, INFINITE,
    SetWaitableTimer,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT,
    HWND_TOPMOST, IDC_ARROW, IsWindowVisible, KillTimer, LoadCursorW, MA_NOACTIVATE,
    MA_NOACTIVATEANDEAT, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassW, SPI_GETWORKAREA,
    SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW,
    TranslateMessage, WM_APP, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_PAINT, WM_QUIT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const MSG_SHOW_LOCK: u32 = WM_APP + 221;
const MSG_SHOW_STATUS: u32 = WM_APP + 222;
const MSG_CLOSE_POPUPS: u32 = WM_APP + 223;
const MSG_HIDE_STATUS: u32 = WM_APP + 224;

const TIMER_HIDE_LOCK: usize = 11;
const TIMER_HIDE_STATUS: usize = 12;
const TIMER_KEEP_TOPMOST: usize = 13;

unsafe fn reassert_topmost_if_obscured(hwnd: HWND) {
    if hwnd.0.is_null() || !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return;
    }
    let mut my_rect = RECT::default();
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut my_rect) }
        .is_err()
        || my_rect.right <= my_rect.left
        || my_rect.bottom <= my_rect.top
    {
        return;
    }
    let mut cur = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
    let mut steps = 0usize;
    let mut obscured = false;
    while let Some(prev) = cur {
        if prev.0.is_null() || steps >= 48 {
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
                let overlaps = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetWindowRect(prev, &mut prev_rect)
                }
                .is_ok()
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
                        obscured = true;
                        break;
                    }
                }
            }
        }
        cur = unsafe { GetWindow(prev, GW_HWNDPREV) }.ok();
    }
    if obscured {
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

fn compute_popup_origin(
    wa: RECT,
    w: i32,
    h: i32,
    s: f32,
    pos: PopupPosition,
    top_margin_dip: f32,
    bottom_margin_dip: f32,
    fs_quiet: bool,
) -> (i32, i32, i32) {
    let side_margin = (24.0 * s).round() as i32;
    let top_margin = (top_margin_dip * s).round() as i32;
    let bottom_margin = (bottom_margin_dip * s).round() as i32;
    let slide_abs = if fs_quiet {
        0
    } else {
        (12.0 * s).round() as i32
    };
    let x = match pos {
        PopupPosition::TopLeft | PopupPosition::BottomLeft => wa.left + side_margin,
        PopupPosition::TopRight | PopupPosition::BottomRight => wa.right - w - side_margin,
        PopupPosition::TopCenter | PopupPosition::BottomCenter => {
            wa.left + (wa.right - wa.left - w) / 2
        }
    };
    let (y, signed_slide) = if pos.is_bottom() {
        (wa.bottom - h - bottom_margin, slide_abs)
    } else {
        (wa.top + top_margin, -slide_abs)
    };
    (x, y, signed_slide)
}

const ANIM_TICK_AC_MS: i32 = 8; // 125 Hz via CREATE_WAITABLE_TIMER_HIGH_RESOLUTION on AC
const ANIM_TICK_DC_MS: i32 = 16; // 60 Hz power-saving animation on battery DC
const ENTER_MS: f32 = 160.0;
const EXIT_MS: f32 = 140.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Info,
    Success,
    Error,
}

#[derive(Clone)]
pub struct PopupAction {
    pub label: String,
    pub primary: bool,
    pub on_click: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Clone)]
struct StatusPayload {
    text: String,
    tone: StatusTone,
    duration_ms: u32,
    position: PopupPosition,
    actions: Vec<PopupAction>,
    on_body_click: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl StatusPayload {
    fn is_interactive(&self) -> bool {
        !self.actions.is_empty() || self.on_body_click.is_some()
    }
}

struct SharedPopups {
    lock_payload: Mutex<Option<LockKeyEvent>>,
    status_payload: Mutex<Option<StatusPayload>>,
    lock_duration_ms: AtomicU32,
    lock_position: AtomicU8,
    lock_acrylic: AtomicBool,
    dark_mode: AtomicBool,
}

pub struct AlcorPopupsHandle {
    shared: Arc<SharedPopups>,
    hwnd: Arc<AtomicIsize>,
}

impl AlcorPopupsHandle {
    pub fn spawn(
        lock_duration_ms: u32,
        lock_position: PopupPosition,
        lock_acrylic: bool,
        dark_mode: bool,
    ) -> Self {
        let shared = Arc::new(SharedPopups {
            lock_payload: Mutex::new(None),
            status_payload: Mutex::new(None),
            lock_duration_ms: AtomicU32::new(lock_duration_ms.clamp(500, 10_000)),
            lock_position: AtomicU8::new(lock_position.as_u8()),
            lock_acrylic: AtomicBool::new(lock_acrylic),
            dark_mode: AtomicBool::new(dark_mode),
        });
        let hwnd = Arc::new(AtomicIsize::new(0));

        let shared_t = shared.clone();
        let hwnd_t = hwnd.clone();
        std::thread::Builder::new()
            .name("alcor-popups".into())
            .spawn(move || {
                run_popups_thread(shared_t, hwnd_t);
            })
            .ok();

        Self { shared, hwnd }
    }

    pub fn update_prefs(
        &self,
        lock_duration_ms: u32,
        lock_position: PopupPosition,
        lock_acrylic: bool,
        dark_mode: bool,
    ) {
        self.shared
            .lock_duration_ms
            .store(lock_duration_ms.clamp(500, 10_000), Ordering::Release);
        self.shared
            .lock_position
            .store(lock_position.as_u8(), Ordering::Release);
        self.shared
            .lock_acrylic
            .store(lock_acrylic, Ordering::Release);
        self.shared.dark_mode.store(dark_mode, Ordering::Release);
    }

    pub fn show_lock_key(&self, ev: LockKeyEvent) {
        *self
            .shared
            .lock_payload
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(ev);
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_SHOW_LOCK,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    /// Always-topmost status toast at top-center (NEVER suppressed in fullscreen games).
    pub fn show_status(&self, text: impl Into<String>, tone: StatusTone, duration_ms: u32) {
        self.show_status_clickable_at(text, tone, duration_ms, PopupPosition::TopCenter, None);
    }

    /// Always-topmost status toast at a configurable screen anchor position.
    pub fn show_status_at(
        &self,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
    ) {
        self.show_status_clickable_at(text, tone, duration_ms, position, None);
    }

    /// Always-topmost status toast with an optional body click callback and configurable position.
    /// When `on_body_click` is `None`, the toast stays strictly click-through (`WS_EX_TRANSPARENT`).
    pub fn show_status_clickable_at(
        &self,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
        on_body_click: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        *self
            .shared
            .status_payload
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(StatusPayload {
            text: text.into(),
            tone,
            duration_ms: duration_ms.clamp(500, 15_000),
            position,
            actions: Vec::new(),
            on_body_click,
        });
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_SHOW_STATUS,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    /// Always-topmost interactive Win11 Acrylic notification with clickable buttons.
    pub fn show_status_with_actions(
        &self,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        actions: Vec<PopupAction>,
    ) {
        self.show_status_with_actions_at(text, tone, duration_ms, PopupPosition::TopCenter, actions);
    }

    /// Always-topmost interactive Win11 Acrylic notification at a configurable screen anchor.
    pub fn show_status_with_actions_at(
        &self,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
        actions: Vec<PopupAction>,
    ) {
        *self
            .shared
            .status_payload
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(StatusPayload {
            text: text.into(),
            tone,
            duration_ms: duration_ms.clamp(500, 15_000),
            position,
            actions,
            on_body_click: None,
        });
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_SHOW_STATUS,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    /// Dismisses any currently visible status / interactive notification popup.
    #[allow(dead_code)]
    pub fn dismiss_status(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_HIDE_STATUS,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn close(&self) {
        let raw = self.hwnd.swap(0, Ordering::AcqRel);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_CLOSE_POPUPS,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnimPhase {
    Hidden,
    Entering,
    Visible,
    Exiting,
}

struct AnimState {
    phase: AnimPhase,
    started: Instant,
    base_x: i32,
    base_y: i32,
    slide_px: i32,
    last_dy: i32,
}

impl Default for AnimState {
    fn default() -> Self {
        Self {
            phase: AnimPhase::Hidden,
            started: Instant::now(),
            base_x: 0,
            base_y: 0,
            slide_px: 12,
            last_dy: i32::MIN,
        }
    }
}

struct PopupsCtx {
    shared: Arc<SharedPopups>,
    painter: Painter,
    anim_timer: HANDLE,
    anim_armed: bool,
    lock_hwnd: HWND,
    lock_dcomp: Option<DCompSurface>,
    lock_canvas: Option<Canvas>,
    lock_scratch: Vec<u8>,
    lock_w: i32,
    lock_h: i32,
    lock_anim: AnimState,
    status_hwnd: HWND,
    status_dcomp: Option<DCompSurface>,
    status_canvas: Option<Canvas>,
    status_scratch: Vec<u8>,
    status_w: i32,
    status_h: i32,
    status_anim: AnimState,
    status_active: Option<StatusPayload>,
    status_btn_rects: Vec<[f32; 4]>,
    status_hover_btn: Option<usize>,
    status_fullscreen_quiet: bool,
}

thread_local! {
    static POPUPS_PTR: RefCell<*mut PopupsCtx> = const { RefCell::new(std::ptr::null_mut()) };
}

fn with_popups<R>(f: impl FnOnce(&mut PopupsCtx) -> R) -> Option<R> {
    POPUPS_PTR.with(|cell| {
        let ptr = *cell.borrow();
        if ptr.is_null() {
            None
        } else {
            Some(f(unsafe { &mut *ptr }))
        }
    })
}

fn run_popups_thread(shared: Arc<SharedPopups>, hwnd_out: Arc<AtomicIsize>) {
    let Some(painter) = Painter::new(14, "") else {
        return;
    };
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cls = w!("AlcorDCompPopupClass");
    unsafe {
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popups_wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    }

    // WS_EX_NOREDIRECTIONBITMAP + DirectComposition SwapChain allows DWM Acrylic blur to
    // shine cleanly behind every pixel rendered by our premultiplied Canvas!
    let ex_pass = WS_EX_NOREDIRECTIONBITMAP
        | WS_EX_TOPMOST
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TRANSPARENT;
    let lock_hwnd = unsafe {
        CreateWindowExW(
            ex_pass,
            cls,
            w!("AlcorLockFlyout"),
            WS_POPUP,
            0,
            0,
            160,
            50,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    };
    let status_hwnd = unsafe {
        CreateWindowExW(
            ex_pass,
            cls,
            w!("AlcorStatusFlyout"),
            WS_POPUP,
            0,
            0,
            300,
            44,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    };

    if lock_hwnd.0.is_null() {
        return;
    }

    // Lazily initialize DirectComposition surfaces on first popup (sharing a single
    // minimum-power iGPU D3D11 device) so startup uses zero extra GPU memory or contexts.
    let lock_dcomp: Option<DCompSurface> = None;
    let status_dcomp: Option<DCompSurface> = None;

    let anim_timer = unsafe {
        CreateWaitableTimerExW(
            None,
            PCWSTR::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            0x001F0003, // TIMER_ALL_ACCESS
        )
        .unwrap_or_default()
    };

    let mut ctx = Box::new(PopupsCtx {
        shared,
        painter,
        anim_timer,
        anim_armed: false,
        lock_hwnd,
        lock_dcomp,
        lock_canvas: None,
        lock_scratch: Vec::new(),
        lock_w: 160,
        lock_h: 50,
        lock_anim: AnimState::default(),
        status_hwnd,
        status_dcomp,
        status_canvas: None,
        status_scratch: Vec::new(),
        status_w: 300,
        status_h: 44,
        status_anim: AnimState::default(),
        status_active: None,
        status_btn_rects: Vec::new(),
        status_hover_btn: None,
        status_fullscreen_quiet: false,
    });
    let raw = &mut *ctx as *mut PopupsCtx;
    POPUPS_PTR.with(|c| *c.borrow_mut() = raw);
    hwnd_out.store(lock_hwnd.0 as isize, Ordering::Release);

    let mut msg = MSG::default();
    let handles = [anim_timer];
    'msg_loop: loop {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'msg_loop;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let wait_res = if !anim_timer.is_invalid() {
            unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            }
        } else {
            unsafe { MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
        };
        if wait_res == WAIT_OBJECT_0 {
            ctx.tick_all_anims();
        }
    }

    hwnd_out.store(0, Ordering::Release);
    POPUPS_PTR.with(|c| *c.borrow_mut() = std::ptr::null_mut());
    unsafe {
        if !anim_timer.is_invalid() {
            let _ = CancelWaitableTimer(anim_timer);
            let _ = CloseHandle(anim_timer);
        }
        if !status_hwnd.0.is_null() {
            let _ = DestroyWindow(status_hwnd);
        }
        let _ = DestroyWindow(lock_hwnd);
    }
}

/// Returns `(primary_hmonitor, work_area, dpi_scale)` for the CURRENT primary display
/// (always anchored at virtual desktop origin `(0, 0)`), so popups immediately follow
/// primary monitor switches with the exact DPI and GPU of the new primary display.
fn primary_monitor_info() -> (HMONITOR, RECT, f32) {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let wa = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            let mut r = RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            };
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut r as *mut RECT).cast()),
                windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            r
        };
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let s = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
            && dpi_x >= 96
        {
            dpi_x as f32 / 96.0
        } else {
            1.0
        };
        (hmon, wa, s)
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn ease_in_cubic(t: f32) -> f32 {
    let c = t.clamp(0.0, 1.0);
    c * c * c
}

impl PopupsCtx {
    fn show_lock(&mut self, ev: LockKeyEvent) {
        let dark = self.shared.dark_mode.load(Ordering::Acquire);
        let acrylic = self.shared.lock_acrylic.load(Ordering::Acquire);
        let dur = self.shared.lock_duration_ms.load(Ordering::Acquire);

        let (primary_hmon, wa, s) = primary_monitor_info();

        let label = match ev.key {
            LockKeyKind::CapsLock => "Caps Lock",
            LockKeyKind::NumLock => "Num Lock",
            LockKeyKind::ScrollLock => "Scroll Lock",
            LockKeyKind::Insert => "Insert",
        };
        let font_sz = (14.0 * s).round() as i32;
        let text_w = self.painter.measure_text(label, font_sz, false) as f32;

        let w = (46.0 * s + text_w + 22.0 * s)
            .clamp(124.0 * s, 184.0 * s)
            .round() as i32;
        let h = (50.0 * s).round() as i32;
        self.lock_w = w;
        self.lock_h = h;
        apply_win11_acrylic_popup(self.lock_hwnd, dark, acrylic);

        let mut canvas = Canvas::new(w, h);
        // Match left Taskbar Monitor / Win11 flyout surface (#FAFAFC light / #282930 dark)
        let bg = if dark {
            rgb_hex(0x282930)
        } else {
            rgb_hex(0xFAFAFC)
        };
        canvas.fill_rounded_rect(
            [0.0, 0.0, w as f32, h as f32],
            0.0,
            bg,
            if acrylic { 0.92 } else { 0.99 },
        );

        let ink = if dark {
            rgb_hex(0xFFFFFF)
        } else {
            rgb_hex(0x1A1A1A)
        };
        let accent = system_accent_rgb(dark);

        // Exact LockWindow.xaml visual proportions: 20px outline padlock left + centered 14px text + 60x3 bottom accent bar
        let icon_sz = 20.0 * s;
        let icon_cx = 16.0 * s + icon_sz * 0.5;
        let cy = h as f32 * 0.43;
        canvas.draw_icon_padlock(
            icon_cx,
            cy,
            icon_sz,
            ev.is_on,
            ink,
            if ev.is_on { 0.94 } else { 0.62 },
        );

        let text_area_l = 38.0 * s;
        let text_area_r = w as f32 - 12.0 * s;
        let tx = text_area_l + ((text_area_r - text_area_l - text_w) * 0.5).max(0.0);
        canvas.draw_text(
            &self.painter,
            label,
            font_sz,
            false,
            [tx, cy + self.painter.cap_height(font_sz) * 0.46],
            ink,
            0.96,
        );

        let bar_w = 60.0 * s;
        let bar_h = 3.0 * s;
        let bx = (w as f32 - bar_w) * 0.5;
        let by = h as f32 - 7.0 * s - bar_h;
        canvas.fill_rounded_rect(
            [bx, by, bx + bar_w, by + bar_h],
            bar_h * 0.5,
            if ev.is_on { accent } else { ink },
            if ev.is_on { 0.98 } else { 0.24 },
        );

        self.lock_canvas = Some(canvas);

        let pos = PopupPosition::from_u8(self.shared.lock_position.load(Ordering::Acquire));
        let (x, y, slide) = compute_popup_origin(wa, w, h, s, pos, 24.0, 44.0, false);

        let already_visible = matches!(
            self.lock_anim.phase,
            AnimPhase::Visible | AnimPhase::Entering
        );
        let start_dy = if already_visible { 0 } else { slide };
        self.lock_anim = AnimState {
            phase: if already_visible {
                AnimPhase::Visible
            } else {
                AnimPhase::Entering
            },
            started: Instant::now(),
            base_x: x,
            base_y: y,
            slide_px: slide,
            last_dy: start_dy,
        };

        // Ensure DComp surface is bound directly to the GPU driving the current primary monitor.
        if self
            .lock_dcomp
            .as_ref()
            .is_some_and(|d| !d.matches_monitor(primary_hmon))
        {
            self.lock_dcomp = None;
        }
        if self.lock_dcomp.is_none() && !self.lock_hwnd.0.is_null() {
            self.lock_dcomp = self
                .status_dcomp
                .as_ref()
                .filter(|base| base.matches_monitor(primary_hmon))
                .and_then(|base| base.share_for_hwnd(self.lock_hwnd, w, h).ok())
                .or_else(|| DCompSurface::new_for_monitor(self.lock_hwnd, primary_hmon, w, h).ok());
        }
        if let (Some(dcomp), Some(c)) = (&mut self.lock_dcomp, &self.lock_canvas) {
            c.to_bgra_bytes_alpha_into(
                &mut self.lock_scratch,
                false,
                if already_visible { 1.0 } else { 0.15 },
            );
            dcomp.present(w, h, &self.lock_scratch);
        }
        unsafe {
            let _ = SetWindowPos(
                self.lock_hwnd,
                Some(HWND_TOPMOST),
                x,
                y + start_dy,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
            );
            SetTimer(Some(self.lock_hwnd), TIMER_HIDE_LOCK, dur, None);
            SetTimer(Some(self.lock_hwnd), TIMER_KEEP_TOPMOST, 250, None);
        }
        self.sync_anim_timer();
    }

    fn sync_anim_timer(&mut self) {
        if self.anim_timer.is_invalid() {
            return;
        }
        let need = matches!(
            self.lock_anim.phase,
            AnimPhase::Entering | AnimPhase::Exiting
        ) || matches!(
            self.status_anim.phase,
            AnimPhase::Entering | AnimPhase::Exiting
        );
        if need && !self.anim_armed {
            let tick_ms = if !alcor_core::qos::dc_balanced_animations_active() {
                ANIM_TICK_AC_MS
            } else {
                ANIM_TICK_DC_MS
            };
            let due: i64 = -(tick_ms as i64) * 10_000;
            unsafe {
                let _ = SetWaitableTimer(self.anim_timer, &due, tick_ms, None, None, false);
            }
            self.anim_armed = true;
        } else if !need && self.anim_armed {
            unsafe {
                let _ = CancelWaitableTimer(self.anim_timer);
            }
            self.anim_armed = false;
        }
        if matches!(self.lock_anim.phase, AnimPhase::Hidden)
            && matches!(self.status_anim.phase, AnimPhase::Hidden)
        {
            unsafe {
                let _ = KillTimer(Some(self.lock_hwnd), TIMER_KEEP_TOPMOST);
            }
            if let Some(ref dcomp) = self.lock_dcomp {
                dcomp.trim();
            } else if let Some(ref dcomp) = self.status_dcomp {
                dcomp.trim();
            }
        }
    }

    fn tick_all_anims(&mut self) {
        if matches!(
            self.lock_anim.phase,
            AnimPhase::Entering | AnimPhase::Exiting
        ) {
            self.tick_lock_anim();
        }
        if matches!(
            self.status_anim.phase,
            AnimPhase::Entering | AnimPhase::Exiting
        ) {
            self.tick_status_anim();
        }
        self.sync_anim_timer();
    }

    fn tick_lock_anim(&mut self) {
        match self.lock_anim.phase {
            AnimPhase::Entering => {
                let t = (self.lock_anim.started.elapsed().as_secs_f32() * 1000.0) / ENTER_MS;
                let e = ease_out_cubic(t);
                let dy = ((1.0 - e) * self.lock_anim.slide_px as f32).round() as i32;
                if let (Some(dcomp), Some(c)) = (&mut self.lock_dcomp, &self.lock_canvas) {
                    c.to_bgra_bytes_alpha_into(&mut self.lock_scratch, false, e);
                    dcomp.present(self.lock_w, self.lock_h, &self.lock_scratch);
                }
                if dy != self.lock_anim.last_dy {
                    self.lock_anim.last_dy = dy;
                    unsafe {
                        let _ = SetWindowPos(
                            self.lock_hwnd,
                            None,
                            self.lock_anim.base_x,
                            self.lock_anim.base_y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                if t >= 1.0 {
                    self.lock_anim.phase = AnimPhase::Visible;
                }
            }
            AnimPhase::Exiting => {
                let t = (self.lock_anim.started.elapsed().as_secs_f32() * 1000.0) / EXIT_MS;
                let e = ease_in_cubic(t);
                let dy = (e * self.lock_anim.slide_px as f32).round() as i32;
                let alpha = (1.0 - e).clamp(0.0, 1.0);
                if let (Some(dcomp), Some(c)) = (&mut self.lock_dcomp, &self.lock_canvas) {
                    c.to_bgra_bytes_alpha_into(&mut self.lock_scratch, false, alpha);
                    dcomp.present(self.lock_w, self.lock_h, &self.lock_scratch);
                }
                if dy != self.lock_anim.last_dy {
                    self.lock_anim.last_dy = dy;
                    unsafe {
                        let _ = SetWindowPos(
                            self.lock_hwnd,
                            None,
                            self.lock_anim.base_x,
                            self.lock_anim.base_y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                if t >= 1.0 {
                    self.lock_anim.phase = AnimPhase::Hidden;
                    self.lock_canvas = None;
                    self.lock_scratch.clear();
                    self.lock_scratch.shrink_to_fit();
                    unsafe {
                        let _ = ShowWindow(self.lock_hwnd, SW_HIDE);
                    }
                }
            }
            _ => {}
        }
    }

    fn show_status(&mut self, payload: StatusPayload) {
        if self.status_hwnd.0.is_null() {
            return;
        }
        let interactive = payload.is_interactive();
        unsafe {
            let ex = GetWindowLongPtrW(self.status_hwnd, GWL_EXSTYLE);
            let through = WS_EX_TRANSPARENT.0 as isize;
            let wanted = if interactive {
                ex & !through
            } else {
                ex | through
            };
            if wanted != ex {
                SetWindowLongPtrW(self.status_hwnd, GWL_EXSTYLE, wanted);
            }
        }
        let dur = payload.duration_ms;
        self.status_active = Some(payload);
        self.status_hover_btn = None;
        self.build_status_canvas(true);
        unsafe {
            SetTimer(Some(self.lock_hwnd), TIMER_HIDE_STATUS, dur, None);
        }
    }

    fn build_status_canvas(&mut self, animate_enter: bool) {
        let Some(payload) = self.status_active.clone() else {
            return;
        };
        let dark = self.shared.dark_mode.load(Ordering::Acquire);
        let (primary_hmon, wa, s) = primary_monitor_info();
        let fs_quiet = !payload.is_interactive() && alcor_core::qos::is_fullscreen_active();
        self.status_fullscreen_quiet = fs_quiet;

        let font_sz = (13.0 * s).round() as i32;
        let btn_font_sz = (12.0 * s).round() as i32;
        let text_w = self.painter.measure_text(&payload.text, font_sz, true) as f32;

        let mut btns_total_w = 0.0f32;
        let mut btn_widths = Vec::new();
        for act in &payload.actions {
            let bw = (self.painter.measure_text(&act.label, btn_font_sz, true) as f32 + 18.0 * s)
                .max(64.0 * s);
            btn_widths.push(bw);
            btns_total_w += bw + 6.0 * s;
        }
        if !btn_widths.is_empty() {
            btns_total_w += 8.0 * s;
        }

        let max_w = ((wa.right - wa.left) as f32 * 0.92).max(260.0 * s);
        let dot_cx = 15.0 * s;
        let text_x = 26.0 * s;
        let pad_r = 14.0 * s;
        let content_w = text_x + text_w + btns_total_w + pad_r;
        let truncated = content_w > max_w;
        let w = content_w.clamp(72.0 * s, max_w).ceil() as i32;
        let h = if payload.actions.is_empty() {
            (40.0 * s).round() as i32
        } else {
            (48.0 * s).round() as i32
        };

        self.status_w = w;
        self.status_h = h;
        // Over fullscreen games, disable DWM Acrylic backdrop readback for non-interactive status
        // toasts so DWM never stalls game flip/DirectFlip presentation.
        apply_win11_acrylic_popup(self.status_hwnd, dark, !fs_quiet);

        let mut canvas = Canvas::new(w, h);
        let bg = if dark {
            rgb_hex(0x282930)
        } else {
            rgb_hex(0xFAFAFC)
        };
        canvas.fill_rounded_rect(
            [0.0, 0.0, w as f32, h as f32],
            0.0,
            bg,
            if fs_quiet { 0.96 } else { 0.94 },
        );

        let ink = if dark {
            rgb_hex(0xFFFFFF)
        } else {
            rgb_hex(0x1A1A1A)
        };
        let accent = system_accent_rgb(dark);
        let accent_luma = accent[0] * 0.299 + accent[1] * 0.587 + accent[2] * 0.114;
        let accent_ink = if accent_luma > 0.58 {
            rgb_hex(0x101318)
        } else {
            rgb_hex(0xFFFFFF)
        };

        let dot_rgb = match payload.tone {
            StatusTone::Info => accent,
            StatusTone::Success => rgb_hex(0x30C87B),
            StatusTone::Error => rgb_hex(0xFF5A5A),
        };
        canvas.fill_circle(dot_cx, h as f32 * 0.5, 4.0 * s, dot_rgb, 0.98);

        let text_right = (w as f32 - pad_r - btns_total_w + 2.0 * s).max(text_x + 16.0 * s);
        canvas.draw_text_clipped(
            &self.painter,
            &payload.text,
            font_sz,
            true,
            [
                text_x,
                h as f32 * 0.5 + self.painter.cap_height(font_sz) * 0.44,
            ],
            [text_x - 2.0 * s, 0.0, text_right, h as f32],
            0.0,
            if truncated { 6.0 * s } else { 0.0 },
            ink,
            0.96,
        );

        self.status_btn_rects.clear();
        if !payload.actions.is_empty() {
            let mut bx = w as f32 - 12.0 * s - btns_total_w + 8.0 * s;
            let btn_h = 28.0 * s;
            let by = (h as f32 - btn_h) * 0.5;
            for (idx, (act, bw)) in payload.actions.iter().zip(btn_widths.iter()).enumerate() {
                let r = [bx, by, bx + *bw, by + btn_h];
                self.status_btn_rects.push(r);
                let hovered = self.status_hover_btn == Some(idx);
                if act.primary {
                    canvas.fill_rounded_rect(r, 5.0 * s, accent, if hovered { 0.88 } else { 1.0 });
                } else {
                    canvas.fill_rounded_rect(r, 5.0 * s, ink, if hovered { 0.18 } else { 0.11 });
                }
                let tw = self.painter.measure_text(&act.label, btn_font_sz, true) as f32;
                let tx = bx + (*bw - tw) * 0.5;
                let ty = by + btn_h * 0.5 + self.painter.cap_height(btn_font_sz) * 0.42;
                canvas.draw_text(
                    &self.painter,
                    &act.label,
                    btn_font_sz,
                    true,
                    [tx, ty],
                    if act.primary { accent_ink } else { ink },
                    0.96,
                );
                bx += *bw + 6.0 * s;
            }
        }

        self.status_canvas = Some(canvas);

        let (x, y, slide) = compute_popup_origin(wa, w, h, s, payload.position, 24.0, 44.0, fs_quiet);

        if animate_enter {
            self.status_anim = AnimState {
                phase: AnimPhase::Entering,
                started: Instant::now(),
                base_x: x,
                base_y: y,
                slide_px: slide,
                last_dy: slide,
            };
        }

        // Bind directly to the GPU driving the current primary monitor (zero cross-GPU copy).
        if self
            .status_dcomp
            .as_ref()
            .is_some_and(|d| !d.matches_monitor(primary_hmon))
        {
            self.status_dcomp = None;
        }
        if self.status_dcomp.is_none() && !self.status_hwnd.0.is_null() {
            self.status_dcomp = self
                .lock_dcomp
                .as_ref()
                .filter(|base| base.matches_monitor(primary_hmon))
                .and_then(|base| base.share_for_hwnd(self.status_hwnd, w, h).ok())
                .or_else(|| {
                    DCompSurface::new_for_monitor(self.status_hwnd, primary_hmon, w, h).ok()
                });
        }
        if let (Some(dcomp), Some(c)) = (&mut self.status_dcomp, &self.status_canvas) {
            let alpha = if animate_enter { 0.15 } else { 1.0 };
            c.to_bgra_bytes_alpha_into(&mut self.status_scratch, false, alpha);
            dcomp.present(w, h, &self.status_scratch);
        }

        if animate_enter {
            unsafe {
                let _ = SetWindowPos(
                    self.status_hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y + slide,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
                );
                if !fs_quiet {
                    SetTimer(Some(self.lock_hwnd), TIMER_KEEP_TOPMOST, 250, None);
                }
            }
            self.sync_anim_timer();
        } else if !fs_quiet {
            unsafe { reassert_topmost_if_obscured(self.status_hwnd) };
        }
    }

    fn tick_status_anim(&mut self) {
        match self.status_anim.phase {
            AnimPhase::Entering => {
                let t = (self.status_anim.started.elapsed().as_secs_f32() * 1000.0) / ENTER_MS;
                let e = ease_out_cubic(t);
                let dy = ((1.0 - e) * self.status_anim.slide_px as f32).round() as i32;
                if let (Some(dcomp), Some(c)) = (&mut self.status_dcomp, &self.status_canvas) {
                    c.to_bgra_bytes_alpha_into(&mut self.status_scratch, false, e);
                    dcomp.present(self.status_w, self.status_h, &self.status_scratch);
                }
                if dy != self.status_anim.last_dy {
                    self.status_anim.last_dy = dy;
                    unsafe {
                        let _ = SetWindowPos(
                            self.status_hwnd,
                            None,
                            self.status_anim.base_x,
                            self.status_anim.base_y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                if t >= 1.0 {
                    self.status_anim.phase = AnimPhase::Visible;
                }
            }
            AnimPhase::Exiting => {
                let t = (self.status_anim.started.elapsed().as_secs_f32() * 1000.0) / EXIT_MS;
                let e = ease_in_cubic(t);
                let dy = (e * self.status_anim.slide_px as f32).round() as i32;
                let alpha = (1.0 - e).clamp(0.0, 1.0);
                if let (Some(dcomp), Some(c)) = (&mut self.status_dcomp, &self.status_canvas) {
                    c.to_bgra_bytes_alpha_into(&mut self.status_scratch, false, alpha);
                    dcomp.present(self.status_w, self.status_h, &self.status_scratch);
                }
                if dy != self.status_anim.last_dy {
                    self.status_anim.last_dy = dy;
                    unsafe {
                        let _ = SetWindowPos(
                            self.status_hwnd,
                            None,
                            self.status_anim.base_x,
                            self.status_anim.base_y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                if t >= 1.0 {
                    self.status_anim.phase = AnimPhase::Hidden;
                    self.status_active = None;
                    self.status_canvas = None;
                    self.status_scratch.clear();
                    self.status_scratch.shrink_to_fit();
                    self.status_btn_rects.clear();
                    self.status_hover_btn = None;
                    unsafe {
                        let _ = ShowWindow(self.status_hwnd, SW_HIDE);
                    }
                }
            }
            _ => {}
        }
    }

    fn begin_hide_status(&mut self) {
        if matches!(
            self.status_anim.phase,
            AnimPhase::Hidden | AnimPhase::Exiting
        ) {
            return;
        }
        self.status_anim.phase = AnimPhase::Exiting;
        self.status_anim.started = Instant::now();
        unsafe {
            let _ = KillTimer(Some(self.lock_hwnd), TIMER_HIDE_STATUS);
        }
        self.sync_anim_timer();
    }
}

unsafe extern "system" fn popups_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = with_popups(|ctx| -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_MOUSEACTIVATE => {
                let interactive = hwnd == ctx.status_hwnd
                    && ctx
                        .status_active
                        .as_ref()
                        .is_some_and(|p| !p.actions.is_empty());
                Some(LRESULT(if interactive {
                    MA_NOACTIVATE as isize
                } else {
                    MA_NOACTIVATEANDEAT as isize
                }))
            }
            WM_NCHITTEST => {
                let interactive = hwnd == ctx.status_hwnd
                    && ctx
                        .status_active
                        .as_ref()
                        .is_some_and(StatusPayload::is_interactive);
                Some(LRESULT(if interactive {
                    HTCLIENT as isize
                } else {
                    HTTRANSPARENT as isize
                }))
            }
            WM_PAINT => {
                // Validate update rect immediately so Windows does not infinitely re-synthesize
                // WM_PAINT and starve WM_TIMER animations and auto-hide timers!
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if hwnd == ctx.status_hwnd => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let hit = ctx
                    .status_btn_rects
                    .iter()
                    .position(|[l, t, r, b]| x >= *l && x <= *r && y >= *t && y <= *b);
                if hit != ctx.status_hover_btn {
                    ctx.status_hover_btn = hit;
                    ctx.build_status_canvas(false);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP if hwnd == ctx.status_hwnd => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let hit = ctx
                    .status_btn_rects
                    .iter()
                    .position(|[l, t, r, b]| x >= *l && x <= *r && y >= *t && y <= *b);
                if let Some(idx) = hit {
                    if let Some(cb) = ctx
                        .status_active
                        .as_ref()
                        .and_then(|p| p.actions.get(idx))
                        .map(|a| a.on_click.clone())
                    {
                        ctx.begin_hide_status();
                        std::thread::spawn(move || cb());
                    }
                } else if let Some(cb) = ctx
                    .status_active
                    .as_ref()
                    .and_then(|p| p.on_body_click.clone())
                {
                    ctx.begin_hide_status();
                    std::thread::spawn(move || cb());
                }
                Some(LRESULT(0))
            }
            MSG_SHOW_LOCK => {
                let ev = *ctx
                    .shared
                    .lock_payload
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(ev) = ev {
                    ctx.show_lock(ev);
                }
                Some(LRESULT(0))
            }
            MSG_SHOW_STATUS => {
                let payload = ctx
                    .shared
                    .status_payload
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(payload) = payload {
                    ctx.show_status(payload);
                }
                Some(LRESULT(0))
            }
            MSG_HIDE_STATUS => {
                ctx.begin_hide_status();
                Some(LRESULT(0))
            }
            MSG_CLOSE_POPUPS => {
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_HIDE_LOCK => {
                        unsafe {
                            let _ = KillTimer(Some(ctx.lock_hwnd), TIMER_HIDE_LOCK);
                        }
                        if matches!(
                            ctx.lock_anim.phase,
                            AnimPhase::Visible | AnimPhase::Entering
                        ) {
                            ctx.lock_anim.phase = AnimPhase::Exiting;
                            ctx.lock_anim.started = Instant::now();
                            ctx.sync_anim_timer();
                        }
                    }
                    TIMER_HIDE_STATUS => ctx.begin_hide_status(),
                    TIMER_KEEP_TOPMOST => unsafe {
                        let lock_hidden = matches!(ctx.lock_anim.phase, AnimPhase::Hidden);
                        let status_hidden = matches!(ctx.status_anim.phase, AnimPhase::Hidden);
                        if lock_hidden && status_hidden {
                            let _ = KillTimer(Some(ctx.lock_hwnd), TIMER_KEEP_TOPMOST);
                        } else if alcor_core::qos::is_display_on() {
                            if !lock_hidden {
                                reassert_topmost_if_obscured(ctx.lock_hwnd);
                            }
                            if !status_hidden && !ctx.status_fullscreen_quiet {
                                reassert_topmost_if_obscured(ctx.status_hwnd);
                            }
                        }
                    },
                    _ => {}
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    })
    .flatten();

    if let Some(res) = handled {
        return res;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
