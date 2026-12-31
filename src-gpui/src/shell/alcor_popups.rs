//! Genuine Windows 11 DWM Acrylic floating popup windows (`DirectComposition` +
//! `ACCENT_ENABLE_ACRYLICBLURBEHIND` + `DWMWCP_ROUND`):
//! 1. **Lock Keys Flyout** — FluentFlyout `LockWindow` replica (`160 × 50 DIP`).
//! 2. **Collision-Free Multi-Slot Status & Interactive Toasts** (up to 3 simultaneous
//!    slots with per-channel in-place deduplication, sticky saving state, vertical
//!    stacking across shared screen anchors, interactive-toast protection, and strict
//!    click-through / zero-readback quiet mode over fullscreen games).
//! 3. **Corner Recording Timer Badge** (`WDA_EXCLUDEFROMCAPTURE` so DXGI recording &
//!    screenshots never capture it, 1 FPS update, zero overhead when idle).

use super::alcor_render::{
    Canvas, DCompSurface, apply_win11_acrylic_popup, rgb_hex, system_accent_rgb,
};
use super::taskbar_draw::Painter;
use alcor_media::lock_keys::{LockKeyEvent, LockKeyKind};
use crate::settings::PopupPosition;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW, INFINITE,
    SetWaitableTimer, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW,
    GetWindowThreadProcessId, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, IsWindow,
    IsWindowVisible, KillTimer, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MA_NOACTIVATEANDEAT, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW,
    PostQuitMessage, QS_ALLINPUT, RegisterClassW, SPI_GETWORKAREA, SW_HIDE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage, WINDOW_DISPLAY_AFFINITY,
    WM_APP, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_PAINT, WM_POINTERCAPTURECHANGED, WM_POINTERDOWN,
    WM_POINTERACTIVATE, WM_POINTERUP, WM_QUIT, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, PA_NOACTIVATE, PT_TOUCH,
};
use windows::core::{BOOL, PCWSTR, w};

const MSG_SHOW_LOCK: u32 = WM_APP + 221;
const MSG_SHOW_STATUS: u32 = WM_APP + 222;
const MSG_CLOSE_POPUPS: u32 = WM_APP + 223;
const MSG_HIDE_STATUS: u32 = WM_APP + 224;
const MSG_UPDATE_REC_IND: u32 = WM_APP + 225;
const MSG_UPDATE_REC_COUNTDOWN: u32 = WM_APP + 226;

const TIMER_HIDE_LOCK: usize = 11;
const TIMER_HIDE_STATUS_BASE: usize = 20; // 20, 21, 22
const TIMER_KEEP_TOPMOST: usize = 13;

const STATUS_SLOT_COUNT: usize = 3;
const STACK_GAP_DIP: f32 = 8.0;
/// `WDA_EXCLUDEFROMCAPTURE` (Windows 10 2004+): visible to human eyes, invisible to DXGI/GDI capture.
const WDA_EXCLUDEFROMCAPTURE_FLAG: u32 = 0x0000_0011;
/// `WDA_NONE`: clears capture exclusion when overlays are hidden so DWM holds zero idle affinity state.
const WDA_NONE_FLAG: u32 = 0x0000_0000;

static POPUP_TOPMOST_GUARD: Mutex<super::desk::TopmostGuard> =
    Mutex::new(super::desk::TopmostGuard::new());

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
    let self_pid = std::process::id();
    let now = Instant::now();
    if let Ok(mut g) = POPUP_TOPMOST_GUARD.lock() {
        g.prune_unbeatable(|raw| {
            let h = HWND(raw as *mut _);
            unsafe { IsWindow(Some(h)).as_bool() && IsWindowVisible(h).as_bool() }
        });
    }
    let mut cur = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
    let mut steps = 0usize;
    let mut blocker: Option<HWND> = None;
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
                    // Never fight Alcor's own windows (e.g. Desktop Monitor or main window).
                    let mut prev_pid = 0u32;
                    unsafe { GetWindowThreadProcessId(prev, Some(&mut prev_pid)) };
                    if prev_pid != self_pid {
                        let mut cls = [0u16; 64];
                        let n = unsafe { GetClassNameW(prev, &mut cls) } as usize;
                        if !super::desk::utf16_matches_any(
                            &cls[..n],
                            &[
                                b"AlcorDCompPopupClass",
                                b"AlcorMediaFlyoutPopup",
                                b"AlcorWindowPickerOverlay",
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
                        ) {
                            let raw = prev.0 as isize;
                            let skip = POPUP_TOPMOST_GUARD.lock().is_ok_and(|g| {
                                g.is_unbeatable(raw) || g.in_ping_pong_cooldown(raw, now)
                            });
                            if !skip {
                                blocker = Some(prev);
                                break;
                            }
                        }
                    }
                }
            }
        }
        cur = unsafe { GetWindow(prev, GW_HWNDPREV) }.ok();
    }
    if let Some(blocker_hwnd) = blocker {
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
        };
        let still_above = unsafe { super::desk::is_window_above(hwnd, blocker_hwnd) };
        if let Ok(mut g) = POPUP_TOPMOST_GUARD.lock() {
            if still_above {
                g.mark_unbeatable(blocker_hwnd.0 as isize);
            } else {
                g.record_success(blocker_hwnd.0 as isize, now);
            }
        }
    }
}

#[cfg(test)]
static TEST_OFFSCREEN: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_LOOP_WAKES: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static POPUP_TOUCH_PID: std::cell::Cell<Option<(isize, u32)>> = const { std::cell::Cell::new(None) };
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
    #[cfg(test)]
    if TEST_OFFSCREEN.load(Ordering::Relaxed) {
        let slide_abs = if fs_quiet {
            0
        } else {
            (12.0 * s).round() as i32
        };
        return (-10000, -10000, if pos.is_bottom() { slide_abs } else { -slide_abs });
    }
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

const ANIM_TICK_AC_MS: i32 = 8; // 125 Hz on AC
const ANIM_TICK_DC_MS: i32 = 16; // 60 Hz on battery DC
const ENTER_MS: f32 = 160.0;
const EXIT_MS: f32 = 140.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Info,
    Success,
    Warn,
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
    channel: String,
    text: String,
    tone: StatusTone,
    /// `0` means sticky (stays visible until replaced on the same channel or dismissed).
    duration_ms: u32,
    position: PopupPosition,
    actions: Vec<PopupAction>,
    on_body_click: Option<Arc<dyn Fn() + Send + Sync>>,
    allow_click_in_fullscreen: bool,
}

impl StatusPayload {
    fn has_buttons(&self) -> bool {
        !self.actions.is_empty()
    }

    fn is_interactive(&self, fullscreen: bool) -> bool {
        if !self.actions.is_empty() {
            return true;
        }
        // In fullscreen games, keep DesktopOnly body-click toasts click-through so mouse lock
        // is never interrupted, while honoring explicit ToastClickMode::Always.
        self.on_body_click.is_some() && (!fullscreen || self.allow_click_in_fullscreen)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RecIndicatorState {
    visible: bool,
    paused: bool,
    mic_muted: bool,
    elapsed_secs: u64,
    position: PopupPosition,
    target_monitor: String,
}

impl Default for RecIndicatorState {
    fn default() -> Self {
        Self {
            visible: false,
            paused: false,
            mic_muted: false,
            elapsed_secs: 0,
            position: PopupPosition::TopRight,
            target_monitor: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RecCountdownState {
    remaining: u8,
    target_monitor: String,
}

struct SharedPopups {
    lock_payload: Mutex<Option<LockKeyEvent>>,
    status_queue: Mutex<VecDeque<StatusPayload>>,
    dismiss_channels: Mutex<Vec<String>>,
    rec_indicator: Mutex<RecIndicatorState>,
    rec_countdown: Mutex<RecCountdownState>,
    lock_duration_ms: AtomicU32,
    lock_position: AtomicU8,
    lock_acrylic: AtomicBool,
    dark_mode: AtomicBool,
    closed: AtomicBool,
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
            status_queue: Mutex::new(VecDeque::with_capacity(8)),
            dismiss_channels: Mutex::new(Vec::new()),
            rec_indicator: Mutex::new(RecIndicatorState::default()),
            rec_countdown: Mutex::new(RecCountdownState::default()),
            lock_duration_ms: AtomicU32::new(lock_duration_ms.clamp(500, 10_000)),
            lock_position: AtomicU8::new(lock_position.as_u8()),
            lock_acrylic: AtomicBool::new(lock_acrylic),
            dark_mode: AtomicBool::new(dark_mode),
            closed: AtomicBool::new(false),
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

    /// Updates the `WDA_EXCLUDEFROMCAPTURE` corner recording timer badge (zero overhead when hidden).
    pub fn update_record_indicator(
        &self,
        visible: bool,
        paused: bool,
        mic_muted: bool,
        elapsed_secs: u64,
        position: PopupPosition,
        target_monitor: String,
    ) {
        let next = RecIndicatorState {
            visible,
            paused,
            mic_muted,
            elapsed_secs,
            position,
            target_monitor,
        };
        let changed = {
            let mut g = self
                .shared
                .rec_indicator
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *g == next {
                false
            } else {
                *g = next;
                true
            }
        };
        if !changed {
            return;
        }
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_UPDATE_REC_IND,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    /// Shows (`remaining = 3..=1`) or hides (`remaining = 0`) the centered
    /// `WDA_EXCLUDEFROMCAPTURE` recording countdown overlay on `target_monitor`.
    pub fn update_record_countdown(&self, remaining: u8, target_monitor: String) {
        let next = RecCountdownState {
            remaining,
            target_monitor,
        };
        let changed = {
            let mut g = self
                .shared
                .rec_countdown
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *g == next {
                false
            } else {
                *g = next;
                true
            }
        };
        if !changed {
            return;
        }
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_UPDATE_REC_COUNTDOWN,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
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

    fn enqueue_status(&self, payload: StatusPayload) {
        {
            let mut q = self
                .shared
                .status_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // Coalesce queued duplicates on the same channel before waking UI thread.
            if let Some(existing) = q.iter_mut().find(|p| p.channel == payload.channel) {
                *existing = payload;
            } else {
                if q.len() >= 8 {
                    q.pop_front();
                }
                q.push_back(payload);
            }
        }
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

    pub fn show_status(&self, text: impl Into<String>, tone: StatusTone, duration_ms: u32) {
        self.show_channel_status(
            "general",
            text,
            tone,
            duration_ms,
            PopupPosition::TopCenter,
            None,
        );
    }

    pub fn show_status_at(
        &self,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
    ) {
        self.show_channel_status("general", text, tone, duration_ms, position, None);
    }

    pub fn show_status_clickable_at(
        &self,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
        on_body_click: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        self.show_channel_status("general", text, tone, duration_ms, position, on_body_click);
    }

    /// Channel-aware status toast: same channel updates in-place (zero stacking flicker);
    /// different channels at the same screen anchor stack vertically without overlapping.
    /// Pass `duration_ms == 0` for a sticky in-progress indicator (e.g. "Saving replay...").
    pub fn show_channel_status(
        &self,
        channel: impl Into<String>,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
        on_body_click: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        self.show_channel_status_ex(channel, text, tone, duration_ms, position, on_body_click, false);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_channel_status_ex(
        &self,
        channel: impl Into<String>,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
        on_body_click: Option<Arc<dyn Fn() + Send + Sync>>,
        allow_click_in_fullscreen: bool,
    ) {
        let clamped_dur = if duration_ms == 0 {
            0
        } else {
            duration_ms.clamp(500, 15_000)
        };
        self.enqueue_status(StatusPayload {
            channel: channel.into(),
            text: text.into(),
            tone,
            duration_ms: clamped_dur,
            position,
            actions: Vec::new(),
            on_body_click,
            allow_click_in_fullscreen,
        });
    }

    pub fn show_status_with_actions(
        &self,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        actions: Vec<PopupAction>,
    ) {
        self.show_channel_actions(
            "action",
            text,
            tone,
            duration_ms,
            PopupPosition::TopCenter,
            actions,
        );
    }

    pub fn show_status_with_actions_at(
        &self,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
        actions: Vec<PopupAction>,
    ) {
        self.show_channel_actions("action", text, tone, duration_ms, position, actions);
    }

    pub fn show_channel_actions(
        &self,
        channel: impl Into<String>,
        text: impl Into<String>,
        tone: StatusTone,
        duration_ms: u32,
        position: PopupPosition,
        actions: Vec<PopupAction>,
    ) {
        self.enqueue_status(StatusPayload {
            channel: channel.into(),
            text: text.into(),
            tone,
            duration_ms: duration_ms.clamp(1000, 15_000),
            position,
            actions,
            on_body_click: None,
            allow_click_in_fullscreen: true,
        });
    }

    pub fn dismiss_channel(&self, channel: &str) {
        if let Ok(mut list) = self.shared.dismiss_channels.lock() {
            list.push(channel.to_string());
        }
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_HIDE_STATUS,
                    WPARAM(1),
                    LPARAM(0),
                );
            }
        }
    }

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
        self.shared.closed.store(true, Ordering::Release);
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

struct StatusSlot {
    hwnd: HWND,
    dcomp: Option<DCompSurface>,
    canvas: Option<Canvas>,
    scratch: Vec<u8>,
    w: i32,
    h: i32,
    anim: AnimState,
    active: Option<StatusPayload>,
    btn_rects: Vec<[f32; 4]>,
    hover_btn: Option<usize>,
    down_btn: Option<Option<usize>>,
    tracking_leave: bool,
    styled_key: Option<(bool, bool)>,
    fullscreen_quiet: bool,
    seq: u64,
}

impl StatusSlot {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            dcomp: None,
            canvas: None,
            scratch: Vec::new(),
            w: 300,
            h: 44,
            anim: AnimState::default(),
            active: None,
            btn_rects: Vec::new(),
            hover_btn: None,
            down_btn: None,
            tracking_leave: false,
            styled_key: None,
            fullscreen_quiet: false,
            seq: 0,
        }
    }

    fn is_live(&self) -> bool {
        matches!(self.anim.phase, AnimPhase::Entering | AnimPhase::Visible)
    }

    fn is_hidden(&self) -> bool {
        matches!(self.anim.phase, AnimPhase::Hidden)
    }
}

struct PopupsCtx {
    shared: Arc<SharedPopups>,
    painter: Painter,
    anim_timer: HANDLE,
    anim_armed: bool,
    seq_counter: u64,
    lock_hwnd: HWND,
    lock_dcomp: Option<DCompSurface>,
    lock_canvas: Option<Canvas>,
    lock_scratch: Vec<u8>,
    lock_w: i32,
    lock_h: i32,
    lock_anim: AnimState,
    lock_pos: PopupPosition,
    slots: [StatusSlot; STATUS_SLOT_COUNT],
    rec_hwnd: HWND,
    rec_dcomp: Option<DCompSurface>,
    rec_canvas: Option<Canvas>,
    rec_scratch: Vec<u8>,
    rec_state: RecIndicatorState,
    rec_w: i32,
    rec_h: i32,
    rec_styled_dark: Option<bool>,
    rec_wda_active: bool,
    rec_last_rect: Option<(i32, i32, i32, i32)>,
    countdown_hwnd: HWND,
    countdown_dcomp: Option<DCompSurface>,
    countdown_canvas: Option<Canvas>,
    countdown_scratch: Vec<u8>,
    countdown_anim: AnimState,
    countdown_remaining: u8,
    countdown_w: i32,
    countdown_h: i32,
    countdown_fs_quiet: bool,
    countdown_wda_active: bool,
}

thread_local! {
    static POPUPS_PTR: RefCell<*mut PopupsCtx> = const { RefCell::new(std::ptr::null_mut()) };
    static POPUPS_BORROWED: Cell<bool> = const { Cell::new(false) };
    /// Lock-free mirror of `(slot_hwnd, is_live_and_interactive)` so synchronous Win32 callbacks
    /// (`WM_NCHITTEST`, `WM_SETCURSOR`, `WM_MOUSEACTIVATE`) during `SetWindowPos`/`ShowWindow`
    /// never re-enter `with_popups` and alias `&mut PopupsCtx`.
    static SLOT_INTERACTIVE: Cell<[(isize, bool); STATUS_SLOT_COUNT]> =
        const { Cell::new([(0, false); STATUS_SLOT_COUNT]) };
}

fn set_slot_interactive(idx: usize, hwnd: HWND, interactive: bool) {
    SLOT_INTERACTIVE.with(|cell| {
        let mut arr = cell.get();
        arr[idx] = (hwnd.0 as isize, interactive);
        cell.set(arr);
    });
}

fn is_hwnd_slot_interactive(hwnd: HWND) -> bool {
    let raw = hwnd.0 as isize;
    SLOT_INTERACTIVE.with(|cell| {
        cell.get()
            .iter()
            .any(|&(h, inter)| h == raw && inter)
    })
}

fn with_popups<R>(f: impl FnOnce(&mut PopupsCtx) -> R) -> Option<R> {
    POPUPS_PTR.with(|cell| {
        let ptr = *cell.borrow();
        if ptr.is_null() {
            return None;
        }
        let already = POPUPS_BORROWED.with(|b| b.replace(true));
        if already {
            return None;
        }
        struct ResetBorrow;
        impl Drop for ResetBorrow {
            fn drop(&mut self) {
                POPUPS_BORROWED.with(|b| b.set(false));
            }
        }
        let _guard = ResetBorrow;
        Some(f(unsafe { &mut *ptr }))
    })
}

fn run_popups_thread(shared: Arc<SharedPopups>, hwnd_out: Arc<AtomicIsize>) {
    let Some(painter) = Painter::new(14, "", 0) else {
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

    // WS_EX_LAYERED | WS_EX_TRANSPARENT is required by Win32 for genuine cross-process
    // mouse click-through (preventing non-interactive popups, countdowns, and recording
    // badges from intercepting WM_SETCURSOR / flickering the cursor during slide animations).
    let ex_pass = WS_EX_NOREDIRECTIONBITMAP
        | WS_EX_TOPMOST
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_LAYERED
        | WS_EX_TRANSPARENT;

    let make_win = |title: PCWSTR, w: i32, h: i32| unsafe {
        let h = CreateWindowExW(
            ex_pass,
            cls,
            title,
            WS_POPUP,
            0,
            0,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        if !h.0.is_null() {
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
        }
        h
    };

    let lock_hwnd = make_win(w!("AlcorLockFlyout"), 160, 50);
    if lock_hwnd.0.is_null() {
        return;
    }
    let s0 = make_win(w!("AlcorStatusFlyout0"), 300, 44);
    let s1 = make_win(w!("AlcorStatusFlyout1"), 300, 44);
    let s2 = make_win(w!("AlcorStatusFlyout2"), 300, 44);
    let rec_hwnd = make_win(w!("AlcorRecordBadge"), 92, 28);
    // Keep WDA_NONE while hidden so idle Alcor registers zero capture-exclusion HWNDs with DWM;
    // WDA_EXCLUDEFROMCAPTURE is applied strictly while the badge or countdown is visible.
    let countdown_hwnd = make_win(w!("AlcorRecordCountdown"), 196, 196);
    if !countdown_hwnd.0.is_null() {
        strip_transparent_hud_frame(countdown_hwnd);
    }

    let anim_timer = unsafe {
        CreateWaitableTimerExW(
            None,
            PCWSTR::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            0x001F0003,
        )
        .unwrap_or_default()
    };

    let mut ctx = Box::new(PopupsCtx {
        shared,
        painter,
        anim_timer,
        anim_armed: false,
        seq_counter: 0,
        lock_hwnd,
        lock_dcomp: None,
        lock_canvas: None,
        lock_scratch: Vec::new(),
        lock_w: 160,
        lock_h: 50,
        lock_anim: AnimState::default(),
        lock_pos: PopupPosition::TopCenter,
        slots: [StatusSlot::new(s0), StatusSlot::new(s1), StatusSlot::new(s2)],
        rec_hwnd,
        rec_dcomp: None,
        rec_canvas: None,
        rec_scratch: Vec::new(),
        rec_state: RecIndicatorState::default(),
        rec_w: 92,
        rec_h: 28,
        rec_styled_dark: None,
        rec_wda_active: false,
        rec_last_rect: None,
        countdown_hwnd,
        countdown_dcomp: None,
        countdown_canvas: None,
        countdown_scratch: Vec::new(),
        countdown_anim: AnimState::default(),
        countdown_remaining: 0,
        countdown_w: 196,
        countdown_h: 196,
        countdown_fs_quiet: false,
        countdown_wda_active: false,
    });
    let raw = &mut *ctx as *mut PopupsCtx;
    POPUPS_PTR.with(|c| *c.borrow_mut() = raw);
    for (i, h) in [s0, s1, s2].into_iter().enumerate() {
        set_slot_interactive(i, h, false);
    }
    hwnd_out.store(lock_hwnd.0 as isize, Ordering::Release);

    // Handle close() racing before hwnd_out was published, and drain pre-queued items cleanly.
    if ctx.shared.closed.load(Ordering::Acquire) {
        hwnd_out.store(0, Ordering::Release);
        POPUPS_PTR.with(|c| *c.borrow_mut() = std::ptr::null_mut());
        drop(ctx);
        unsafe {
            if !anim_timer.is_invalid() {
                let _ = CancelWaitableTimer(anim_timer);
                let _ = CloseHandle(anim_timer);
            }
            for h in [s0, s1, s2, rec_hwnd, countdown_hwnd, lock_hwnd] {
                if !h.0.is_null() {
                    let _ = DestroyWindow(h);
                }
            }
        }
        return;
    }
    ctx.drain_status_queue();
    ctx.update_record_indicator();
    ctx.update_record_countdown();

    let mut msg = MSG::default();
    let handles = [anim_timer];
    'msg_loop: loop {
        // Cap each message drain batch so high-frequency messages can never starve
        // waitable-timer animation ticks; BeginPaint/EndPaint in WM_PAINT guarantees
        // hidden WS_EX_NOREDIRECTIONBITMAP windows never loop WM_PAINT.
        let mut drained = 0u32;
        unsafe {
            while drained < 64 && PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                drained += 1;
                if msg.message == WM_QUIT {
                    break 'msg_loop;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if drained >= 64 {
            if ctx.anim_armed
                && !anim_timer.is_invalid()
                && unsafe { WaitForSingleObject(anim_timer, 0) } == WAIT_OBJECT_0
            {
                ctx.tick_all_anims();
            }
            continue;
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
        #[cfg(test)]
        if TEST_OFFSCREEN.load(Ordering::Relaxed) {
            TEST_LOOP_WAKES.fetch_add(1, Ordering::Relaxed);
        }
        if wait_res == WAIT_OBJECT_0 {
            ctx.tick_all_anims();
        }
    }

    hwnd_out.store(0, Ordering::Release);
    POPUPS_PTR.with(|c| *c.borrow_mut() = std::ptr::null_mut());
    // Drop `ctx` (releasing all IDCompositionTarget handles) BEFORE destroying HWNDs.
    drop(ctx);
    unsafe {
        if !anim_timer.is_invalid() {
            let _ = CancelWaitableTimer(anim_timer);
            let _ = CloseHandle(anim_timer);
        }
        for h in [s0, s1, s2, rec_hwnd, countdown_hwnd, lock_hwnd] {
            if !h.0.is_null() {
                let _ = DestroyWindow(h);
            }
        }
    }
}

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

/// Resolves `(HMONITOR, rcMonitor, rcWork, dpi_scale)` for a recording target
/// (`"primary"` or `"device:\\\\.\\DISPLAY2"`), falling back to the primary display.
fn monitor_info_for_target(target_monitor: &str) -> (HMONITOR, RECT, RECT, f32) {
    struct Search {
        want_device: String,
        found: Option<(HMONITOR, RECT, RECT)>,
    }
    unsafe extern "system" fn find_mon(
        hmon: HMONITOR,
        _: HDC,
        _: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(hmon, (&raw mut info).cast()) }.as_bool() {
            let end = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..end]);
            if name.eq_ignore_ascii_case(&search.want_device) {
                search.found = Some((hmon, info.monitorInfo.rcMonitor, info.monitorInfo.rcWork));
                return BOOL(0);
            }
        }
        TRUE
    }

    let resolved = if let Some(dev) = target_monitor.strip_prefix("device:")
        && !dev.trim().is_empty()
    {
        let mut search = Search {
            want_device: dev.trim().to_string(),
            found: None,
        };
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(find_mon),
                LPARAM((&raw mut search) as isize),
            );
        }
        search.found
    } else {
        None
    };

    let (hmon, full_rc, work_rc) = resolved.unwrap_or_else(|| unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            (hmon, mi.rcMonitor, mi.rcWork)
        } else {
            let (_, wa, _) = primary_monitor_info();
            (hmon, wa, wa)
        }
    });
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let s = unsafe {
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
            && dpi_x >= 96
        {
            dpi_x as f32 / 96.0
        } else {
            1.0
        }
    };
    (hmon, full_rc, work_rc, s)
}

/// Reads the live Windows system Light/Dark theme (`AppsUseLightTheme`) so transparent
/// floating HUD numerals automatically switch ink color with the OS theme.
fn system_uses_dark_theme() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut light = 1u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut bytes),
        );
    }
    light == 0
}

/// Strips DWM backdrop, non-client border, rounded-corner glass edge, and shadow so a
/// DirectComposition popup window renders purely transparent per-pixel glyphs without a box.
fn strip_transparent_hud_frame(hwnd: HWND) {
    use windows::Win32::Graphics::Dwm::{
        DWM_BB_ENABLE, DWM_BLURBEHIND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
        DWMNCRP_DISABLED, DWMSBT_NONE, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
        DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_DONOTROUND, DwmEnableBlurBehindWindow, DwmSetWindowAttribute,
    };
    unsafe {
        let ncrp: i32 = DWMNCRP_DISABLED.0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY,
            (&ncrp as *const i32).cast(),
            std::mem::size_of_val(&ncrp) as u32,
        );
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
        let no_border: u32 = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&no_border as *const u32).cast(),
            std::mem::size_of_val(&no_border) as u32,
        );
        let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        );
        let bb = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE,
            fEnable: false.into(),
            hRgnBlur: Default::default(),
            fTransitionOnMaximized: false.into(),
        };
        let _ = DwmEnableBlurBehindWindow(hwnd, &bb);
        super::alcor_render::set_window_composition_acrylic(hwnd, false, 0);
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
    fn share_or_new_dcomp(&self, hwnd: HWND, hmon: HMONITOR, w: i32, h: i32) -> Option<DCompSurface> {
        let candidates = [
            self.lock_dcomp.as_ref(),
            self.slots[0].dcomp.as_ref(),
            self.slots[1].dcomp.as_ref(),
            self.slots[2].dcomp.as_ref(),
            self.rec_dcomp.as_ref(),
            self.countdown_dcomp.as_ref(),
        ];
        for base in candidates.into_iter().flatten() {
            if base.matches_monitor(hmon)
                && let Ok(shared) = base.share_for_hwnd(hwnd, w, h)
            {
                return Some(shared);
            }
        }
        DCompSurface::new_for_monitor(hwnd, hmon, w, h).ok()
    }

    /// Computes vertical pixel offset for a status slot at `pos` so it NEVER overlaps
    /// the corner recording badge, lock-key popup, or older status slots at the same anchor.
    fn compute_stack_offset(&self, pos: PopupPosition, my_idx: usize, s: f32) -> i32 {
        let gap = (STACK_GAP_DIP * s).round() as i32;
        let mut offset = 0i32;

        // 1. Avoid the corner recording timer badge if visible at the same anchor.
        if self.rec_state.visible && self.rec_state.position == pos {
            offset += self.rec_h + gap;
        }
        // 2. Avoid the lock-key flyout if visible at the same anchor.
        if matches!(
            self.lock_anim.phase,
            AnimPhase::Entering | AnimPhase::Visible
        ) && self.lock_pos == pos
        {
            offset += self.lock_h + gap;
        }
        // 3. Stack after older live status slots sharing the exact same anchor.
        let my_seq = self.slots[my_idx].seq;
        let mut peers: Vec<(u64, i32)> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(i, sl)| {
                *i != my_idx
                    && sl.is_live()
                    && sl.active.as_ref().is_some_and(|p| p.position == pos)
                    && sl.seq < my_seq
            })
            .map(|(_, sl)| (sl.seq, sl.h))
            .collect();
        peers.sort_by_key(|(seq, _)| *seq);
        for (_, h) in peers {
            offset += h + gap;
        }

        if pos.is_bottom() { -offset } else { offset }
    }

    /// Reflows all currently visible status slots at `pos` immediately whenever another item
    /// at that anchor appears or disappears (lock-key, recording badge, or another toast).
    fn reflow_anchor(&mut self, pos: PopupPosition) {
        let (_, wa, s) = primary_monitor_info();
        for idx in 0..STATUS_SLOT_COUNT {
            if !self.slots[idx].is_live() {
                continue;
            }
            let Some(p_pos) = self.slots[idx].active.as_ref().map(|p| p.position) else {
                continue;
            };
            if p_pos != pos {
                continue;
            }
            let stack_dy = self.compute_stack_offset(pos, idx, s);
            let sl = &mut self.slots[idx];
            let (x, y, _) =
                compute_popup_origin(wa, sl.w, sl.h, s, pos, 24.0, 44.0, sl.fullscreen_quiet);
            let target_y = y + stack_dy;
            if sl.anim.base_y != target_y || sl.anim.base_x != x {
                sl.anim.base_x = x;
                sl.anim.base_y = target_y;
                let dy = if matches!(sl.anim.phase, AnimPhase::Visible) {
                    0
                } else {
                    sl.anim.last_dy.clamp(-40, 40)
                };
                unsafe {
                    let _ = SetWindowPos(
                        sl.hwnd,
                        None,
                        x,
                        target_y + dy,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    fn update_record_indicator(&mut self) {
        let state = self
            .shared
            .rec_indicator
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let prev_pos = self.rec_state.position;
        let prev_vis = self.rec_state.visible;
        self.rec_state = state.clone();

        if self.rec_hwnd.0.is_null() {
            return;
        }
        if !state.visible {
            if prev_vis {
                unsafe {
                    let _ = ShowWindow(self.rec_hwnd, SW_HIDE);
                    if self.rec_wda_active {
                        let _ = SetWindowDisplayAffinity(
                            self.rec_hwnd,
                            WINDOW_DISPLAY_AFFINITY(WDA_NONE_FLAG),
                        );
                        self.rec_wda_active = false;
                    }
                }
                self.rec_last_rect = None;
                self.rec_canvas = None;
                self.rec_scratch.clear();
                self.rec_scratch.shrink_to_fit();
                if let Some(ref dcomp) = self.rec_dcomp {
                    dcomp.trim();
                }
                self.reflow_anchor(prev_pos);
            }
            return;
        }

        let dark = self.shared.dark_mode.load(Ordering::Acquire);
        let (primary_hmon, _mon, wa, s) = monitor_info_for_target(&state.target_monitor);
        let mins = state.elapsed_secs / 60;
        let secs = state.elapsed_secs % 60;
        let time_text = if mins >= 60 {
            format!("{:02}:{:02}:{:02}", mins / 60, mins % 60, secs)
        } else {
            format!("{:02}:{:02}", mins, secs)
        };

        let font_sz = (12.5 * s).round() as i32;
        let text_w = self.painter.measure_text(&time_text, font_sz, true) as f32;
        let mic_extra = if state.mic_muted { 20.0 * s } else { 0.0 };
        let w = (28.0 * s + text_w + mic_extra + 12.0 * s)
            .clamp(74.0 * s, 172.0 * s)
            .ceil() as i32;
        let h = (28.0 * s).round() as i32;
        self.rec_w = w;
        self.rec_h = h;

        // Apply DWM frame attributes ONLY on first show or theme change (not every 1s tick!).
        if !prev_vis || self.rec_styled_dark != Some(dark) {
            self.rec_styled_dark = Some(dark);
            apply_win11_acrylic_popup(self.rec_hwnd, dark, false);
            unsafe {
                let no_border: u32 = windows::Win32::Graphics::Dwm::DWMWA_COLOR_NONE;
                let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                    self.rec_hwnd,
                    windows::Win32::Graphics::Dwm::DWMWA_BORDER_COLOR,
                    (&no_border as *const u32).cast(),
                    std::mem::size_of_val(&no_border) as u32,
                );
            }
        }

        let mut canvas = self.rec_canvas.take().unwrap_or_else(Canvas::empty);
        canvas.reset(w, h);
        let bg = if dark {
            rgb_hex(0x1C1D22)
        } else {
            rgb_hex(0x22242A)
        };
        canvas.fill_rounded_rect([0.0, 0.0, w as f32, h as f32], 0.0, bg, 0.88);

        let cy = h as f32 * 0.5;
        if state.paused {
            let amber = rgb_hex(0xF5A623);
            let bar_w = (2.6 * s).max(2.0);
            let bar_h = 9.0 * s;
            let bx = 11.0 * s;
            let by = cy - bar_h * 0.5;
            canvas.fill_rounded_rect([bx, by, bx + bar_w, by + bar_h], 1.0, amber, 0.98);
            canvas.fill_rounded_rect(
                [bx + bar_w + 2.5 * s, by, bx + bar_w * 2.0 + 2.5 * s, by + bar_h],
                1.0,
                amber,
                0.98,
            );
        } else {
            canvas.fill_circle(14.5 * s, cy, 4.0 * s, rgb_hex(0xFF4757), 0.98);
        }

        canvas.draw_text(
            &self.painter,
            &time_text,
            font_sz,
            true,
            [26.0 * s, cy + self.painter.cap_height(font_sz) * 0.44],
            rgb_hex(0xFFFFFF),
            0.96,
        );

        if state.mic_muted {
            // Crisp microphone-muted badge indicator to the right of the timer.
            let mx = 26.0 * s + text_w + 11.0 * s;
            let coral = rgb_hex(0xFF6B6B);
            let cap_w = 5.0 * s;
            let cap_h = 8.0 * s;
            canvas.fill_rounded_rect(
                [mx - cap_w * 0.5, cy - 5.2 * s, mx + cap_w * 0.5, cy - 5.2 * s + cap_h],
                cap_w * 0.5,
                coral,
                0.92,
            );
            canvas.draw_line(
                mx,
                cy + 3.0 * s,
                mx,
                cy + 6.0 * s,
                (1.5 * s).max(1.2),
                coral,
                0.92,
            );
            canvas.draw_line(
                mx - 2.6 * s,
                cy + 6.0 * s,
                mx + 2.6 * s,
                cy + 6.0 * s,
                (1.5 * s).max(1.2),
                coral,
                0.92,
            );
            canvas.draw_line(
                mx - 5.5 * s,
                cy - 5.5 * s,
                mx + 5.5 * s,
                cy + 5.5 * s,
                (1.8 * s).max(1.4),
                coral,
                0.98,
            );
        }

        if self
            .rec_dcomp
            .as_ref()
            .is_some_and(|d| !d.matches_monitor(primary_hmon))
        {
            self.rec_dcomp = None;
        }
        if self.rec_dcomp.is_none() {
            self.rec_dcomp = self.share_or_new_dcomp(self.rec_hwnd, primary_hmon, w, h);
        }
        if let Some(ref mut dcomp) = self.rec_dcomp {
            canvas.to_bgra_bytes_alpha_into(&mut self.rec_scratch, false, 1.0);
            dcomp.present(w, h, &self.rec_scratch);
        }
        self.rec_canvas = Some(canvas);

        let (x, y, _) = compute_popup_origin(wa, w, h, s, state.position, 24.0, 44.0, true);
        let new_rect = (x, y, w, h);
        unsafe {
            if !self.rec_wda_active {
                let _ = SetWindowDisplayAffinity(
                    self.rec_hwnd,
                    WINDOW_DISPLAY_AFFINITY(WDA_EXCLUDEFROMCAPTURE_FLAG),
                );
                self.rec_wda_active = true;
            }
            if !prev_vis || self.rec_last_rect != Some(new_rect) {
                let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
                if !prev_vis {
                    flags |= SWP_SHOWWINDOW;
                }
                let _ = SetWindowPos(
                    self.rec_hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    w,
                    h,
                    flags,
                );
                self.rec_last_rect = Some(new_rect);
            }
        }
        if !prev_vis || prev_pos != state.position {
            if prev_vis && prev_pos != state.position {
                self.reflow_anchor(prev_pos);
            }
            self.reflow_anchor(state.position);
        }
    }

    fn update_record_countdown(&mut self) {
        let state = self
            .shared
            .rec_countdown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.countdown_remaining = state.remaining;

        if self.countdown_hwnd.0.is_null() {
            return;
        }
        if state.remaining == 0 {
            self.countdown_anim.phase = AnimPhase::Hidden;
            self.countdown_canvas = None;
            self.countdown_scratch.clear();
            self.countdown_scratch.shrink_to_fit();
            unsafe {
                let _ = ShowWindow(self.countdown_hwnd, SW_HIDE);
                if self.countdown_wda_active {
                    let _ = SetWindowDisplayAffinity(
                        self.countdown_hwnd,
                        WINDOW_DISPLAY_AFFINITY(WDA_NONE_FLAG),
                    );
                    self.countdown_wda_active = false;
                }
            }
            if let Some(ref dcomp) = self.countdown_dcomp {
                dcomp.trim();
            }
            self.sync_anim_timer();
            return;
        }

        let sys_dark = system_uses_dark_theme();
        let fs_quiet = alcor_core::qos::is_fullscreen_active();
        self.countdown_fs_quiet = fs_quiet;
        let (hmon, mon_rc, _, s) = monitor_info_for_target(&state.target_monitor);

        let w = (196.0 * s).round() as i32;
        let h = (196.0 * s).round() as i32;
        self.countdown_w = w;
        self.countdown_h = h;

        // Pure transparent floating HUD: no background card, no acrylic sheet, no 1px border.
        // Render digit & step bars in 100% solid opaque colors (zero blur halo, zero fade wash-out).
        strip_transparent_hud_frame(self.countdown_hwnd);

        let mut canvas = self.countdown_canvas.take().unwrap_or_else(Canvas::empty);
        canvas.reset(w, h);
        let ink = if sys_dark {
            rgb_hex(0xFFFFFF)
        } else {
            rgb_hex(0x16181F)
        };
        let unlit_bar = if sys_dark {
            rgb_hex(0x5A6070)
        } else {
            rgb_hex(0xB8BFC9)
        };

        let digit = state.remaining.clamp(1, 9).to_string();
        let font_sz = (116.0 * s).round() as i32;
        let text_w = self.painter.measure_text(&digit, font_sz, true) as f32;
        let cap_h = self.painter.cap_height(font_sz);
        let tx = ((w as f32 - text_w) * 0.5).max(0.0);
        let ty = h as f32 * 0.43 + cap_h * 0.46;

        canvas.draw_text(&self.painter, &digit, font_sz, true, [tx, ty], ink, 1.0);

        // Three crisp solid bottom step bars (3 -> 2 -> 1 crimson indicators, zero halo blur).
        let pill_w = 26.0 * s;
        let pill_h = 5.5 * s;
        let pill_gap = 9.0 * s;
        let total_w = pill_w * 3.0 + pill_gap * 2.0;
        let px0 = (w as f32 - total_w) * 0.5;
        let py = h as f32 - 26.0 * s - pill_h;
        let lit_count = usize::from(state.remaining.min(3));
        let rec_red = rgb_hex(0xFF4757);
        for i in 0..3 {
            let x0 = px0 + i as f32 * (pill_w + pill_gap);
            let lit = i < lit_count;
            canvas.fill_rounded_rect(
                [x0, py, x0 + pill_w, py + pill_h],
                pill_h * 0.5,
                if lit { rec_red } else { unlit_bar },
                1.0,
            );
        }

        #[cfg(test)]
        let (x, y) = if TEST_OFFSCREEN.load(Ordering::Relaxed) {
            (-10000, -10000)
        } else {
            (
                mon_rc.left + (mon_rc.right - mon_rc.left - w) / 2,
                mon_rc.top + (mon_rc.bottom - mon_rc.top - h) / 2,
            )
        };
        #[cfg(not(test))]
        let (x, y) = (
            mon_rc.left + (mon_rc.right - mon_rc.left - w) / 2,
            mon_rc.top + (mon_rc.bottom - mon_rc.top - h) / 2,
        );

        self.countdown_canvas = Some(canvas);
        self.countdown_anim = AnimState {
            phase: AnimPhase::Visible,
            started: Instant::now(),
            base_x: x,
            base_y: y,
            slide_px: 0,
            last_dy: 0,
        };

        if self
            .countdown_dcomp
            .as_ref()
            .is_some_and(|d| !d.matches_monitor(hmon))
        {
            self.countdown_dcomp = None;
        }
        if self.countdown_dcomp.is_none() {
            self.countdown_dcomp = self.share_or_new_dcomp(self.countdown_hwnd, hmon, w, h);
        }
        if let (Some(dcomp), Some(c)) = (&mut self.countdown_dcomp, &self.countdown_canvas) {
            c.to_bgra_bytes_alpha_into(&mut self.countdown_scratch, false, 1.0);
            dcomp.present(w, h, &self.countdown_scratch);
        }

        unsafe {
            if !self.countdown_wda_active {
                let _ = SetWindowDisplayAffinity(
                    self.countdown_hwnd,
                    WINDOW_DISPLAY_AFFINITY(WDA_EXCLUDEFROMCAPTURE_FLAG),
                );
                self.countdown_wda_active = true;
            }
            let already_vis = IsWindowVisible(self.countdown_hwnd).as_bool();
            let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            if !already_vis {
                flags |= SWP_SHOWWINDOW | SWP_FRAMECHANGED;
            }
            let _ = SetWindowPos(
                self.countdown_hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w,
                h,
                flags,
            );
            if !fs_quiet {
                let keep_ms = if alcor_core::qos::is_on_ac_power() {
                    250
                } else {
                    600
                };
                SetTimer(Some(self.lock_hwnd), TIMER_KEEP_TOPMOST, keep_ms, None);
            }
        }
        self.sync_anim_timer();
    }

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

        let mut canvas = self.lock_canvas.take().unwrap_or_else(Canvas::empty);
        canvas.reset(w, h);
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
        self.lock_pos = pos;
        let gap = (STACK_GAP_DIP * s).round() as i32;
        let rec_off = if self.rec_state.visible && self.rec_state.position == pos {
            if pos.is_bottom() {
                -(self.rec_h + gap)
            } else {
                self.rec_h + gap
            }
        } else {
            0
        };
        let (x, base_y, slide) = compute_popup_origin(wa, w, h, s, pos, 24.0, 44.0, false);
        let y = base_y + rec_off;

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

        if self
            .lock_dcomp
            .as_ref()
            .is_some_and(|d| !d.matches_monitor(primary_hmon))
        {
            self.lock_dcomp = None;
        }
        if self.lock_dcomp.is_none() && !self.lock_hwnd.0.is_null() {
            self.lock_dcomp = self.share_or_new_dcomp(self.lock_hwnd, primary_hmon, w, h);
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
            let keep_ms = if alcor_core::qos::is_on_ac_power() {
                250
            } else {
                600
            };
            SetTimer(Some(self.lock_hwnd), TIMER_KEEP_TOPMOST, keep_ms, None);
        }
        self.reflow_anchor(pos);
        self.sync_anim_timer();
    }

    fn drain_status_queue(&mut self) {
        let pending: Vec<StatusPayload> = {
            let mut q = self
                .shared
                .status_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            q.drain(..).collect()
        };
        for payload in pending {
            self.show_status(payload);
        }
    }

    fn pick_status_slot(&self, channel: &str) -> usize {
        // 1. Reuse existing slot with matching channel (in-place update, zero duplicate stacking!).
        if let Some(i) = self
            .slots
            .iter()
            .position(|sl| sl.active.as_ref().is_some_and(|p| p.channel == channel))
        {
            return i;
        }
        // 2. Pick any completely hidden slot.
        if let Some(i) = self.slots.iter().position(StatusSlot::is_hidden) {
            return i;
        }
        // 3. Pick any exiting slot.
        if let Some(i) = self
            .slots
            .iter()
            .position(|sl| matches!(sl.anim.phase, AnimPhase::Exiting))
        {
            return i;
        }
        // 4. Evict oldest non-button slot first (protecting interactive button toasts!).
        if let Some((i, _)) = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, sl)| !sl.active.as_ref().is_some_and(StatusPayload::has_buttons))
            .min_by_key(|(_, sl)| sl.seq)
        {
            return i;
        }
        // 5. All slots have buttons: evict the oldest.
        self.slots
            .iter()
            .enumerate()
            .min_by_key(|(_, sl)| sl.seq)
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn show_status(&mut self, payload: StatusPayload) {
        let idx = self.pick_status_slot(&payload.channel);
        if self.slots[idx].hwnd.0.is_null() {
            return;
        }
        let in_place = self.slots[idx].is_live()
            && self.slots[idx]
                .active
                .as_ref()
                .is_some_and(|p| p.channel == payload.channel);
        let prev_pos = self.slots[idx].active.as_ref().map(|p| p.position);
        let pos = payload.position;
        let fullscreen = alcor_core::qos::is_fullscreen_active();
        let interactive = payload.is_interactive(fullscreen);

        let style_changed = unsafe {
            let ex = GetWindowLongPtrW(self.slots[idx].hwnd, GWL_EXSTYLE);
            let pass_bits = (WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0) as isize;
            let wanted = if interactive {
                ex & !pass_bits
            } else {
                ex | pass_bits
            };
            if wanted != ex {
                SetWindowLongPtrW(self.slots[idx].hwnd, GWL_EXSTYLE, wanted);
                if !interactive {
                    let _ = SetLayeredWindowAttributes(
                        self.slots[idx].hwnd,
                        COLORREF(0),
                        255,
                        LWA_ALPHA,
                    );
                }
                true
            } else {
                false
            }
        };

        let dur = payload.duration_ms;
        if !in_place {
            self.seq_counter = self.seq_counter.wrapping_add(1);
            self.slots[idx].seq = self.seq_counter;
        }
        self.slots[idx].active = Some(payload);
        self.slots[idx].hover_btn = None;
        self.slots[idx].down_btn = None;
        set_slot_interactive(idx, self.slots[idx].hwnd, interactive);
        self.build_status_canvas(idx, !in_place, style_changed);

        unsafe {
            let timer_id = TIMER_HIDE_STATUS_BASE + idx;
            let _ = KillTimer(Some(self.lock_hwnd), timer_id);
            if dur > 0 {
                SetTimer(Some(self.lock_hwnd), timer_id, dur, None);
            }
        }
        if let Some(old_p) = prev_pos
            && old_p != pos
        {
            self.reflow_anchor(old_p);
        }
        self.reflow_anchor(pos);
    }

    fn build_status_canvas(&mut self, idx: usize, animate_enter: bool, style_changed: bool) {
        let Some(payload) = self.slots[idx].active.clone() else {
            return;
        };
        let dark = self.shared.dark_mode.load(Ordering::Acquire);
        let (primary_hmon, wa, s) = primary_monitor_info();
        let fullscreen = alcor_core::qos::is_fullscreen_active();
        let fs_quiet = fullscreen && !payload.has_buttons();
        self.slots[idx].fullscreen_quiet = fs_quiet;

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

        self.slots[idx].w = w;
        self.slots[idx].h = h;
        let next_style = (dark, !fs_quiet);
        if self.slots[idx].styled_key != Some(next_style) {
            self.slots[idx].styled_key = Some(next_style);
            apply_win11_acrylic_popup(self.slots[idx].hwnd, dark, !fs_quiet);
        }

        let mut canvas = self.slots[idx].canvas.take().unwrap_or_else(Canvas::empty);
        canvas.reset(w, h);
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
            StatusTone::Warn => rgb_hex(0xF5A623),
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

        self.slots[idx].btn_rects.clear();
        if !payload.actions.is_empty() {
            let mut bx = w as f32 - 12.0 * s - btns_total_w + 8.0 * s;
            let btn_h = 28.0 * s;
            let by = (h as f32 - btn_h) * 0.5;
            for (bidx, (act, bw)) in payload.actions.iter().zip(btn_widths.iter()).enumerate() {
                let r = [bx, by, bx + *bw, by + btn_h];
                self.slots[idx].btn_rects.push(r);
                let hovered = self.slots[idx].hover_btn == Some(bidx);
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

        self.slots[idx].canvas = Some(canvas);

        let stack_dy = self.compute_stack_offset(payload.position, idx, s);
        let (x, base_y, slide) =
            compute_popup_origin(wa, w, h, s, payload.position, 24.0, 44.0, fs_quiet);
        let y = base_y + stack_dy;

        if animate_enter {
            self.slots[idx].anim = AnimState {
                phase: AnimPhase::Entering,
                started: Instant::now(),
                base_x: x,
                base_y: y,
                slide_px: slide,
                last_dy: slide,
            };
        } else {
            self.slots[idx].anim.base_x = x;
            self.slots[idx].anim.base_y = y;
            self.slots[idx].anim.phase = AnimPhase::Visible;
        }

        if self.slots[idx]
            .dcomp
            .as_ref()
            .is_some_and(|d| !d.matches_monitor(primary_hmon))
        {
            self.slots[idx].dcomp = None;
        }
        if self.slots[idx].dcomp.is_none() && !self.slots[idx].hwnd.0.is_null() {
            let hwnd = self.slots[idx].hwnd;
            self.slots[idx].dcomp = self.share_or_new_dcomp(hwnd, primary_hmon, w, h);
        }
        let sl = &mut self.slots[idx];
        if let (Some(dcomp), Some(c)) = (&mut sl.dcomp, &sl.canvas) {
            let alpha = if animate_enter { 0.15 } else { 1.0 };
            c.to_bgra_bytes_alpha_into(&mut sl.scratch, false, alpha);
            dcomp.present(w, h, &sl.scratch);
        }

        let mut swp_flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER;
        if style_changed {
            swp_flags |= SWP_FRAMECHANGED;
        }
        if animate_enter {
            unsafe {
                let _ = SetWindowPos(
                    sl.hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y + slide,
                    w,
                    h,
                    swp_flags,
                );
                if !fs_quiet {
                    let keep_ms = if alcor_core::qos::is_on_ac_power() {
                        250
                    } else {
                        600
                    };
                    SetTimer(Some(self.lock_hwnd), TIMER_KEEP_TOPMOST, keep_ms, None);
                }
            }
            self.sync_anim_timer();
        } else {
            unsafe {
                let _ = SetWindowPos(
                    sl.hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    w,
                    h,
                    swp_flags,
                );
            }
        }
    }

    fn sync_anim_timer(&mut self) {
        if self.anim_timer.is_invalid() {
            return;
        }
        let need = matches!(
            self.lock_anim.phase,
            AnimPhase::Entering | AnimPhase::Exiting
        ) || matches!(
            self.countdown_anim.phase,
            AnimPhase::Entering | AnimPhase::Exiting
        ) || self.slots.iter().any(|sl| {
            matches!(sl.anim.phase, AnimPhase::Entering | AnimPhase::Exiting)
        });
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
        let all_hidden = matches!(self.lock_anim.phase, AnimPhase::Hidden)
            && matches!(self.countdown_anim.phase, AnimPhase::Hidden)
            && self.slots.iter().all(StatusSlot::is_hidden);
        let any_topmost_visible = !matches!(self.lock_anim.phase, AnimPhase::Hidden)
            || (!matches!(self.countdown_anim.phase, AnimPhase::Hidden)
                && !self.countdown_fs_quiet)
            || self
                .slots
                .iter()
                .any(|sl| !sl.is_hidden() && !sl.fullscreen_quiet);
        if !any_topmost_visible
            || !alcor_core::qos::is_display_on()
            || alcor_core::qos::is_session_locked()
        {
            unsafe {
                let _ = KillTimer(Some(self.lock_hwnd), TIMER_KEEP_TOPMOST);
            }
        }
        if all_hidden {
            if !self.rec_state.visible {
                if let Some(ref dcomp) = self.lock_dcomp {
                    dcomp.trim();
                } else if let Some(ref dcomp) = self.slots[0].dcomp {
                    dcomp.trim();
                }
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
            self.countdown_anim.phase,
            AnimPhase::Entering | AnimPhase::Exiting
        ) {
            self.tick_countdown_anim();
        }
        for idx in 0..STATUS_SLOT_COUNT {
            if matches!(
                self.slots[idx].anim.phase,
                AnimPhase::Entering | AnimPhase::Exiting
            ) {
                self.tick_status_anim(idx);
            }
        }
        self.sync_anim_timer();
    }

    fn tick_countdown_anim(&mut self) {
        if matches!(self.countdown_anim.phase, AnimPhase::Entering) {
            let t = (self.countdown_anim.started.elapsed().as_secs_f32() * 1000.0) / ENTER_MS;
            let e = ease_out_cubic(t);
            let dy = ((1.0 - e) * self.countdown_anim.slide_px as f32).round() as i32;
            let alpha = (0.18 + 0.82 * e).clamp(0.0, 1.0);
            if let (Some(dcomp), Some(c)) = (&mut self.countdown_dcomp, &self.countdown_canvas) {
                c.to_bgra_bytes_alpha_into(&mut self.countdown_scratch, false, alpha);
                dcomp.present(self.countdown_w, self.countdown_h, &self.countdown_scratch);
            }
            if dy != self.countdown_anim.last_dy {
                self.countdown_anim.last_dy = dy;
                unsafe {
                    let _ = SetWindowPos(
                        self.countdown_hwnd,
                        None,
                        self.countdown_anim.base_x,
                        self.countdown_anim.base_y + dy,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            if t >= 1.0 {
                self.countdown_anim.phase = AnimPhase::Visible;
            }
        }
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
                    self.reflow_anchor(self.lock_pos);
                }
            }
            _ => {}
        }
    }

    fn tick_status_anim(&mut self, idx: usize) {
        let mut finished_pos: Option<PopupPosition> = None;
        {
            let sl = &mut self.slots[idx];
            match sl.anim.phase {
                AnimPhase::Entering => {
                    let t = (sl.anim.started.elapsed().as_secs_f32() * 1000.0) / ENTER_MS;
                    let e = ease_out_cubic(t);
                    let dy = ((1.0 - e) * sl.anim.slide_px as f32).round() as i32;
                    if let (Some(dcomp), Some(c)) = (&mut sl.dcomp, &sl.canvas) {
                        c.to_bgra_bytes_alpha_into(&mut sl.scratch, false, e);
                        dcomp.present(sl.w, sl.h, &sl.scratch);
                    }
                    if dy != sl.anim.last_dy {
                        sl.anim.last_dy = dy;
                        unsafe {
                            let _ = SetWindowPos(
                                sl.hwnd,
                                None,
                                sl.anim.base_x,
                                sl.anim.base_y + dy,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                    }
                    if t >= 1.0 {
                        sl.anim.phase = AnimPhase::Visible;
                    }
                }
                AnimPhase::Exiting => {
                    let t = (sl.anim.started.elapsed().as_secs_f32() * 1000.0) / EXIT_MS;
                    let e = ease_in_cubic(t);
                    let dy = (e * sl.anim.slide_px as f32).round() as i32;
                    let alpha = (1.0 - e).clamp(0.0, 1.0);
                    if let (Some(dcomp), Some(c)) = (&mut sl.dcomp, &sl.canvas) {
                        c.to_bgra_bytes_alpha_into(&mut sl.scratch, false, alpha);
                        dcomp.present(sl.w, sl.h, &sl.scratch);
                    }
                    if dy != sl.anim.last_dy {
                        sl.anim.last_dy = dy;
                        unsafe {
                            let _ = SetWindowPos(
                                sl.hwnd,
                                None,
                                sl.anim.base_x,
                                sl.anim.base_y + dy,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                    }
                    if t >= 1.0 {
                        finished_pos = sl.active.as_ref().map(|p| p.position);
                        sl.anim.phase = AnimPhase::Hidden;
                        sl.active = None;
                        sl.canvas = None;
                        sl.scratch.clear();
                        sl.scratch.shrink_to_fit();
                        sl.btn_rects.clear();
                        sl.hover_btn = None;
                        unsafe {
                            let _ = ShowWindow(sl.hwnd, SW_HIDE);
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(pos) = finished_pos {
            self.reflow_anchor(pos);
        }
    }

    fn begin_hide_slot(&mut self, idx: usize) {
        if matches!(
            self.slots[idx].anim.phase,
            AnimPhase::Hidden | AnimPhase::Exiting
        ) {
            return;
        }
        let pos = self.slots[idx].active.as_ref().map(|p| p.position);
        self.slots[idx].hover_btn = None;
        self.slots[idx].down_btn = None;
        self.slots[idx].tracking_leave = false;
        set_slot_interactive(idx, self.slots[idx].hwnd, false);
        self.slots[idx].anim.phase = AnimPhase::Exiting;
        self.slots[idx].anim.started = Instant::now();
        unsafe {
            let _ = KillTimer(Some(self.lock_hwnd), TIMER_HIDE_STATUS_BASE + idx);
        }
        if let Some(pos) = pos {
            self.reflow_anchor(pos);
        }
        self.sync_anim_timer();
    }

    fn slot_index_for_hwnd(&self, hwnd: HWND) -> Option<usize> {
        self.slots.iter().position(|sl| sl.hwnd == hwnd)
    }
}

unsafe extern "system" fn popups_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Handle stateless paint/erase messages before touching `POPUPS_PTR` so synchronous
    // `SetWindowPos`/`ShowWindow` calls inside `with_popups` never alias `&mut PopupsCtx`.
    // Crucially, `BeginPaint`/`EndPaint` (unlike bare `ValidateRect`) clears the update region
    // on hidden `WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED` windows, preventing infinite `WM_PAINT`
    // spin loops that would starve `WM_TIMER` and `MsgWaitForMultipleObjectsEx`.
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => {
            return LRESULT(if is_hwnd_slot_interactive(hwnd) {
                MA_NOACTIVATE as isize
            } else {
                MA_NOACTIVATEANDEAT as isize
            });
        }
        WM_POINTERACTIVATE => return LRESULT(PA_NOACTIVATE as isize),
        WM_NCHITTEST => {
            return LRESULT(if is_hwnd_slot_interactive(hwnd) {
                HTCLIENT as isize
            } else {
                HTTRANSPARENT as isize
            });
        }
        WM_SETCURSOR => {
            if !is_hwnd_slot_interactive(hwnd) {
                return LRESULT(0);
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        WM_POINTERCAPTURECHANGED => {
            let pid = (wparam.0 & 0xFFFF) as u32;
            POPUP_TOUCH_PID.with(|cell| {
                if cell.get().is_some_and(|(_, p)| p == pid) {
                    cell.set(None);
                }
            });
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        WM_MOUSEMOVE
        | WM_LBUTTONDOWN
        | WM_LBUTTONUP
        | windows::Win32::UI::Controls::WM_MOUSELEAVE
        | WM_POINTERDOWN
        | WM_POINTERUP
        | MSG_SHOW_LOCK
        | MSG_SHOW_STATUS
        | MSG_HIDE_STATUS
        | MSG_UPDATE_REC_IND
        | MSG_UPDATE_REC_COUNTDOWN
        | MSG_CLOSE_POPUPS
        | WM_TIMER => {}
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }

    let handled = with_popups(|ctx| -> Option<LRESULT> {
        match msg {
            WM_POINTERDOWN => {
                let pid = (wparam.0 & 0xFFFF) as u32;
                let mut kind =
                    windows::Win32::UI::WindowsAndMessaging::POINTER_INPUT_TYPE::default();
                if unsafe {
                    windows::Win32::UI::Input::Pointer::GetPointerType(pid, &mut kind)
                }
                .is_ok()
                    && kind == PT_TOUCH
                {
                    POPUP_TOUCH_PID.with(|cell| {
                        if cell.get().is_none() {
                            cell.set(Some((hwnd.0 as isize, pid)));
                        }
                    });
                    return Some(LRESULT(0));
                }
                None
            }
            WM_POINTERUP => {
                let pid = (wparam.0 & 0xFFFF) as u32;
                let cancelled = ((wparam.0 >> 16) & 0x8000) != 0;
                let matched = POPUP_TOUCH_PID.with(|cell| {
                    if cell.get() == Some((hwnd.0 as isize, pid)) {
                        cell.set(None);
                        true
                    } else {
                        false
                    }
                });
                let mut kind =
                    windows::Win32::UI::WindowsAndMessaging::POINTER_INPUT_TYPE::default();
                if unsafe {
                    windows::Win32::UI::Input::Pointer::GetPointerType(pid, &mut kind)
                }
                .is_ok()
                    && kind == PT_TOUCH
                {
                    if !matched || cancelled {
                        return Some(LRESULT(0));
                    }
                    if let Some(idx) = ctx.slot_index_for_hwnd(hwnd) {
                        if !ctx.slots[idx].is_live() {
                            return Some(LRESULT(0));
                        }
                        let fullscreen = alcor_core::qos::is_fullscreen_active();
                        let interactive = ctx.slots[idx]
                            .active
                            .as_ref()
                            .is_some_and(|p| p.is_interactive(fullscreen));
                        if !interactive {
                            return Some(LRESULT(0));
                        }
                        let mut pt = POINT {
                            x: (lparam.0 & 0xFFFF) as i16 as i32,
                            y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                        };
                        let _ = unsafe {
                            windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt)
                        };
                        let x = pt.x as f32;
                        let y = pt.y as f32;
                        let hit = ctx.slots[idx]
                            .btn_rects
                            .iter()
                            .position(|[l, t, r, b]| x >= *l && x <= *r && y >= *t && y <= *b);
                        if let Some(bidx) = hit {
                            if let Some(cb) = ctx.slots[idx]
                                .active
                                .as_ref()
                                .and_then(|p| p.actions.get(bidx))
                                .map(|a| a.on_click.clone())
                            {
                                ctx.begin_hide_slot(idx);
                                std::thread::spawn(move || cb());
                            }
                        } else if let Some(cb) = ctx.slots[idx]
                            .active
                            .as_ref()
                            .and_then(|p| p.on_body_click.clone())
                        {
                            ctx.begin_hide_slot(idx);
                            std::thread::spawn(move || cb());
                        }
                        return Some(LRESULT(0));
                    }
                }
                None
            }
            WM_MOUSEMOVE => {
                if let Some(idx) = ctx.slot_index_for_hwnd(hwnd) {
                    if !ctx.slots[idx].is_live() {
                        return Some(LRESULT(0));
                    }
                    if !ctx.slots[idx].tracking_leave {
                        let mut tme = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<
                                windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT,
                            >() as u32,
                            dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        if unsafe {
                            windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut tme)
                        }
                        .is_ok()
                        {
                            ctx.slots[idx].tracking_leave = true;
                        }
                    }
                    let x = (lparam.0 & 0xFFFF) as i16 as f32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let hit = ctx.slots[idx]
                        .btn_rects
                        .iter()
                        .position(|[l, t, r, b]| x >= *l && x <= *r && y >= *t && y <= *b);
                    if hit != ctx.slots[idx].hover_btn {
                        ctx.slots[idx].hover_btn = hit;
                        if matches!(ctx.slots[idx].anim.phase, AnimPhase::Visible) {
                            ctx.build_status_canvas(idx, false, false);
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            windows::Win32::UI::Controls::WM_MOUSELEAVE => {
                if let Some(idx) = ctx.slot_index_for_hwnd(hwnd) {
                    ctx.slots[idx].tracking_leave = false;
                    ctx.slots[idx].down_btn = None;
                    if ctx.slots[idx].hover_btn.take().is_some()
                        && matches!(ctx.slots[idx].anim.phase, AnimPhase::Visible)
                    {
                        ctx.build_status_canvas(idx, false, false);
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_LBUTTONDOWN => {
                if let Some(idx) = ctx.slot_index_for_hwnd(hwnd) {
                    if !ctx.slots[idx].is_live() {
                        return Some(LRESULT(0));
                    }
                    let x = (lparam.0 & 0xFFFF) as i16 as f32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let hit = ctx.slots[idx]
                        .btn_rects
                        .iter()
                        .position(|[l, t, r, b]| x >= *l && x <= *r && y >= *t && y <= *b);
                    ctx.slots[idx].down_btn = Some(hit);
                    return Some(LRESULT(0));
                }
                None
            }
            WM_LBUTTONUP => {
                if let Some(idx) = ctx.slot_index_for_hwnd(hwnd) {
                    let Some(down_hit) = ctx.slots[idx].down_btn.take() else {
                        return Some(LRESULT(0));
                    };
                    if !ctx.slots[idx].is_live() {
                        return Some(LRESULT(0));
                    }
                    let x = (lparam.0 & 0xFFFF) as i16 as f32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let hit = ctx.slots[idx]
                        .btn_rects
                        .iter()
                        .position(|[l, t, r, b]| x >= *l && x <= *r && y >= *t && y <= *b);
                    if hit != down_hit {
                        return Some(LRESULT(0));
                    }
                    if let Some(bidx) = hit {
                        if let Some(cb) = ctx.slots[idx]
                            .active
                            .as_ref()
                            .and_then(|p| p.actions.get(bidx))
                            .map(|a| a.on_click.clone())
                        {
                            ctx.begin_hide_slot(idx);
                            std::thread::spawn(move || cb());
                        }
                    } else if let Some(cb) = ctx.slots[idx]
                        .active
                        .as_ref()
                        .and_then(|p| p.on_body_click.clone())
                    {
                        ctx.begin_hide_slot(idx);
                        std::thread::spawn(move || cb());
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            MSG_SHOW_LOCK => {
                let ev = ctx
                    .shared
                    .lock_payload
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                if let Some(ev) = ev {
                    ctx.show_lock(ev);
                }
                Some(LRESULT(0))
            }
            MSG_SHOW_STATUS => {
                ctx.drain_status_queue();
                Some(LRESULT(0))
            }
            MSG_HIDE_STATUS => {
                if wparam.0 == 1 {
                    let channels: Vec<String> = ctx
                        .shared
                        .dismiss_channels
                        .lock()
                        .map(|mut v| std::mem::take(&mut *v))
                        .unwrap_or_default();
                    for ch in channels {
                        for idx in 0..STATUS_SLOT_COUNT {
                            if ctx.slots[idx]
                                .active
                                .as_ref()
                                .is_some_and(|p| p.channel == ch)
                            {
                                ctx.begin_hide_slot(idx);
                            }
                        }
                    }
                } else {
                    for idx in 0..STATUS_SLOT_COUNT {
                        ctx.begin_hide_slot(idx);
                    }
                }
                Some(LRESULT(0))
            }
            MSG_UPDATE_REC_IND => {
                ctx.update_record_indicator();
                Some(LRESULT(0))
            }
            MSG_UPDATE_REC_COUNTDOWN => {
                ctx.update_record_countdown();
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
                    id if (TIMER_HIDE_STATUS_BASE..TIMER_HIDE_STATUS_BASE + STATUS_SLOT_COUNT)
                        .contains(&id) =>
                    {
                        ctx.begin_hide_slot(id - TIMER_HIDE_STATUS_BASE);
                    }
                    TIMER_KEEP_TOPMOST => unsafe {
                        let lock_hidden = matches!(ctx.lock_anim.phase, AnimPhase::Hidden);
                        let countdown_hidden =
                            matches!(ctx.countdown_anim.phase, AnimPhase::Hidden)
                                || ctx.countdown_fs_quiet;
                        let any_slot_topmost = ctx
                            .slots
                            .iter()
                            .any(|sl| !sl.is_hidden() && !sl.fullscreen_quiet);
                        if (lock_hidden && countdown_hidden && !any_slot_topmost)
                            || !alcor_core::qos::is_display_on()
                            || alcor_core::qos::is_session_locked()
                        {
                            let _ = KillTimer(Some(ctx.lock_hwnd), TIMER_KEEP_TOPMOST);
                        } else {
                            if !lock_hidden {
                                reassert_topmost_if_obscured(ctx.lock_hwnd);
                            }
                            if !countdown_hidden {
                                reassert_topmost_if_obscured(ctx.countdown_hwnd);
                            }
                            for sl in &ctx.slots {
                                if !sl.is_hidden() && !sl.fullscreen_quiet {
                                    reassert_topmost_if_obscured(sl.hwnd);
                                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popups_auto_hide_cleanly_with_zero_idle_spin() {
        TEST_OFFSCREEN.store(true, Ordering::SeqCst);
        TEST_LOOP_WAKES.store(0, Ordering::SeqCst);
        let handle = AlcorPopupsHandle::spawn(500, PopupPosition::TopCenter, true, false);
        let t0 = Instant::now();
        while handle.hwnd.load(Ordering::Acquire) == 0 && t0.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let lock_hwnd_raw = handle.hwnd.load(Ordering::Acquire);
        assert_ne!(lock_hwnd_raw, 0, "popup thread failed to initialize");

        // Trigger 3 stacked toasts (non-interactive + interactive + slot eviction),
        // lock-key flyout, and 3-2-1 countdown.
        handle.show_channel_status(
            "replay_state",
            "Instant Replay off",
            StatusTone::Error,
            500,
            PopupPosition::TopCenter,
            None,
        );
        handle.show_channel_status(
            "desktop_state",
            "Desktop Monitor off",
            StatusTone::Error,
            500,
            PopupPosition::TopCenter,
            None,
        );
        handle.show_channel_status(
            "rec_save",
            "Saved recording: test.mp4",
            StatusTone::Success,
            500,
            PopupPosition::TopCenter,
            Some(Arc::new(|| {})),
        );
        handle.show_lock_key(LockKeyEvent {
            key: LockKeyKind::CapsLock,
            is_on: true,
        });
        handle.update_record_countdown(3, "primary".into());
        std::thread::sleep(std::time::Duration::from_millis(120));
        handle.update_record_countdown(0, String::new());
        handle.show_channel_status(
            "general",
            "Exported config",
            StatusTone::Success,
            500,
            PopupPosition::TopCenter,
            None,
        );

        // Wait for all 500ms timers + 140ms exit animations to complete.
        std::thread::sleep(std::time::Duration::from_millis(1200));

        // Verify ALL windows created by our process's AlcorDCompPopupClass are hidden
        // and leave zero idle loop wakes over the next 400ms (proving zero WM_PAINT spin).
        let wakes_before = TEST_LOOP_WAKES.load(Ordering::Acquire);
        std::thread::sleep(std::time::Duration::from_millis(400));
        let wakes_after = TEST_LOOP_WAKES.load(Ordering::Acquire);
        let idle_wakes = wakes_after.saturating_sub(wakes_before);

        // Enumerate only our own process's popup windows so an already-running app cannot interfere.
        let my_pid = std::process::id();
        let mut visible_own_popups = 0u32;
        unsafe {
            let mut cur = windows::Win32::UI::WindowsAndMessaging::GetTopWindow(None).ok();
            while let Some(h) = cur {
                if h.0.is_null() {
                    break;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                if pid == my_pid && IsWindowVisible(h).as_bool() {
                    let mut cls = [0u16; 64];
                    let n = GetClassNameW(h, &mut cls) as usize;
                    if super::super::desk::utf16_eq_ascii(&cls[..n], b"AlcorDCompPopupClass") {
                        visible_own_popups += 1;
                    }
                }
                cur = GetWindow(h, windows::Win32::UI::WindowsAndMessaging::GW_HWNDNEXT).ok();
            }
        }

        handle.close();
        std::thread::sleep(std::time::Duration::from_millis(100));
        TEST_OFFSCREEN.store(false, Ordering::SeqCst);

        assert_eq!(
            visible_own_popups, 0,
            "all popups must auto-hide after duration + exit animation"
        );
        assert!(
            idle_wakes <= 4,
            "popup thread spun while idle: {idle_wakes} wakes in 400ms"
        );
    }
}
