//! FluentFlyout-faithful Taskbar Media Player Widget & Above-Taskbar Acrylic Media Flyout.
//!
//! Architecture & visual parity with user's customized FluentFlyout + Alcor spec §4.2:
//! - Runs on its own EcoQoS UI thread (`alcor-media-ui`) so explorer.exe / GPUI never block each other.
//! - Embeds into `Shell_TrayWnd` (`WS_CHILD | WS_CLIPSIBLINGS`, `WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY`),
//!   anchored cleanly to the left of `TrayNotifyWnd` with 12 DIP safety margin from both the tray and
//!   centered Win11 taskbar buttons.
//! - Uses `SetWinEventHook` strictly locked to `explorer.exe`'s PID + 250ms debounce + a single batched
//!   `IUIAutomationCacheRequest` call to avoid cross-process COM storming, with 5-level progressive shrink.
//! - Idle / blocked state: renders an iOS-style rounded blank placeholder (NO musical note icon) +
//!   `"未在播放"` + disabled control buttons (or hides entirely when `hide_when_idle` is enabled).
//! - 3-second marquee scroll on hover or track change with 12 DIP feathered edge masks, then stops cleanly.
//! - Hover >= 400ms opens the above-taskbar FluentFlyout media card (`MainWindow.xaml` layout: 78x78 cover,
//!   ambient album glow, title/artist/player badge, accented Play/Pause + Prev/Next/Repeat/Shuffle, and
//!   interactive seekbar whose 500ms timer runs ONLY while the flyout is open).
//! - Clicking the widget body immediately closes the flyout and activates the player (or opens Alcor
//!   settings when idle/blocked).

use super::alcor_render::{
    Canvas, DCompSurface, LayeredSurface, Rgb, apply_win11_acrylic_popup, average_artwork_rgb,
    rgb_hex, system_accent_rgb,
};
use super::taskbar_draw::Painter;
use alcor_media::smtc::{MediaCommand, MediaState, RepeatMode, SmtcController};
use alcor_app::settings::AlcorMediaSettings;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW, INFINITE,
    SetWaitableTimer,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
    ReleaseCapture, SendInput, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, EVENT_OBJECT_CREATE, EVENT_OBJECT_LOCATIONCHANGE,
    FindWindowExW, FindWindowW, GA_ROOT, GW_CHILD, GWL_EXSTYLE, GWL_STYLE, GWLP_USERDATA,
    GetAncestor, GetCursorPos, GetMessageW, GetParent, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HWND_TOP, HWND_TOPMOST, IDC_ARROW, IsWindow, KillTimer, LoadCursorW,
    MA_NOACTIVATE, MSG, MSGFLT_ALLOW, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    OBJID_WINDOW, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage, QS_ALLINPUT,
    RegisterClassW, RegisterWindowMessageW, SW_HIDE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetParent, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, WINEVENT_OUTOFCONTEXT, WM_APP, WM_CAPTURECHANGED, WM_CONTEXTMENU,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_PAINT, WM_QUIT, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const MSG_REFRESH_STATE: u32 = WM_APP + 201;
const MSG_UPDATE_CONFIG: u32 = WM_APP + 202;
const MSG_CLOSE_WIDGET: u32 = WM_APP + 203;
const MSG_RELAYOUT_DEBOUNCED: u32 = WM_APP + 204;
const MSG_TASKBAR_CREATED: u32 = WM_APP + 205;
const MSG_WIDGET_DESTROYED: u32 = WM_APP + 206;
const MSG_FLYOUT_STATE_CHANGED: u32 = WM_APP + 207;
const MSG_FLYOUT_SCHEDULE_LEAVE: u32 = WM_APP + 208;
const MSG_FLYOUT_CANCEL_LEAVE: u32 = WM_APP + 209;

const MSG_FLYOUT_OPEN: u32 = WM_APP + 211;
const MSG_FLYOUT_HIDE: u32 = WM_APP + 212;
const MSG_FLYOUT_REFRESH: u32 = WM_APP + 213;
const MSG_FLYOUT_CLOSE: u32 = WM_APP + 214;

const TIMER_HOVER_OPEN: usize = 1;
const TIMER_LEAVE_CLOSE: usize = 2;
const TIMER_MARQUEE: usize = 3;
const TIMER_SEEKBAR: usize = 4;
const TIMER_UIA_DEBOUNCE: usize = 5;
const TIMER_RESTORE_RCLICK: usize = 6;
const TIMER_BOOT_ATTACH: usize = 7;

const FLYOUT_ANIM_TICK_AC_MS: i32 = 8; // 125 Hz silky animation on AC
const FLYOUT_ANIM_TICK_DC_MS: i32 = 16; // 60 Hz power-saving animation on battery
const FLYOUT_ENTER_MS: f32 = 160.0;
const FLYOUT_EXIT_MS: f32 = 140.0;

const HOVER_OPEN_MS: u32 = 400;
const LEAVE_CLOSE_MS: u32 = 250;
const UIA_DEBOUNCE_MS: u32 = 250;
const MARQUEE_TICK_AC_MS: u32 = 16; // 60 FPS smooth scrolling on AC
const MARQUEE_TICK_DC_MS: u32 = 33; // 30 FPS low-power scrolling on battery
const SEEKBAR_TICK_MS: u32 = 500;
const BOOT_ATTACH_FAST_MS: u32 = 150;
const BOOT_SETTLE_MS: u32 = 250;
const BOOT_SETTLE_WINDOW: Duration = Duration::from_millis(4500);

const WIDGET_CLASS: PCWSTR = w!("AlcorMediaTaskbarWidget");
const CONTROL_CLASS: PCWSTR = w!("AlcorMediaControlWindow");
const FLYOUT_CLASS: PCWSTR = w!("AlcorMediaFlyoutPopup");

static CONTROL_HWND_GLOBAL: AtomicIsize = AtomicIsize::new(0);
static TRAY_HWND_GLOBAL: AtomicIsize = AtomicIsize::new(0);
static WIDGET_HWND_GLOBAL: AtomicIsize = AtomicIsize::new(0);
static MEDIA_OCCUPIED_SPAN: Mutex<Option<(isize, [i32; 4])>> = Mutex::new(None);

/// Returns the screen rect `[left, top, right, bottom]` currently occupied by the media
/// taskbar widget on `host` (`Shell_TrayWnd`), or `None` when hidden/not attached there.
pub(super) fn occupied_rect_on(host: HWND) -> Option<[i32; 4]> {
    let raw = host.0 as isize;
    if raw == 0 {
        return None;
    }
    let guard = MEDIA_OCCUPIED_SPAN
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.and_then(|(tray, rect)| (tray == raw).then_some(rect))
}

fn set_occupied_rect(host: HWND, rect: Option<RECT>) {
    let mut guard = MEDIA_OCCUPIED_SPAN
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = rect.map(|r| (host.0 as isize, [r.left, r.top, r.right, r.bottom]));
}

fn is_taskbar_centered() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut val: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let res = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
            w!("TaskbarAl"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut val as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if res.is_ok() { val != 0 } else { true }
}

/// Returns `true` when `widget` is already in front of every visible non-Alcor sibling
/// inside `tray` (e.g. Explorer's `DesktopWindowContentBridge`), so Alcor's Media Widget
/// and Taskbar Monitor never ping-pong `SetWindowPos(HWND_TOP)` against each other.
unsafe fn is_above_shell_siblings(tray: HWND, widget: HWND) -> bool {
    let mut cur = unsafe { GetWindow(tray, GW_CHILD) }.ok();
    let mut steps = 0usize;
    while let Some(child) = cur {
        if child == widget {
            return true;
        }
        if child.0.is_null() || steps >= 32 {
            break;
        }
        steps += 1;
        if unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(child).as_bool() } {
            let mut cls = [0u16; 64];
            let n =
                unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(child, &mut cls) }
                    as usize;
            let name = String::from_utf16_lossy(&cls[..n]);
            if !matches!(
                name.as_str(),
                "AlcorTaskbarMonitor" | "AlcorMediaTaskbarWidget"
            ) {
                return false;
            }
        }
        cur =
            unsafe { GetWindow(child, windows::Win32::UI::WindowsAndMessaging::GW_HWNDNEXT) }.ok();
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WidgetHit {
    None,
    Body,
    Prev,
    PlayPause,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlyoutHit {
    None,
    Body,
    Prev,
    PlayPause,
    Next,
    Repeat,
    Shuffle,
    Seekbar,
}

#[derive(Clone, Default)]
struct WidgetHitRects {
    prev: Option<[f32; 4]>,
    play_pause: Option<[f32; 4]>,
    next: Option<[f32; 4]>,
}

#[derive(Clone, Default)]
struct FlyoutHitRects {
    prev: Option<[f32; 4]>,
    play_pause: Option<[f32; 4]>,
    next: Option<[f32; 4]>,
    repeat: Option<[f32; 4]>,
    shuffle: Option<[f32; 4]>,
    seekbar: Option<[f32; 4]>,
    seekbar_track: Option<[f32; 2]>,
}

struct SharedState {
    config: Mutex<AlcorMediaSettings>,
    light_taskbar: AtomicBool,
}

pub struct MediaWidgetHandle {
    shared: Arc<SharedState>,
    hwnd: Arc<AtomicIsize>,
}

impl MediaWidgetHandle {
    pub fn spawn(
        smtc: Arc<SmtcController>,
        initial_cfg: AlcorMediaSettings,
        light_taskbar: bool,
        on_open_settings: Arc<dyn Fn() + Send + Sync>,
        on_open_panel: Arc<dyn Fn(crate::tray_anchor::Anchor) + Send + Sync>,
    ) -> Self {
        let shared = Arc::new(SharedState {
            config: Mutex::new(initial_cfg),
            light_taskbar: AtomicBool::new(light_taskbar),
        });
        let hwnd_atomic = Arc::new(AtomicIsize::new(0));

        let shared_t = shared.clone();
        let hwnd_t = hwnd_atomic.clone();
        std::thread::Builder::new()
            .name("alcor-media-ui".into())
            .spawn(move || {
                run_media_ui_thread(smtc, shared_t, hwnd_t, on_open_settings, on_open_panel);
            })
            .ok();

        Self {
            shared,
            hwnd: hwnd_atomic,
        }
    }

    pub fn notify_media_changed(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_REFRESH_STATE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn update_config(&self, cfg: AlcorMediaSettings, light_taskbar: bool) {
        *self.shared.config.lock().unwrap_or_else(|e| e.into_inner()) = cfg;
        self.shared
            .light_taskbar
            .store(light_taskbar, Ordering::Release);
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_UPDATE_CONFIG,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn notify_taskbar_created(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_TASKBAR_CREATED,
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
                    MSG_CLOSE_WIDGET,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

struct FlyoutInputs {
    media: MediaState,
    cfg: AlcorMediaSettings,
    light_taskbar: bool,
    widget_screen_rect: RECT,
    tray_hwnd_raw: isize,
    dpi_scale: f32,
}

struct FlyoutBridge {
    flyout_hwnd: AtomicIsize,
    control_hwnd: AtomicIsize,
    flyout_open: AtomicBool,
    inputs: Mutex<FlyoutInputs>,
}

impl FlyoutBridge {
    fn post_to_flyout(&self, msg: u32) {
        let raw = self.flyout_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn post_to_control(&self, msg: u32) {
        let raw = self.control_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

struct MediaUiCtx {
    smtc: Arc<SmtcController>,
    shared: Arc<SharedState>,
    on_open_settings: Arc<dyn Fn() + Send + Sync>,
    on_open_panel: Arc<dyn Fn(crate::tray_anchor::Anchor) + Send + Sync>,
    painter: Painter,
    hinst: HINSTANCE,
    taskbar_created_msg: u32,
    control_hwnd: HWND,
    tray_hwnd: HWND,
    widget_hwnd: HWND,
    flyout_bridge: Arc<FlyoutBridge>,
    boot_settle_until: Option<Instant>,
    boot_timer_ms: u32,
    taskbar_centered: Option<bool>,
    shutting_down: bool,
    win_event_hook: Option<HWINEVENTHOOK>,
    explorer_pid: u32,
    dpi_scale: f32,
    widget_w: i32,
    widget_h: i32,
    widget_screen_rect: RECT,
    widget_visible: bool,
    shrink_level: u8,
    widget_hovered: bool,
    widget_hit_hover: WidgetHit,
    widget_rects: WidgetHitRects,
    widget_surface: LayeredSurface,
    widget_canvas: Canvas,
    last_track_rev: u64,
    marquee_start: Option<Instant>,
    marquee_offset: f32,
    marquee_overflow: f32,
    deferred_paint: bool,
    media: MediaState,
    cfg: AlcorMediaSettings,
}

struct FlyoutCtx {
    smtc: Arc<SmtcController>,
    bridge: Arc<FlyoutBridge>,
    painter: Painter,
    flyout_hwnd: HWND,
    anim_timer: HANDLE,
    anim_armed: bool,
    dpi_scale: f32,
    light_taskbar: bool,
    widget_screen_rect: RECT,
    tray_hwnd_raw: isize,
    flyout_open: bool,
    flyout_hovered: bool,
    flyout_hit_hover: FlyoutHit,
    flyout_rects: FlyoutHitRects,
    seek_dragging: bool,
    seek_preview_ms: Option<u64>,
    flyout_w: i32,
    flyout_h: i32,
    flyout_dcomp: Option<DCompSurface>,
    flyout_canvas: Option<Canvas>,
    flyout_scratch: Vec<u8>,
    flyout_anim_phase: u8, // 0=hidden, 1=entering, 2=visible, 3=exiting
    flyout_anim_start: Instant,
    flyout_base_x: i32,
    flyout_base_y: i32,
    flyout_last_dy: i32,
    media: MediaState,
    cfg: AlcorMediaSettings,
}

thread_local! {
    static CTX_PTR: RefCell<*mut MediaUiCtx> = const { RefCell::new(std::ptr::null_mut()) };
    static FLYOUT_PTR: RefCell<*mut FlyoutCtx> = const { RefCell::new(std::ptr::null_mut()) };
}

fn with_ctx<R>(f: impl FnOnce(&mut MediaUiCtx) -> R) -> Option<R> {
    CTX_PTR.with(|cell| {
        let ptr = *cell.borrow();
        if ptr.is_null() {
            None
        } else {
            Some(f(unsafe { &mut *ptr }))
        }
    })
}

fn with_flyout_ctx<R>(f: impl FnOnce(&mut FlyoutCtx) -> R) -> Option<R> {
    FLYOUT_PTR.with(|cell| {
        let ptr = *cell.borrow();
        if ptr.is_null() {
            None
        } else {
            Some(f(unsafe { &mut *ptr }))
        }
    })
}

fn run_media_flyout_thread(smtc: Arc<SmtcController>, bridge: Arc<FlyoutBridge>) {
    let Some(painter) = Painter::new(12, "") else {
        return;
    };
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
    unsafe {
        let wc_f = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(flyout_wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: FLYOUT_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc_f);
    }

    // Independent top-level popup thread: NEVER parented to Shell_TrayWnd so D3D11/DComp,
    // SetCapture, and WinRT accent queries NEVER touch explorer.exe's input queue!
    let flyout_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            FLYOUT_CLASS,
            w!("AlcorMediaFlyout"),
            WS_POPUP,
            0,
            0,
            340,
            156,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap_or_default()
    };
    if flyout_hwnd.0.is_null() {
        return;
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

    let init_snap = {
        let g = bridge.inputs.lock().unwrap_or_else(|e| e.into_inner());
        (
            g.media.clone(),
            g.cfg.clone(),
            g.light_taskbar,
            g.widget_screen_rect,
            g.tray_hwnd_raw,
            g.dpi_scale,
        )
    };

    let mut ctx = Box::new(FlyoutCtx {
        smtc,
        bridge: bridge.clone(),
        painter,
        flyout_hwnd,
        anim_timer,
        anim_armed: false,
        dpi_scale: init_snap.5,
        light_taskbar: init_snap.2,
        widget_screen_rect: init_snap.3,
        tray_hwnd_raw: init_snap.4,
        flyout_open: false,
        flyout_hovered: false,
        flyout_hit_hover: FlyoutHit::None,
        flyout_rects: FlyoutHitRects::default(),
        seek_dragging: false,
        seek_preview_ms: None,
        flyout_w: 340,
        flyout_h: 156,
        flyout_dcomp: None,
        flyout_canvas: None,
        flyout_scratch: Vec::new(),
        flyout_anim_phase: 0,
        flyout_anim_start: Instant::now(),
        flyout_base_x: 0,
        flyout_base_y: 0,
        flyout_last_dy: i32::MIN,
        media: init_snap.0,
        cfg: init_snap.1,
    });

    let ctx_raw = &mut *ctx as *mut FlyoutCtx;
    FLYOUT_PTR.with(|c| *c.borrow_mut() = ctx_raw);
    unsafe {
        SetWindowLongPtrW(flyout_hwnd, GWLP_USERDATA, ctx_raw as isize);
    }
    bridge
        .flyout_hwnd
        .store(flyout_hwnd.0 as isize, Ordering::Release);

    let mut msg = MSG::default();
    let handles = [anim_timer];
    'flyout_loop: loop {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'flyout_loop;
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
            ctx.tick_flyout_anim();
        }
    }

    bridge.flyout_hwnd.store(0, Ordering::Release);
    bridge.flyout_open.store(false, Ordering::Release);
    FLYOUT_PTR.with(|c| *c.borrow_mut() = std::ptr::null_mut());
    unsafe {
        if !anim_timer.is_invalid() {
            let _ = CancelWaitableTimer(anim_timer);
            let _ = CloseHandle(anim_timer);
        }
        let _ = DestroyWindow(flyout_hwnd);
    }
}

fn run_media_ui_thread(
    smtc: Arc<SmtcController>,
    shared: Arc<SharedState>,
    hwnd_out: Arc<AtomicIsize>,
    on_open_settings: Arc<dyn Fn() + Send + Sync>,
    on_open_panel: Arc<dyn Fn(crate::tray_anchor::Anchor) + Send + Sync>,
) {
    // Keep normal thread priority and ZERO COM/D3D11/WS_POPUP on this thread so the
    // Shell_TrayWnd child window never starves or destabilizes explorer.exe's input queue.
    let Some(painter) = Painter::new(12, "") else {
        return;
    };

    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
    unsafe {
        let wc_c = WNDCLASSW {
            lpfnWndProc: Some(control_wndproc),
            hInstance: hinst,
            lpszClassName: CONTROL_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc_c);

        let wc_w = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(widget_wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: WIDGET_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc_w);
    }

    // Permanent hidden top-level control window: never parented to Shell_TrayWnd so Explorer
    // boot/restarts never destroy it, and receives top-level TaskbarCreated broadcasts even
    // when Alcor runs elevated (via ChangeWindowMessageFilterEx).
    let control_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CONTROL_CLASS,
            w!("AlcorMediaControl"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap_or_default()
    };
    if control_hwnd.0.is_null() {
        return;
    }

    let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    unsafe {
        for message in [taskbar_created_msg, WM_SETTINGCHANGE, WM_DISPLAYCHANGE] {
            if message != 0 {
                let _ = ChangeWindowMessageFilterEx(control_hwnd, message, MSGFLT_ALLOW, None);
            }
        }
    }

    let initial_cfg = shared
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let initial_media = smtc.snapshot();
    let initial_light = shared.light_taskbar.load(Ordering::Acquire);

    let flyout_bridge = Arc::new(FlyoutBridge {
        flyout_hwnd: AtomicIsize::new(0),
        control_hwnd: AtomicIsize::new(control_hwnd.0 as isize),
        flyout_open: AtomicBool::new(false),
        inputs: Mutex::new(FlyoutInputs {
            media: initial_media.clone(),
            cfg: initial_cfg.clone(),
            light_taskbar: initial_light,
            widget_screen_rect: RECT::default(),
            tray_hwnd_raw: 0,
            dpi_scale: 1.0,
        }),
    });

    {
        let smtc_f = smtc.clone();
        let bridge_f = flyout_bridge.clone();
        let _ = std::thread::Builder::new()
            .name("alcor-media-flyout".into())
            .spawn(move || run_media_flyout_thread(smtc_f, bridge_f));
    }

    let mut ctx = Box::new(MediaUiCtx {
        smtc,
        shared,
        on_open_settings,
        on_open_panel,
        painter,
        hinst,
        taskbar_created_msg,
        control_hwnd,
        tray_hwnd: HWND::default(),
        widget_hwnd: HWND::default(),
        flyout_bridge: flyout_bridge.clone(),
        boot_settle_until: None,
        boot_timer_ms: 0,
        taskbar_centered: None,
        shutting_down: false,
        win_event_hook: None,
        explorer_pid: 0,
        dpi_scale: 1.0,
        widget_w: 220,
        widget_h: 40,
        widget_screen_rect: RECT::default(),
        widget_visible: false,
        shrink_level: 0,
        widget_hovered: false,
        widget_hit_hover: WidgetHit::None,
        widget_rects: WidgetHitRects::default(),
        widget_surface: LayeredSurface::default(),
        widget_canvas: Canvas::new(220, 40),
        last_track_rev: initial_media.track_revision,
        marquee_start: None,
        marquee_offset: 0.0,
        marquee_overflow: 0.0,
        deferred_paint: false,
        media: initial_media,
        cfg: initial_cfg,
    });

    let ctx_raw = &mut *ctx as *mut MediaUiCtx;
    CTX_PTR.with(|c| *c.borrow_mut() = ctx_raw);
    unsafe {
        SetWindowLongPtrW(control_hwnd, GWLP_USERDATA, ctx_raw as isize);
    }

    CONTROL_HWND_GLOBAL.store(control_hwnd.0 as isize, Ordering::Release);
    hwnd_out.store(control_hwnd.0 as isize, Ordering::Release);

    if ctx.cfg.enabled {
        ctx.attach_to_taskbar();
        ctx.relayout_and_paint(true);
    }

    // Pure event-driven message loop: zero periodic health timers when idle!
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    ctx.shutting_down = true;
    ctx.stop_boot_attach_timer();
    ctx.uninstall_win_event_hook();
    flyout_bridge.post_to_flyout(MSG_FLYOUT_CLOSE);
    flyout_bridge.control_hwnd.store(0, Ordering::Release);
    WIDGET_HWND_GLOBAL.store(0, Ordering::Release);
    TRAY_HWND_GLOBAL.store(0, Ordering::Release);
    CONTROL_HWND_GLOBAL.store(0, Ordering::Release);
    hwnd_out.store(0, Ordering::Release);
    CTX_PTR.with(|c| *c.borrow_mut() = std::ptr::null_mut());
    unsafe {
        if !ctx.widget_hwnd.0.is_null() && IsWindow(Some(ctx.widget_hwnd)).as_bool() {
            let _ = DestroyWindow(ctx.widget_hwnd);
        }
        let _ = DestroyWindow(control_hwnd);
    }
}

unsafe extern "system" fn explorer_win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    // Only react to top-level window/taskbar geometry events belonging to Shell_TrayWnd,
    // ignoring 99% of File Explorer windows, tooltips, desktop icons, and child UIA churn!
    if id_object != OBJID_WINDOW.0 || hwnd.0.is_null() || !alcor_core::qos::is_display_on() {
        return;
    }
    let self_widget = WIDGET_HWND_GLOBAL.load(Ordering::Acquire);
    if self_widget != 0 && hwnd == HWND(self_widget as *mut _) {
        return;
    }
    let tray_raw = TRAY_HWND_GLOBAL.load(Ordering::Acquire);
    if tray_raw != 0 {
        let tray = HWND(tray_raw as *mut _);
        if hwnd != tray {
            let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
            if root != tray {
                return;
            }
            let mut cls = [0u16; 48];
            let n =
                unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, &mut cls) }
                    as usize;
            if String::from_utf16_lossy(&cls[..n]) == "AlcorTaskbarMonitor" {
                return;
            }
        }
    }
    let raw = CONTROL_HWND_GLOBAL.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut _)),
                MSG_RELAYOUT_DEBOUNCED,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

impl MediaUiCtx {
    fn uninstall_win_event_hook(&mut self) {
        if let Some(h) = self.win_event_hook.take() {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
    }

    fn arm_boot_attach_timer(&mut self, interval_ms: u32) {
        if self.boot_timer_ms != interval_ms {
            self.boot_timer_ms = interval_ms;
            unsafe {
                SetTimer(
                    Some(self.control_hwnd),
                    TIMER_BOOT_ATTACH,
                    interval_ms,
                    None,
                );
            }
        }
    }

    fn stop_boot_attach_timer(&mut self) {
        if self.boot_timer_ms != 0 {
            self.boot_timer_ms = 0;
            unsafe {
                let _ = KillTimer(Some(self.control_hwnd), TIMER_BOOT_ATTACH);
            }
        }
        self.boot_settle_until = None;
    }

    fn ensure_widget_window(&mut self, tray: HWND) -> bool {
        if !self.widget_hwnd.0.is_null() && unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() } {
            unsafe {
                let style = GetWindowLongPtrW(self.widget_hwnd, GWL_STYLE);
                let desired = (style & !(WS_POPUP.0 as isize))
                    | (WS_CHILD.0 as isize)
                    | (WS_CLIPSIBLINGS.0 as isize);
                if desired != style {
                    SetWindowLongPtrW(self.widget_hwnd, GWL_STYLE, desired);
                }
                if GetParent(self.widget_hwnd).ok() != Some(tray) {
                    let _ = SetParent(self.widget_hwnd, Some(tray));
                    self.widget_visible = false;
                }
            }
            return true;
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY,
                WIDGET_CLASS,
                w!("AlcorMediaWidget"),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                200,
                40,
                Some(tray),
                None,
                Some(self.hinst),
                None,
            )
            .unwrap_or_default()
        };
        if hwnd.0.is_null() {
            return false;
        }
        self.widget_hwnd = hwnd;
        WIDGET_HWND_GLOBAL.store(hwnd.0 as isize, Ordering::Release);
        self.widget_visible = false;
        self.widget_hovered = false;
        self.widget_hit_hover = WidgetHit::None;
        true
    }

    fn attach_to_taskbar(&mut self) {
        self.uninstall_win_event_hook();
        let tray = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default() };
        if tray.0.is_null() || !unsafe { IsWindow(Some(tray)).as_bool() } {
            self.tray_hwnd = HWND::default();
            TRAY_HWND_GLOBAL.store(0, Ordering::Release);
            if self.cfg.enabled {
                self.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
            }
            return;
        }
        let mut tray_rect = RECT::default();
        if unsafe { GetWindowRect(tray, &mut tray_rect) }.is_err()
            || (tray_rect.right - tray_rect.left) < 200
            || (tray_rect.bottom - tray_rect.top) < 24
        {
            self.tray_hwnd = HWND::default();
            TRAY_HWND_GLOBAL.store(0, Ordering::Release);
            if self.cfg.enabled {
                self.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
            }
            return;
        }
        if !self.ensure_widget_window(tray) {
            if self.cfg.enabled {
                self.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
            }
            return;
        }
        self.tray_hwnd = tray;
        TRAY_HWND_GLOBAL.store(tray.0 as isize, Ordering::Release);
        unsafe {
            let dpi = GetDpiForWindow(tray);
            self.dpi_scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };

            let mut pid = 0u32;
            GetWindowThreadProcessId(tray, Some(&mut pid));
            self.explorer_pid = pid;
            if pid != 0 {
                // Strictly lock SetWinEventHook to explorer.exe PID to prevent global hook overhead
                let hook = SetWinEventHook(
                    EVENT_OBJECT_CREATE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    None,
                    Some(explorer_win_event_proc),
                    pid,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                if !hook.0.is_null() {
                    self.win_event_hook = Some(hook);
                }
            }
        }
        // Win11 Explorer often creates/raises DesktopWindowContentBridge 1–3s after Shell_TrayWnd
        // appears at logon. Briefly guard Z-order and TrayNotifyWnd layout, then stop completely.
        self.boot_settle_until = Some(Instant::now() + BOOT_SETTLE_WINDOW);
        self.arm_boot_attach_timer(BOOT_SETTLE_MS);
    }

    /// Computes the right edge of taskbar app buttons cleanly using Win11 `Start` mirror
    /// symmetry (matching `shell/taskbar.rs`), avoiding UIA tray false positives on Win11 26H2
    /// and never inventing fake room on narrow/portrait displays or mid-transition display switches.
    fn query_center_buttons_right_edge(&mut self, tray_rect: RECT, notify_left: i32) -> i32 {
        let tray_w = tray_rect.right - tray_rect.left;
        let start_hwnd = unsafe {
            FindWindowExW(Some(self.tray_hwnd), None, w!("Start"), PCWSTR::null())
                .unwrap_or_default()
        };
        let mut start_rect = RECT::default();
        let start_valid = !start_hwnd.0.is_null()
            && unsafe { GetWindowRect(start_hwnd, &mut start_rect) }.is_ok()
            && start_rect.right > start_rect.left
            && start_rect.left >= tray_rect.left
            && start_rect.right <= tray_rect.right;

        let centered = *self
            .taskbar_centered
            .get_or_insert_with(is_taskbar_centered);
        if centered {
            if !start_valid {
                // Explorer has not finished relocating `Start` onto the new monitor yet:
                // report zero free room so we wait for the settle timer instead of overlapping icons.
                return notify_left;
            }
            let offset_from_left = start_rect.left - tray_rect.left;
            // Windows 11 centers the entire [Start .. rightmost app] group around `tray_w / 2`
            // until pushed left by `TrayNotifyWnd` (in which case `tray_rect.right - offset`
            // naturally reaches or passes `notify_left`, accurately reporting zero free room).
            return (tray_rect.right - offset_from_left).max(start_rect.right);
        }

        // Left-aligned taskbar: prefer classic `MSTaskSwWClass` bounds when present; otherwise
        // reserve conservative space past `Start` so narrow/portrait bars shrink or hide cleanly.
        let rebar = unsafe {
            FindWindowExW(
                Some(self.tray_hwnd),
                None,
                w!("ReBarWindow32"),
                PCWSTR::null(),
            )
            .unwrap_or_default()
        };
        if !rebar.0.is_null() {
            let tasks = unsafe {
                FindWindowExW(Some(rebar), None, w!("MSTaskSwWClass"), PCWSTR::null())
                    .unwrap_or_default()
            };
            let mut tr = RECT::default();
            if !tasks.0.is_null()
                && unsafe { GetWindowRect(tasks, &mut tr) }.is_ok()
                && tr.right > tr.left
                && tr.left >= tray_rect.left
                && tr.right <= tray_rect.right
            {
                return tr.right;
            }
        }
        let min_left_strip = if start_valid {
            start_rect.right + (220.0 * self.dpi_scale).round() as i32
        } else {
            tray_rect.left + (280.0 * self.dpi_scale).round() as i32
        };
        (tray_rect.left + (tray_w * 58 / 100)).max(min_left_strip)
    }

    fn desired_width_for_level(&self, level: u8, s: f32) -> i32 {
        let cfg = &self.cfg;
        let pad_x = 8.0 * s;
        let art = if cfg.show_artwork { 32.0 * s } else { 0.0 };
        let gap = 8.0 * s;
        let has_text = cfg.show_title || cfg.show_artist;
        let btn_w = 28.0 * s;
        let w = match level {
            0 => {
                let text_w = if has_text { 132.0 * s } else { 0.0 };
                let ctrl_w = if !cfg.controls_enabled {
                    0.0
                } else if cfg.show_prev_next {
                    btn_w * 3.0 + 4.0 * s
                } else {
                    btn_w + 2.0 * s
                };
                pad_x * 2.0
                    + art
                    + if art > 0.0 && text_w > 0.0 { gap } else { 0.0 }
                    + text_w
                    + if ctrl_w > 0.0 && (art > 0.0 || text_w > 0.0) {
                        6.0 * s
                    } else {
                        0.0
                    }
                    + ctrl_w
            }
            1 => {
                let text_w = if has_text { 86.0 * s } else { 0.0 };
                let ctrl_w = if !cfg.controls_enabled {
                    0.0
                } else if cfg.show_prev_next {
                    btn_w * 3.0 + 4.0 * s
                } else {
                    btn_w + 2.0 * s
                };
                pad_x * 2.0
                    + art
                    + if art > 0.0 && text_w > 0.0 { gap } else { 0.0 }
                    + text_w
                    + if ctrl_w > 0.0 { 4.0 * s + ctrl_w } else { 0.0 }
            }
            2 => {
                let text_w = if has_text { 72.0 * s } else { 0.0 };
                let ctrl_w = if cfg.controls_enabled { btn_w } else { 0.0 };
                pad_x * 2.0
                    + art
                    + if art > 0.0 && text_w > 0.0 { gap } else { 0.0 }
                    + text_w
                    + if ctrl_w > 0.0 { 4.0 * s + ctrl_w } else { 0.0 }
            }
            3 => {
                let ctrl_w = if cfg.controls_enabled { btn_w } else { 0.0 };
                pad_x * 1.5
                    + art
                    + if art > 0.0 && ctrl_w > 0.0 {
                        4.0 * s
                    } else {
                        0.0
                    }
                    + ctrl_w
            }
            _ => pad_x + art.max(28.0 * s),
        };
        w.ceil() as i32
    }

    fn should_be_visible(&self) -> bool {
        if !self.cfg.enabled {
            return false;
        }
        if self.cfg.hide_when_idle && !self.media.is_active_unblocked() {
            return false;
        }
        true
    }

    fn relayout_and_paint(&mut self, force_paint: bool) {
        if !self.should_be_visible() {
            if self.widget_visible
                && !self.widget_hwnd.0.is_null()
                && unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() }
            {
                self.widget_visible = false;
                unsafe {
                    let _ = ShowWindow(self.widget_hwnd, SW_HIDE);
                }
            } else {
                self.widget_visible = false;
            }
            set_occupied_rect(self.tray_hwnd, None);
            if !self.cfg.enabled {
                self.stop_boot_attach_timer();
                self.uninstall_win_event_hook();
            }
            self.hide_flyout();
            return;
        }
        let needs_attach = self.tray_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.tray_hwnd)).as_bool() }
            || self.widget_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() }
            || unsafe { GetParent(self.widget_hwnd).ok() } != Some(self.tray_hwnd)
            || self.win_event_hook.is_none();
        if needs_attach {
            self.attach_to_taskbar();
            if self.tray_hwnd.0.is_null() || self.widget_hwnd.0.is_null() {
                return;
            }
        }

        let mut tray_rect = RECT::default();
        if unsafe { GetWindowRect(self.tray_hwnd, &mut tray_rect) }.is_err() {
            self.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
            return;
        }
        let tray_w = tray_rect.right - tray_rect.left;
        let tray_h = tray_rect.bottom - tray_rect.top;
        if tray_w < 200 || tray_h < 24 {
            self.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
            return;
        }
        let tray_h = tray_h.max(32);
        let dpi = unsafe { GetDpiForWindow(self.tray_hwnd) };
        self.dpi_scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
        let s = self.dpi_scale;

        let notify_hwnd = unsafe {
            FindWindowExW(
                Some(self.tray_hwnd),
                None,
                w!("TrayNotifyWnd"),
                PCWSTR::null(),
            )
            .unwrap_or_default()
        };
        let mut notify_rect = RECT::default();
        let notify_left = if !notify_hwnd.0.is_null()
            && unsafe { GetWindowRect(notify_hwnd, &mut notify_rect) }.is_ok()
        {
            // During early Explorer boot, TrayNotifyWnd can briefly report (0,0,0,0) before layout completes.
            if notify_rect.left <= tray_rect.left + (80.0 * s) as i32
                || notify_rect.right <= notify_rect.left
            {
                self.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
                return;
            }
            notify_rect.left
        } else {
            tray_rect.right - (180.0 * s) as i32
        };

        let center_right = self.query_center_buttons_right_edge(tray_rect, notify_left);
        let safety_gap = (10.0 * s).round() as i32;
        let max_left_room = (notify_left - tray_rect.left - safety_gap * 2).max(0);
        let available_w = ((notify_left - safety_gap) - (center_right + safety_gap))
            .min(max_left_room)
            .max(0);

        // 5-level progressive shrink (spec §4.2): strictly fit within genuine free taskbar
        // space; if even the compact icon does not fit (e.g. narrow/portrait monitor), hide
        // cleanly instead of overlapping taskbar app icons.
        let mut chosen: Option<(u8, i32)> = None;
        for lvl in 0..=4u8 {
            let need = self.desired_width_for_level(lvl, s);
            if need <= available_w {
                chosen = Some((lvl, need));
                break;
            }
        }
        let Some((chosen_level, chosen_w)) = chosen else {
            if self.widget_visible
                && !self.widget_hwnd.0.is_null()
                && unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() }
            {
                unsafe {
                    let _ = ShowWindow(self.widget_hwnd, SW_HIDE);
                }
            }
            self.widget_visible = false;
            set_occupied_rect(self.tray_hwnd, None);
            self.hide_flyout();
            return;
        };

        // FluentFlyout height: 40 DIP on normal 48px Win11 taskbar, 28 DIP on compact taskbar
        let widget_h = if (tray_h as f32 / s) <= 36.0 {
            (28.0 * s).round() as i32
        } else {
            (40.0 * s).round() as i32
        }
        .min(tray_h - 4);
        let widget_w = chosen_w.max((40.0 * s) as i32);

        let screen_right = notify_left - safety_gap;
        let screen_left = (screen_right - widget_w).max(tray_rect.left + safety_gap);
        let screen_top = tray_rect.top + (tray_h - widget_h) / 2;

        let new_rect = RECT {
            left: screen_left,
            top: screen_top,
            right: screen_left + widget_w,
            bottom: screen_top + widget_h,
        };
        let geom_changed = !self.widget_visible
            || self.shrink_level != chosen_level
            || self.widget_w != widget_w
            || self.widget_h != widget_h
            || self.widget_screen_rect.left != new_rect.left
            || self.widget_screen_rect.top != new_rect.top
            || self.widget_screen_rect.right != new_rect.right
            || self.widget_screen_rect.bottom != new_rect.bottom;

        let on_top = unsafe { is_above_shell_siblings(self.tray_hwnd, self.widget_hwnd) };
        if !geom_changed && !force_paint && on_top {
            return;
        }

        self.shrink_level = chosen_level;
        self.widget_w = widget_w;
        self.widget_h = widget_h;
        self.widget_screen_rect = new_rect;
        self.widget_visible = true;
        set_occupied_rect(self.tray_hwnd, Some(new_rect));

        if geom_changed {
            let mut pt = POINT {
                x: screen_left,
                y: screen_top,
            };
            unsafe {
                let _ = ScreenToClient(self.tray_hwnd, &mut pt);
                let _ = SetWindowPos(
                    self.widget_hwnd,
                    Some(HWND_TOP),
                    pt.x,
                    pt.y,
                    widget_w,
                    widget_h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        } else if !on_top {
            unsafe {
                let _ = SetWindowPos(
                    self.widget_hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        if geom_changed || force_paint {
            self.paint_widget();
        }
    }

    fn paint_widget(&mut self) {
        if self.widget_hwnd.0.is_null() || !unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() } {
            return;
        }
        let w = self.widget_w;
        let h = self.widget_h;
        if w <= 0 || h <= 0 {
            return;
        }
        let s = self.dpi_scale;
        let light = self.shared.light_taskbar.load(Ordering::Acquire);
        let mut canvas = std::mem::replace(&mut self.widget_canvas, Canvas::empty());
        canvas.reset(w, h);
        let rect = [0.0, 0.0, w as f32, h as f32];
        let radius = 6.0 * s;

        // Match left Taskbar Monitor (`taskbar_draw.rs`) hover surface 1:1 so left & right
        // taskbar widgets have identical light/dark tone and contrast.
        if self.widget_hovered || self.flyout_bridge.flyout_open.load(Ordering::Acquire) {
            if light {
                canvas.fill_rounded_rect(rect, radius, rgb_hex(0x000000), 0.05);
            } else {
                canvas.fill_rounded_rect(rect, radius, rgb_hex(0xFFFFFF), 0.08);
            }
        }

        let ink: Rgb = if light {
            rgb_hex(0x1A1A1A)
        } else {
            rgb_hex(0xFFFFFF)
        };
        let active = self.media.is_active_unblocked();
        let pad_x = 8.0 * s;
        let mut cursor_x = pad_x;

        // 1. Album Artwork or iOS-style rounded blank placeholder (NO music note icon, spec §4.2!)
        if self.cfg.show_artwork {
            let art_sz = (h as f32 - 8.0 * s).clamp(22.0 * s, 32.0 * s);
            let art_y = (h as f32 - art_sz) * 0.5;
            let art_rect = [cursor_x, art_y, cursor_x + art_sz, art_y + art_sz];
            let art_r = 5.0 * s;

            if active {
                if let Some(ref bmp) = self.media.artwork {
                    canvas.draw_rounded_bitmap(bmp, art_rect, art_r, 1.0);
                    canvas.stroke_rounded_rect(
                        art_rect,
                        art_r,
                        1.0,
                        ink,
                        if light { 0.10 } else { 0.16 },
                    );
                } else {
                    // Clean frosted rounded square placeholder (no music note icon)
                    canvas.fill_rounded_rect(art_rect, art_r, ink, if light { 0.08 } else { 0.11 });
                    canvas.stroke_rounded_rect(
                        art_rect,
                        art_r,
                        1.0,
                        ink,
                        if light { 0.12 } else { 0.16 },
                    );
                }
                if self.cfg.show_pause_overlay && !self.media.is_playing {
                    // Dim the album art when paused without drawing a play icon overlay.
                    canvas.fill_rounded_rect(art_rect, art_r, [0.0, 0.0, 0.0], 0.45);
                }
            } else {
                // Spec §4.2 Idle / Blocked: iOS-style rounded blank placeholder (NO music note!)
                canvas.fill_rounded_rect(art_rect, art_r, ink, if light { 0.08 } else { 0.10 });
                canvas.stroke_rounded_rect(
                    art_rect,
                    art_r,
                    1.0,
                    ink,
                    if light { 0.13 } else { 0.15 },
                );
            }
            cursor_x += art_sz + 8.0 * s;
        }

        // Compute right-hand control buttons width first so text uses exact remaining space
        let btn_w = 28.0 * s;
        let btn_h = (h as f32 - 8.0 * s).clamp(22.0 * s, 30.0 * s);
        let btn_y = (h as f32 - btn_h) * 0.5;
        let show_controls = self.cfg.controls_enabled && self.shrink_level <= 3;
        let show_prev_next = show_controls && self.cfg.show_prev_next && self.shrink_level <= 1;
        let ctrl_count: usize = if !show_controls {
            0
        } else if show_prev_next {
            3
        } else {
            1
        };
        let ctrl_total_w = if ctrl_count > 0 {
            ctrl_count as f32 * btn_w + (ctrl_count.saturating_sub(1)) as f32 * (2.0 * s)
        } else {
            0.0
        };
        let ctrl_start_x = w as f32 - pad_x - ctrl_total_w;

        // 2. Title & Artist (Levels 0..=2) with 3-second marquee scroll & 12 DIP feathered edge masks
        let show_text = self.shrink_level <= 2 && (self.cfg.show_title || self.cfg.show_artist);
        if show_text {
            let text_right = if ctrl_count > 0 {
                (ctrl_start_x - 6.0 * s).max(cursor_x + 20.0 * s)
            } else {
                w as f32 - pad_x
            };
            let text_w = (text_right - cursor_x).max(0.0);
            if text_w > 16.0 * s {
                let fallback_title;
                let title_str = if active {
                    if self.media.title.is_empty() {
                        fallback_title = alcor_core::tr!("alcor.media.playing");
                        fallback_title.as_str()
                    } else {
                        self.media.title.as_str()
                    }
                } else {
                    fallback_title = alcor_core::tr!("alcor.media.idle");
                    fallback_title.as_str()
                };
                let artist_str = if active && self.cfg.show_artist && !self.media.artist.is_empty()
                {
                    Some(self.media.artist.as_str())
                } else {
                    None
                };

                let title_sz = (12.0 * s).round() as i32;
                let artist_sz = (11.0 * s).round() as i32;
                let two_lines = self.cfg.show_title && artist_str.is_some();

                let title_y = if two_lines {
                    h as f32 * 0.5 - 2.0 * s
                } else {
                    h as f32 * 0.5 + self.painter.cap_height(title_sz) * 0.45
                };
                let artist_y = h as f32 * 0.5 + self.painter.cap_height(artist_sz) + 3.0 * s;

                if self.cfg.show_title {
                    let measured = self.painter.measure_text(title_str, title_sz, true) as f32;
                    let overflow = (measured - text_w).max(0.0);
                    self.marquee_overflow = overflow;
                    let shift = if overflow > 2.0 && self.marquee_start.is_some() {
                        self.marquee_offset.min(overflow)
                    } else {
                        0.0
                    };
                    let fade_l = if shift > 1.0 { 12.0 * s } else { 0.0 };
                    let fade_r = if overflow > 2.0 && (overflow - shift) > 1.0 {
                        12.0 * s
                    } else {
                        0.0
                    };
                    canvas.draw_text_clipped(
                        &self.painter,
                        title_str,
                        title_sz,
                        true,
                        [cursor_x - shift, title_y],
                        [cursor_x, 0.0, text_right, h as f32],
                        fade_l,
                        fade_r,
                        ink,
                        if active { 0.96 } else { 0.68 },
                    );
                }
                if let Some(artist) = artist_str {
                    let y = if two_lines {
                        artist_y
                    } else {
                        h as f32 * 0.5 + self.painter.cap_height(artist_sz) * 0.45
                    };
                    let measured = self.painter.measure_text(artist, artist_sz, false) as f32;
                    let fade_r = if measured > text_w + 2.0 {
                        12.0 * s
                    } else {
                        0.0
                    };
                    canvas.draw_text_clipped(
                        &self.painter,
                        artist,
                        artist_sz,
                        false,
                        [cursor_x, y],
                        [cursor_x, 0.0, text_right, h as f32],
                        0.0,
                        fade_r,
                        ink,
                        0.56,
                    );
                }
            }
        }

        // 3. Transport Control Buttons (disabled visual opacity when idle/blocked)
        self.widget_rects = WidgetHitRects::default();
        if ctrl_count > 0 {
            let mut bx = ctrl_start_x;
            let icon_sz = 12.0 * s;
            let hover_fill_a = if light { 0.09 } else { 0.12 };

            if show_prev_next {
                let r = [bx, btn_y, bx + btn_w, btn_y + btn_h];
                self.widget_rects.prev = Some(r);
                let enabled = active && self.media.can_previous;
                if enabled && self.widget_hit_hover == WidgetHit::Prev {
                    canvas.fill_rounded_rect(r, 4.0 * s, ink, hover_fill_a);
                }
                canvas.draw_icon_prev(
                    bx + btn_w * 0.5,
                    btn_y + btn_h * 0.5,
                    icon_sz,
                    ink,
                    if enabled { 0.90 } else { 0.28 },
                );
                bx += btn_w + 2.0 * s;
            }

            {
                let r = [bx, btn_y, bx + btn_w, btn_y + btn_h];
                self.widget_rects.play_pause = Some(r);
                let enabled = active && self.media.can_play_pause;
                if enabled && self.widget_hit_hover == WidgetHit::PlayPause {
                    canvas.fill_rounded_rect(r, 4.0 * s, ink, hover_fill_a);
                }
                let a = if enabled { 0.95 } else { 0.28 };
                if active && self.media.is_playing {
                    canvas.draw_icon_pause(bx + btn_w * 0.5, btn_y + btn_h * 0.5, icon_sz, ink, a);
                } else {
                    canvas.draw_icon_play(bx + btn_w * 0.5, btn_y + btn_h * 0.5, icon_sz, ink, a);
                }
                bx += btn_w + 2.0 * s;
            }

            if show_prev_next {
                let r = [bx, btn_y, bx + btn_w, btn_y + btn_h];
                self.widget_rects.next = Some(r);
                let enabled = active && self.media.can_next;
                if enabled && self.widget_hit_hover == WidgetHit::Next {
                    canvas.fill_rounded_rect(r, 4.0 * s, ink, hover_fill_a);
                }
                canvas.draw_icon_next(
                    bx + btn_w * 0.5,
                    btn_y + btn_h * 0.5,
                    icon_sz,
                    ink,
                    if enabled { 0.90 } else { 0.28 },
                );
            }
        }

        self.widget_surface
            .present_canvas(self.widget_hwnd, None, &canvas, true);
        self.widget_canvas = canvas;
    }

    fn start_marquee_3s(&mut self) {
        if self.widget_hwnd.0.is_null() || !unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() } {
            return;
        }
        if self.marquee_overflow <= 2.0 {
            self.marquee_start = None;
            self.marquee_offset = 0.0;
            unsafe {
                let _ = KillTimer(Some(self.widget_hwnd), TIMER_MARQUEE);
            }
            return;
        }
        self.marquee_start = Some(Instant::now());
        self.marquee_offset = 0.0;
        let tick_ms = if !alcor_core::qos::dc_balanced_animations_active() {
            MARQUEE_TICK_AC_MS
        } else {
            MARQUEE_TICK_DC_MS
        };
        unsafe {
            SetTimer(Some(self.widget_hwnd), TIMER_MARQUEE, tick_ms, None);
        }
    }

    fn tick_marquee(&mut self) {
        if !alcor_core::qos::is_display_on() || alcor_core::qos::is_fullscreen_active() {
            self.marquee_start = None;
            self.marquee_offset = 0.0;
            unsafe {
                let _ = KillTimer(Some(self.widget_hwnd), TIMER_MARQUEE);
            }
            return;
        }
        let Some(started) = self.marquee_start else {
            unsafe {
                let _ = KillTimer(Some(self.widget_hwnd), TIMER_MARQUEE);
            }
            return;
        };
        let overflow = self.marquee_overflow;
        if overflow <= 2.0 {
            self.marquee_start = None;
            self.marquee_offset = 0.0;
            unsafe {
                let _ = KillTimer(Some(self.widget_hwnd), TIMER_MARQUEE);
            }
            return;
        }
        // Comfortable reading pace (~30 DIP/s) instead of fast rushing scroll:
        // 0.85s hold -> scroll at 30 DIP/s -> 0.85s hold -> 0.55s gentle return.
        let speed = 30.0 * self.dpi_scale;
        let scroll_dur = (overflow / speed).clamp(1.2, 5.5);
        let t_hold1 = 0.85f32;
        let t_scroll_end = t_hold1 + scroll_dur;
        let t_hold2 = t_scroll_end + 0.85;
        let t_total = t_hold2 + 0.55;
        let elapsed = started.elapsed().as_secs_f32();
        if elapsed >= t_total {
            self.marquee_start = None;
            self.marquee_offset = 0.0;
            unsafe {
                let _ = KillTimer(Some(self.widget_hwnd), TIMER_MARQUEE);
            }
            self.paint_widget();
            return;
        }
        let frac = if elapsed < t_hold1 {
            0.0
        } else if elapsed < t_scroll_end {
            (elapsed - t_hold1) / scroll_dur
        } else if elapsed < t_hold2 {
            1.0
        } else {
            let back = (elapsed - t_hold2) / 0.55;
            1.0 - (back * back * (3.0 - 2.0 * back))
        };
        let new_offset = frac * overflow;
        // Skip ~100 redundant full canvas redraws during the 1.7s static hold phases.
        if (new_offset - self.marquee_offset).abs() < 0.25 {
            return;
        }
        self.marquee_offset = new_offset;
        self.paint_widget();
    }

    fn sync_flyout_inputs(&self) {
        let mut g = self
            .flyout_bridge
            .inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        g.media = self.media.clone();
        g.cfg = self.cfg.clone();
        g.light_taskbar = self.shared.light_taskbar.load(Ordering::Acquire);
        g.widget_screen_rect = self.widget_screen_rect;
        g.tray_hwnd_raw = self.tray_hwnd.0 as isize;
        g.dpi_scale = self.dpi_scale;
    }

    fn open_flyout(&mut self) {
        if self.cfg.disable_hover_flyout {
            return;
        }
        self.media = self.smtc.snapshot();
        self.sync_flyout_inputs();
        self.flyout_bridge.post_to_flyout(MSG_FLYOUT_OPEN);
    }

    fn hide_flyout(&mut self) {
        if self.flyout_bridge.flyout_open.load(Ordering::Acquire) {
            self.flyout_bridge.post_to_flyout(MSG_FLYOUT_HIDE);
        }
    }

    fn refresh_flyout_if_open(&self) {
        if self.flyout_bridge.flyout_open.load(Ordering::Acquire) {
            self.sync_flyout_inputs();
            self.flyout_bridge.post_to_flyout(MSG_FLYOUT_REFRESH);
        }
    }

    fn hit_test_widget(&self, x: f32, y: f32) -> WidgetHit {
        if hit_rect(self.widget_rects.prev, x, y) {
            return WidgetHit::Prev;
        }
        if hit_rect(self.widget_rects.play_pause, x, y) {
            return WidgetHit::PlayPause;
        }
        if hit_rect(self.widget_rects.next, x, y) {
            return WidgetHit::Next;
        }
        if x >= 0.0 && y >= 0.0 && x <= self.widget_w as f32 && y <= self.widget_h as f32 {
            WidgetHit::Body
        } else {
            WidgetHit::None
        }
    }

    fn schedule_leave_close(&self) {
        if !self.widget_hwnd.0.is_null() {
            unsafe {
                SetTimer(
                    Some(self.widget_hwnd),
                    TIMER_LEAVE_CLOSE,
                    LEAVE_CLOSE_MS,
                    None,
                );
            }
        }
    }

    fn cancel_leave_close(&self) {
        if !self.widget_hwnd.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.widget_hwnd), TIMER_LEAVE_CLOSE);
            }
        }
    }

    fn is_cursor_inside_widget_or_flyout(&self) -> bool {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return false;
        }
        let in_rect =
            |r: RECT| pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom;
        let mut rw = RECT::default();
        if unsafe { GetWindowRect(self.widget_hwnd, &mut rw) }.is_ok() && in_rect(rw) {
            return true;
        }
        if self.flyout_bridge.flyout_open.load(Ordering::Acquire) {
            let fraw = self.flyout_bridge.flyout_hwnd.load(Ordering::Acquire);
            if fraw != 0 {
                let mut rf = RECT::default();
                if unsafe { GetWindowRect(HWND(fraw as *mut _), &mut rf) }.is_ok() && in_rect(rf) {
                    return true;
                }
            }
        }
        false
    }
}

impl FlyoutCtx {
    fn pull_inputs(&mut self) {
        let g = self.bridge.inputs.lock().unwrap_or_else(|e| e.into_inner());
        self.media = g.media.clone();
        self.cfg = g.cfg.clone();
        self.light_taskbar = g.light_taskbar;
        self.widget_screen_rect = g.widget_screen_rect;
        self.tray_hwnd_raw = g.tray_hwnd_raw;
        self.dpi_scale = g.dpi_scale;
    }

    fn open_flyout(&mut self) {
        self.pull_inputs();
        if self.flyout_hwnd.0.is_null() || self.cfg.disable_hover_flyout {
            return;
        }
        // Pull fresh timeline position on demand since timeline wakeups are silenced while closed.
        self.media = self.smtc.snapshot();
        alcor_media::smtc::set_timeline_notify(true);
        self.smtc.send(MediaCommand::SyncTimeline);
        let s = self.dpi_scale;
        let w = (340.0 * s).round() as i32;
        let h = if self.cfg.seekbar_enabled {
            (156.0 * s).round() as i32
        } else {
            (120.0 * s).round() as i32
        };
        self.flyout_w = w;
        self.flyout_h = h;

        let light = self.light_taskbar;
        apply_win11_acrylic_popup(self.flyout_hwnd, !light, self.cfg.acrylic_enabled);

        // Position centered over taskbar widget with 10 DIP gap above taskbar, clamped to work area
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let tray_hmon = unsafe {
            let h = HWND(self.tray_hwnd_raw as *mut _);
            MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)
        };
        let work = unsafe {
            if GetMonitorInfoW(tray_hmon, &mut mi).as_bool() {
                mi.rcWork
            } else {
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                }
            }
        };
        let center_x = (self.widget_screen_rect.left + self.widget_screen_rect.right) / 2;
        let gap = (10.0 * s).round() as i32;
        let x = (center_x - w / 2).clamp(work.left + gap, (work.right - w - gap).max(work.left));
        let y = (work.bottom - h - gap).max(work.top + gap);
        let slide = (12.0 * s).round() as i32;

        // Ensure DirectComposition surface is bound to the exact GPU driving the taskbar monitor.
        if self
            .flyout_dcomp
            .as_ref()
            .is_some_and(|d| !d.matches_monitor(tray_hmon))
        {
            self.flyout_dcomp = None;
        }
        if self.flyout_dcomp.is_none() {
            self.flyout_dcomp =
                DCompSurface::new_for_monitor(self.flyout_hwnd, tray_hmon, w, h).ok();
        }

        self.flyout_open = true;
        self.bridge.flyout_open.store(true, Ordering::Release);
        self.flyout_base_x = x;
        self.flyout_base_y = y;
        self.flyout_anim_phase = 1; // entering
        self.flyout_anim_start = Instant::now();
        self.flyout_last_dy = slide;
        self.build_flyout_canvas(0.15);

        unsafe {
            let _ = SetWindowPos(
                self.flyout_hwnd,
                Some(HWND_TOPMOST),
                x,
                y + slide,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            // Seekbar timer runs ONLY while the flyout is open (spec §4.2)
            if self.cfg.seekbar_enabled {
                SetTimer(Some(self.flyout_hwnd), TIMER_SEEKBAR, SEEKBAR_TICK_MS, None);
            }
        }
        self.sync_flyout_anim_timer();
        self.bridge.post_to_control(MSG_FLYOUT_STATE_CHANGED);
    }

    fn sync_flyout_anim_timer(&mut self) {
        if self.anim_timer.is_invalid() {
            return;
        }
        let need = matches!(self.flyout_anim_phase, 1 | 3);
        if need && !self.anim_armed {
            let tick_ms = if !alcor_core::qos::dc_balanced_animations_active() {
                FLYOUT_ANIM_TICK_AC_MS
            } else {
                FLYOUT_ANIM_TICK_DC_MS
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
    }

    fn hide_flyout(&mut self) {
        if !self.flyout_open || self.flyout_anim_phase == 3 {
            return;
        }
        self.flyout_hovered = false;
        self.flyout_hit_hover = FlyoutHit::None;
        self.flyout_anim_phase = 3; // exiting slide-down + fade-out
        self.flyout_anim_start = Instant::now();
        unsafe {
            let _ = KillTimer(Some(self.flyout_hwnd), TIMER_SEEKBAR);
        }
        self.sync_flyout_anim_timer();
    }

    fn finish_hide_flyout(&mut self) {
        self.flyout_open = false;
        self.bridge.flyout_open.store(false, Ordering::Release);
        self.flyout_anim_phase = 0;
        self.flyout_canvas = None;
        self.flyout_scratch.clear();
        self.flyout_scratch.shrink_to_fit();
        if let Some(ref dcomp) = self.flyout_dcomp {
            dcomp.trim();
        }
        alcor_media::smtc::set_timeline_notify(false);
        self.sync_flyout_anim_timer();
        unsafe {
            let _ = KillTimer(Some(self.flyout_hwnd), TIMER_SEEKBAR);
            let _ = ShowWindow(self.flyout_hwnd, SW_HIDE);
        }
        self.bridge.post_to_control(MSG_FLYOUT_STATE_CHANGED);
    }

    fn tick_flyout_anim(&mut self) {
        let slide = (12.0 * self.dpi_scale).round() as i32;
        match self.flyout_anim_phase {
            1 => {
                let t = (self.flyout_anim_start.elapsed().as_secs_f32() * 1000.0) / FLYOUT_ENTER_MS;
                let inv = 1.0 - t.clamp(0.0, 1.0);
                let e = 1.0 - inv * inv * inv;
                let dy = ((1.0 - e) * slide as f32).round() as i32;
                if let (Some(dcomp), Some(c)) = (&mut self.flyout_dcomp, &self.flyout_canvas) {
                    c.to_bgra_bytes_alpha_into(&mut self.flyout_scratch, false, e);
                    dcomp.present(self.flyout_w, self.flyout_h, &self.flyout_scratch);
                }
                if dy != self.flyout_last_dy {
                    self.flyout_last_dy = dy;
                    unsafe {
                        let _ = SetWindowPos(
                            self.flyout_hwnd,
                            None,
                            self.flyout_base_x,
                            self.flyout_base_y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                if t >= 1.0 {
                    self.flyout_anim_phase = 2;
                    self.sync_flyout_anim_timer();
                }
            }
            3 => {
                let t = (self.flyout_anim_start.elapsed().as_secs_f32() * 1000.0) / FLYOUT_EXIT_MS;
                let c_t = t.clamp(0.0, 1.0);
                let e = c_t * c_t * c_t;
                let dy = (e * slide as f32).round() as i32;
                let alpha = (1.0 - e).clamp(0.0, 1.0);
                if let (Some(dcomp), Some(c)) = (&mut self.flyout_dcomp, &self.flyout_canvas) {
                    c.to_bgra_bytes_alpha_into(&mut self.flyout_scratch, false, alpha);
                    dcomp.present(self.flyout_w, self.flyout_h, &self.flyout_scratch);
                }
                if dy != self.flyout_last_dy {
                    self.flyout_last_dy = dy;
                    unsafe {
                        let _ = SetWindowPos(
                            self.flyout_hwnd,
                            None,
                            self.flyout_base_x,
                            self.flyout_base_y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                if t >= 1.0 {
                    self.finish_hide_flyout();
                }
            }
            _ => {
                self.sync_flyout_anim_timer();
            }
        }
    }

    fn paint_flyout(&mut self, _dst: Option<POINT>) {
        self.build_flyout_canvas(1.0);
    }

    fn build_flyout_canvas(&mut self, alpha_scale: f32) {
        if !self.flyout_open || self.flyout_w <= 0 || self.flyout_h <= 0 {
            return;
        }
        let w = self.flyout_w;
        let h = self.flyout_h;
        let s = self.dpi_scale;
        let light = self.light_taskbar;
        let active = self.media.is_active_unblocked();
        let mut canvas = Canvas::new(w, h);

        let rect = [0.0, 0.0, w as f32, h as f32];
        // Match left Taskbar Monitor popup (`theme.json` `flyout`: #FAFAFC light / #282930 dark)
        // so both taskbar hover cards share an identical clean Win11 surface tone.
        let tint_alpha = if self.cfg.acrylic_enabled {
            let frac = (self.cfg.acrylic_blur_opacity as f32 / 255.0).clamp(0.0, 1.0);
            0.86 + frac * 0.11
        } else {
            0.99
        };
        let base_rgb = if light {
            rgb_hex(0xFAFAFC)
        } else {
            rgb_hex(0x282930)
        };
        canvas.fill_rounded_rect(rect, 0.0, base_rgb, tint_alpha);

        // Subtle album-art ambient glow (kept light so surface tone matches left monitor card)
        if active {
            if let Some(ref bmp) = self.media.artwork {
                let glow = average_artwork_rgb(bmp);
                canvas.fill_ambient_glow(rect, 0.0, glow, if light { 0.05 } else { 0.10 });
            }
        }

        let ink = if light {
            rgb_hex(0x1A1A1A)
        } else {
            rgb_hex(0xFFFFFF)
        };
        // Live Windows System Accent Color (replaces hardcoded blue!)
        let accent = system_accent_rgb(!light);
        let accent_luma = accent[0] * 0.299 + accent[1] * 0.587 + accent[2] * 0.114;
        let accent_ink = if accent_luma > 0.58 {
            rgb_hex(0x101318)
        } else {
            rgb_hex(0xFFFFFF)
        };

        // Left 78x78 cover art (exact FluentFlyout MainWindow.xaml proportions)
        let pad = 14.0 * s;
        let art_sz = 78.0 * s;
        let art_rect = [pad, pad, pad + art_sz, pad + art_sz];
        let art_r = 6.0 * s;
        if active {
            if let Some(ref bmp) = self.media.artwork {
                canvas.draw_rounded_bitmap(bmp, art_rect, art_r, 1.0);
                canvas.stroke_rounded_rect(art_rect, art_r, 1.0, ink, 0.16);
            } else {
                canvas.fill_rounded_rect(art_rect, art_r, ink, 0.10);
                canvas.stroke_rounded_rect(art_rect, art_r, 1.0, ink, 0.16);
            }
            if self.cfg.show_pause_overlay && !self.media.is_playing {
                canvas.fill_rounded_rect(art_rect, art_r, [0.0, 0.0, 0.0], 0.38);
            }
        } else {
            canvas.fill_rounded_rect(art_rect, art_r, ink, 0.10);
            canvas.stroke_rounded_rect(art_rect, art_r, 1.0, ink, 0.16);
        }

        // Right column: Title, Artist, Player Badge (non-overlapping!) & Transport Controls
        let rx = pad + art_sz + 14.0 * s;
        let r_right = w as f32 - pad;
        let fallback_title;
        let title_str = if active {
            if self.media.title.is_empty() {
                fallback_title = alcor_core::tr!("alcor.media.playing");
                fallback_title.as_str()
            } else {
                self.media.title.as_str()
            }
        } else {
            fallback_title = alcor_core::tr!("alcor.media.idle");
            fallback_title.as_str()
        };
        let fallback_artist;
        let artist_str = if active {
            self.media.artist.as_str()
        } else {
            fallback_artist = alcor_core::tr!("alcor.media.idleHint");
            fallback_artist.as_str()
        };

        let title_sz = (14.0 * s).round() as i32;
        let artist_sz = (12.0 * s).round() as i32;
        let badge_sz = (10.5 * s).round() as i32;

        // Reserve player badge width FIRST so title NEVER overlaps with player badge!
        let mut title_right = r_right;
        if self.cfg.player_info_enabled && active && !self.media.app_display_name.is_empty() {
            let raw_w = self
                .painter
                .measure_text(&self.media.app_display_name, badge_sz, false)
                as f32;
            let badge_w = (raw_w + 10.0 * s).min(96.0 * s);
            let px = (r_right - badge_w).max(rx + 88.0 * s);
            if r_right - px >= 28.0 * s {
                canvas.fill_rounded_rect(
                    [px, pad, r_right, pad + 18.0 * s],
                    4.0 * s,
                    ink,
                    if light { 0.08 } else { 0.12 },
                );
                canvas.draw_text_clipped(
                    &self.painter,
                    &self.media.app_display_name,
                    badge_sz,
                    false,
                    [px + 5.0 * s, pad + 13.0 * s],
                    [px + 4.0 * s, pad, r_right - 4.0 * s, pad + 18.0 * s],
                    0.0,
                    6.0 * s,
                    ink,
                    0.76,
                );
                title_right = (px - 8.0 * s).max(rx + 40.0 * s);
            }
        }

        canvas.draw_text_clipped(
            &self.painter,
            title_str,
            title_sz,
            true,
            [rx, pad + 16.0 * s],
            [rx, pad, title_right, pad + 26.0 * s],
            0.0,
            10.0 * s,
            ink,
            0.96,
        );
        canvas.draw_text_clipped(
            &self.painter,
            artist_str,
            artist_sz,
            false,
            [rx, pad + 35.0 * s],
            [rx, pad + 20.0 * s, r_right, pad + 44.0 * s],
            0.0,
            10.0 * s,
            ink,
            0.60,
        );

        // Controls row (y = pad + 62 DIP)
        let cy = pad + 62.0 * s;
        let mut bx = rx;
        let sm_sz = 28.0 * s;
        let pp_sz = 32.0 * s;
        let hover_a = if light { 0.10 } else { 0.14 };
        self.flyout_rects = FlyoutHitRects::default();

        let r_prev = [bx, cy - sm_sz * 0.5, bx + sm_sz, cy + sm_sz * 0.5];
        self.flyout_rects.prev = Some(r_prev);
        if active && self.media.can_previous && self.flyout_hit_hover == FlyoutHit::Prev {
            canvas.fill_rounded_rect(r_prev, 5.0 * s, ink, hover_a);
        }
        canvas.draw_icon_prev(
            bx + sm_sz * 0.5,
            cy,
            13.0 * s,
            ink,
            if active && self.media.can_previous {
                0.92
            } else {
                0.28
            },
        );
        bx += sm_sz + 6.0 * s;

        let r_pp = [bx, cy - pp_sz * 0.5, bx + pp_sz, cy + pp_sz * 0.5];
        self.flyout_rects.play_pause = Some(r_pp);
        let pp_enabled = active && self.media.can_play_pause;
        if pp_enabled {
            let fill_a = if self.flyout_hit_hover == FlyoutHit::PlayPause {
                0.90
            } else {
                1.0
            };
            canvas.fill_rounded_rect(r_pp, 6.0 * s, accent, fill_a);
        } else {
            canvas.fill_rounded_rect(r_pp, 6.0 * s, ink, 0.10);
        }
        let pp_icon_rgb = if pp_enabled { accent_ink } else { ink };
        let pp_icon_a = if pp_enabled { 0.98 } else { 0.30 };
        if active && self.media.is_playing {
            canvas.draw_icon_pause(bx + pp_sz * 0.5, cy, 13.0 * s, pp_icon_rgb, pp_icon_a);
        } else {
            canvas.draw_icon_play(bx + pp_sz * 0.5, cy, 13.0 * s, pp_icon_rgb, pp_icon_a);
        }
        bx += pp_sz + 6.0 * s;

        let r_next = [bx, cy - sm_sz * 0.5, bx + sm_sz, cy + sm_sz * 0.5];
        self.flyout_rects.next = Some(r_next);
        if active && self.media.can_next && self.flyout_hit_hover == FlyoutHit::Next {
            canvas.fill_rounded_rect(r_next, 5.0 * s, ink, hover_a);
        }
        canvas.draw_icon_next(
            bx + sm_sz * 0.5,
            cy,
            13.0 * s,
            ink,
            if active && self.media.can_next {
                0.92
            } else {
                0.28
            },
        );
        bx += sm_sz + 8.0 * s;

        if self.cfg.repeat_enabled {
            let r_rep = [bx, cy - sm_sz * 0.5, bx + sm_sz, cy + sm_sz * 0.5];
            self.flyout_rects.repeat = Some(r_rep);
            let is_on = active && self.media.repeat_mode != RepeatMode::None;
            if active && self.media.can_repeat && self.flyout_hit_hover == FlyoutHit::Repeat {
                canvas.fill_rounded_rect(r_rep, 5.0 * s, ink, hover_a);
            }
            canvas.draw_icon_repeat(
                bx + sm_sz * 0.5,
                cy,
                13.0 * s,
                if is_on { accent } else { ink },
                if active && self.media.can_repeat {
                    0.90
                } else {
                    0.28
                },
                self.media.repeat_mode == RepeatMode::Track,
            );
            bx += sm_sz + 4.0 * s;
        }

        if self.cfg.shuffle_enabled {
            let r_shf = [bx, cy - sm_sz * 0.5, bx + sm_sz, cy + sm_sz * 0.5];
            self.flyout_rects.shuffle = Some(r_shf);
            let is_on = active && self.media.shuffle_enabled;
            if active && self.media.can_shuffle && self.flyout_hit_hover == FlyoutHit::Shuffle {
                canvas.fill_rounded_rect(r_shf, 5.0 * s, ink, hover_a);
            }
            canvas.draw_icon_shuffle(
                bx + sm_sz * 0.5,
                cy,
                13.0 * s,
                if is_on { accent } else { ink },
                if active && self.media.can_shuffle {
                    0.90
                } else {
                    0.28
                },
            );
        }

        if self.cfg.seekbar_enabled {
            let sy = h as f32 - 22.0 * s;
            let time_sz = (11.0 * s).round() as i32;
            let pos_ms = if active {
                self.seek_preview_ms
                    .unwrap_or_else(|| self.media.current_position_ms())
            } else {
                0
            };
            let dur_ms = if active { self.media.duration_ms } else { 0 };
            let pos_str = if active && dur_ms > 0 {
                format_mmss(pos_ms)
            } else {
                "-:-".into()
            };
            let dur_str = if active && dur_ms > 0 {
                format_mmss(dur_ms)
            } else {
                "-:-".into()
            };

            canvas.draw_text(
                &self.painter,
                &pos_str,
                time_sz,
                false,
                [pad, sy + 4.0 * s],
                ink,
                0.72,
            );
            let dur_w = self.painter.measure_text(&dur_str, time_sz, false) as f32;
            canvas.draw_text(
                &self.painter,
                &dur_str,
                time_sz,
                false,
                [w as f32 - pad - dur_w, sy + 4.0 * s],
                ink,
                0.72,
            );

            let bar_l = pad + 38.0 * s;
            let bar_r = w as f32 - pad - 38.0 * s;
            if bar_r > bar_l + 20.0 * s {
                let bar_h = 3.5 * s;
                let bar_rect = [bar_l, sy - bar_h * 0.5, bar_r, sy + bar_h * 0.5];
                self.flyout_rects.seekbar = Some([
                    bar_l - 8.0 * s,
                    sy - 13.0 * s,
                    bar_r + 8.0 * s,
                    sy + 13.0 * s,
                ]);
                self.flyout_rects.seekbar_track = Some([bar_l, bar_r]);
                canvas.fill_rounded_rect(
                    bar_rect,
                    bar_h * 0.5,
                    ink,
                    if light { 0.16 } else { 0.20 },
                );
                if active && dur_ms > 0 {
                    let frac = (pos_ms as f32 / dur_ms as f32).clamp(0.0, 1.0);
                    let fill_x = bar_l + (bar_r - bar_l) * frac;
                    canvas.fill_rounded_rect(
                        [bar_l, sy - bar_h * 0.5, fill_x, sy + bar_h * 0.5],
                        bar_h * 0.5,
                        accent,
                        if self.media.can_seek { 0.98 } else { 0.78 },
                    );
                    // Only show draggable thumb when the media player exposes SMTC seek support
                    if self.media.can_seek {
                        let thumb_r = if self.seek_dragging {
                            6.2 * s
                        } else if self.flyout_hit_hover == FlyoutHit::Seekbar {
                            5.5 * s
                        } else {
                            4.2 * s
                        };
                        canvas.fill_circle(fill_x, sy, thumb_r, accent, 1.0);
                    }
                }
            }
        }

        canvas.to_bgra_bytes_alpha_into(&mut self.flyout_scratch, false, alpha_scale);
        self.flyout_canvas = Some(canvas);
        if self.flyout_dcomp.is_none() && !self.flyout_hwnd.0.is_null() {
            let hmon = unsafe { MonitorFromWindow(self.flyout_hwnd, MONITOR_DEFAULTTONEAREST) };
            self.flyout_dcomp = DCompSurface::new_for_monitor(self.flyout_hwnd, hmon, w, h).ok();
        }
        if let Some(ref mut dcomp) = self.flyout_dcomp {
            dcomp.present(w, h, &self.flyout_scratch);
        }
    }

    fn hit_test_flyout(&self, x: f32, y: f32) -> FlyoutHit {
        if hit_rect(self.flyout_rects.prev, x, y) {
            return FlyoutHit::Prev;
        }
        if hit_rect(self.flyout_rects.play_pause, x, y) {
            return FlyoutHit::PlayPause;
        }
        if hit_rect(self.flyout_rects.next, x, y) {
            return FlyoutHit::Next;
        }
        if hit_rect(self.flyout_rects.repeat, x, y) {
            return FlyoutHit::Repeat;
        }
        if hit_rect(self.flyout_rects.shuffle, x, y) {
            return FlyoutHit::Shuffle;
        }
        if hit_rect(self.flyout_rects.seekbar, x, y) {
            return FlyoutHit::Seekbar;
        }
        FlyoutHit::Body
    }

    fn schedule_leave_close(&self) {
        self.bridge.post_to_control(MSG_FLYOUT_SCHEDULE_LEAVE);
    }

    fn cancel_leave_close(&self) {
        self.bridge.post_to_control(MSG_FLYOUT_CANCEL_LEAVE);
    }
}

fn hit_rect(r: Option<[f32; 4]>, x: f32, y: f32) -> bool {
    r.is_some_and(|[l, t, ri, b]| x >= l && x <= ri && y >= t && y <= b)
}

fn format_mmss(ms: u64) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn unpack_xy(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

unsafe extern "system" fn control_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = with_ctx(|ctx| -> Option<LRESULT> {
        if (msg == ctx.taskbar_created_msg && ctx.taskbar_created_msg != 0)
            || msg == MSG_TASKBAR_CREATED
        {
            ctx.widget_visible = false;
            ctx.tray_hwnd = HWND::default();
            ctx.attach_to_taskbar();
            ctx.relayout_and_paint(true);
            return Some(LRESULT(0));
        }
        match msg {
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                ctx.taskbar_centered = None;
                if ctx.cfg.enabled {
                    ctx.widget_visible = false;
                    set_occupied_rect(ctx.tray_hwnd, None);
                    // Explorer finishes relocating Start/TrayNotifyWnd/XAML icons 300-1500ms
                    // after WM_DISPLAYCHANGE; briefly settle so we snap cleanly without overlap.
                    ctx.boot_settle_until = Some(Instant::now() + Duration::from_millis(3000));
                    ctx.arm_boot_attach_timer(BOOT_SETTLE_MS);
                    ctx.relayout_and_paint(true);
                }
                Some(LRESULT(0))
            }
            MSG_WIDGET_DESTROYED => {
                if ctx.cfg.enabled && !ctx.shutting_down {
                    ctx.widget_hwnd = HWND::default();
                    ctx.tray_hwnd = HWND::default();
                    ctx.widget_visible = false;
                    ctx.uninstall_win_event_hook();
                    ctx.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
                }
                Some(LRESULT(0))
            }
            MSG_REFRESH_STATE => {
                let next = ctx.smtc.snapshot();
                let track_changed = next.track_revision != ctx.last_track_rev;
                let prev_art = ctx.media.artwork.as_ref().map(|a| a.hash);
                let next_art = next.artwork.as_ref().map(|a| a.hash);
                let widget_dirty = track_changed
                    || next.has_session != ctx.media.has_session
                    || next.is_blocked != ctx.media.is_blocked
                    || next.is_playing != ctx.media.is_playing
                    || next.can_play_pause != ctx.media.can_play_pause
                    || next.can_previous != ctx.media.can_previous
                    || next.can_next != ctx.media.can_next
                    || next_art != prev_art;
                ctx.last_track_rev = next.track_revision;
                ctx.media = next;
                if !ctx.cfg.enabled {
                    return Some(LRESULT(0));
                }
                let taskbar_hidden =
                    !alcor_core::qos::is_display_on() || alcor_core::qos::is_fullscreen_active();
                if taskbar_hidden {
                    if widget_dirty {
                        ctx.deferred_paint = true;
                    }
                    return Some(LRESULT(0));
                }
                if widget_dirty || ctx.deferred_paint || !ctx.widget_visible {
                    ctx.deferred_paint = false;
                    ctx.relayout_and_paint(true);
                }
                if track_changed && ctx.media.is_active_unblocked() {
                    ctx.start_marquee_3s();
                }
                ctx.refresh_flyout_if_open();
                Some(LRESULT(0))
            }
            MSG_UPDATE_CONFIG => {
                ctx.cfg = ctx
                    .shared
                    .config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if !ctx.cfg.enabled || ctx.cfg.disable_hover_flyout {
                    if !ctx.widget_hwnd.0.is_null() {
                        unsafe {
                            let _ = KillTimer(Some(ctx.widget_hwnd), TIMER_HOVER_OPEN);
                        }
                    }
                    ctx.hide_flyout();
                }
                ctx.relayout_and_paint(true);
                ctx.refresh_flyout_if_open();
                Some(LRESULT(0))
            }
            MSG_FLYOUT_STATE_CHANGED => {
                ctx.paint_widget();
                Some(LRESULT(0))
            }
            MSG_FLYOUT_SCHEDULE_LEAVE => {
                ctx.schedule_leave_close();
                Some(LRESULT(0))
            }
            MSG_FLYOUT_CANCEL_LEAVE => {
                ctx.cancel_leave_close();
                Some(LRESULT(0))
            }
            MSG_CLOSE_WIDGET => {
                ctx.shutting_down = true;
                set_occupied_rect(ctx.tray_hwnd, None);
                ctx.stop_boot_attach_timer();
                ctx.hide_flyout();
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            MSG_RELAYOUT_DEBOUNCED => {
                unsafe {
                    SetTimer(Some(hwnd), TIMER_UIA_DEBOUNCE, UIA_DEBOUNCE_MS, None);
                }
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_UIA_DEBOUNCE => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_UIA_DEBOUNCE);
                        }
                        if !ctx.cfg.enabled
                            || !alcor_core::qos::is_display_on()
                            || alcor_core::qos::is_fullscreen_active()
                        {
                            return Some(LRESULT(0));
                        }
                        let force = ctx.deferred_paint;
                        ctx.deferred_paint = false;
                        ctx.relayout_and_paint(force);
                    }
                    TIMER_BOOT_ATTACH => {
                        if !ctx.cfg.enabled || ctx.shutting_down {
                            ctx.stop_boot_attach_timer();
                            return Some(LRESULT(0));
                        }
                        ctx.relayout_and_paint(false);
                        let attached_to_bar = !ctx.tray_hwnd.0.is_null()
                            && unsafe { IsWindow(Some(ctx.tray_hwnd)).as_bool() }
                            && !ctx.widget_hwnd.0.is_null()
                            && unsafe { IsWindow(Some(ctx.widget_hwnd)).as_bool() };
                        if attached_to_bar
                            && ctx
                                .boot_settle_until
                                .is_none_or(|until| Instant::now() >= until)
                        {
                            ctx.stop_boot_attach_timer();
                        }
                    }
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

unsafe extern "system" fn widget_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }

    let handled = with_ctx(|ctx| -> Option<LRESULT> {
        match msg {
            WM_DESTROY => {
                if !ctx.shutting_down && ctx.widget_hwnd == hwnd {
                    ctx.widget_hwnd = HWND::default();
                    WIDGET_HWND_GLOBAL.store(0, Ordering::Release);
                    ctx.widget_visible = false;
                    unsafe {
                        let _ = PostMessageW(
                            Some(ctx.control_hwnd),
                            MSG_WIDGET_DESTROYED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let (x, y) = unpack_xy(lparam);
                let hit = ctx.hit_test_widget(x, y);
                let entered = !ctx.widget_hovered;
                ctx.widget_hovered = true;
                ctx.cancel_leave_close();
                if entered {
                    unsafe {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        if !ctx.cfg.disable_hover_flyout {
                            SetTimer(Some(hwnd), TIMER_HOVER_OPEN, HOVER_OPEN_MS, None);
                        }
                    }
                }
                if entered || hit != ctx.widget_hit_hover || ctx.deferred_paint {
                    ctx.deferred_paint = false;
                    ctx.widget_hit_hover = hit;
                    ctx.paint_widget();
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                ctx.widget_hovered = false;
                ctx.widget_hit_hover = WidgetHit::None;
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_HOVER_OPEN);
                }
                ctx.paint_widget();
                ctx.schedule_leave_close();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => Some(LRESULT(0)),
            WM_LBUTTONUP => {
                let (x, y) = unpack_xy(lparam);
                let hit = ctx.hit_test_widget(x, y);
                let active = ctx.media.is_active_unblocked();
                match hit {
                    WidgetHit::Prev if active && ctx.media.can_previous => {
                        ctx.smtc.send(MediaCommand::Previous);
                    }
                    WidgetHit::PlayPause if active && ctx.media.can_play_pause => {
                        ctx.smtc.send(MediaCommand::PlayPause);
                    }
                    WidgetHit::Next if active && ctx.media.can_next => {
                        ctx.smtc.send(MediaCommand::Next);
                    }
                    WidgetHit::Body => {
                        // When idle ("未在播放") or left-click switch is disabled, clicking the body
                        // produces zero feedback; transport buttons above still work normally!
                        if active && !ctx.cfg.disable_left_click_switch {
                            unsafe {
                                let _ = KillTimer(Some(hwnd), TIMER_HOVER_OPEN);
                            }
                            ctx.hide_flyout();
                            ctx.smtc.send(MediaCommand::ActivatePlayer);
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_CONTEXTMENU
                if ctx.cfg.disable_right_click_panel =>
            {
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                if ctx.cfg.disable_right_click_panel {
                    unsafe {
                        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                        if (ex & WS_EX_TRANSPARENT.0 as isize) == 0 {
                            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_TRANSPARENT.0 as isize);
                            let _ = SetWindowPos(
                                hwnd,
                                None,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE
                                    | SWP_NOSIZE
                                    | SWP_NOZORDER
                                    | SWP_NOACTIVATE
                                    | SWP_FRAMECHANGED,
                            );
                            let inputs = [
                                INPUT {
                                    r#type: INPUT_MOUSE,
                                    Anonymous: INPUT_0 {
                                        mi: MOUSEINPUT {
                                            dwFlags: MOUSEEVENTF_RIGHTDOWN,
                                            ..Default::default()
                                        },
                                    },
                                },
                                INPUT {
                                    r#type: INPUT_MOUSE,
                                    Anonymous: INPUT_0 {
                                        mi: MOUSEINPUT {
                                            dwFlags: MOUSEEVENTF_RIGHTUP,
                                            ..Default::default()
                                        },
                                    },
                                },
                            ];
                            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                            let _ = SetTimer(Some(hwnd), TIMER_RESTORE_RCLICK, 120, None);
                        }
                    }
                    return Some(LRESULT(0));
                }
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_HOVER_OPEN);
                }
                ctx.hide_flyout();
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let (work, mon) = unsafe {
                    let hmon = MonitorFromWindow(ctx.tray_hwnd, MONITOR_DEFAULTTONEAREST);
                    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                        (mi.rcWork, mi.rcMonitor)
                    } else {
                        (
                            RECT {
                                left: 0,
                                top: 0,
                                right: 1920,
                                bottom: 1040,
                            },
                            RECT {
                                left: 0,
                                top: 0,
                                right: 1920,
                                bottom: 1080,
                            },
                        )
                    }
                };
                let r = ctx.widget_screen_rect;
                let anchor = crate::tray_anchor::Anchor {
                    icon: [r.left, r.top, r.right, r.bottom],
                    work: [work.left, work.top, work.right, work.bottom],
                    monitor: [mon.left, mon.top, mon.right, mon.bottom],
                    scale: ctx.dpi_scale,
                    overflow: None,
                    aside: None,
                };
                (ctx.on_open_panel)(anchor);
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_HOVER_OPEN => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_HOVER_OPEN);
                        }
                        if ctx.widget_hovered && !ctx.cfg.disable_hover_flyout {
                            ctx.open_flyout();
                        }
                    }
                    TIMER_LEAVE_CLOSE => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_LEAVE_CLOSE);
                        }
                        if !ctx.is_cursor_inside_widget_or_flyout() {
                            ctx.hide_flyout();
                        }
                    }
                    TIMER_MARQUEE => ctx.tick_marquee(),
                    TIMER_UIA_DEBOUNCE => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_UIA_DEBOUNCE);
                        }
                        if !ctx.cfg.enabled
                            || !alcor_core::qos::is_display_on()
                            || alcor_core::qos::is_fullscreen_active()
                        {
                            return Some(LRESULT(0));
                        }
                        let force = ctx.deferred_paint;
                        ctx.deferred_paint = false;
                        // Only reposition/repaint if taskbar bounds actually moved (or deferred update queued)
                        ctx.relayout_and_paint(force);
                    }
                    TIMER_RESTORE_RCLICK => unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_RESTORE_RCLICK);
                        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                        if (ex & WS_EX_TRANSPARENT.0 as isize) != 0 {
                            SetWindowLongPtrW(
                                hwnd,
                                GWL_EXSTYLE,
                                ex & !(WS_EX_TRANSPARENT.0 as isize),
                            );
                            let _ = SetWindowPos(
                                hwnd,
                                None,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE
                                    | SWP_NOSIZE
                                    | SWP_NOZORDER
                                    | SWP_NOACTIVATE
                                    | SWP_FRAMECHANGED,
                            );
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

unsafe extern "system" fn flyout_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = with_flyout_ctx(|ctx| -> Option<LRESULT> {
        match msg {
            MSG_FLYOUT_OPEN => {
                ctx.open_flyout();
                Some(LRESULT(0))
            }
            MSG_FLYOUT_HIDE => {
                ctx.hide_flyout();
                Some(LRESULT(0))
            }
            MSG_FLYOUT_REFRESH => {
                ctx.pull_inputs();
                if ctx.flyout_open {
                    ctx.paint_flyout(None);
                }
                Some(LRESULT(0))
            }
            MSG_FLYOUT_CLOSE => {
                ctx.finish_hide_flyout();
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_PAINT => {
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let (x, y) = unpack_xy(lparam);
                if ctx.seek_dragging {
                    if let Some([l, r]) = ctx.flyout_rects.seekbar_track {
                        if ctx.media.duration_ms > 0 {
                            let frac = ((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0);
                            ctx.seek_preview_ms =
                                Some((frac as f64 * ctx.media.duration_ms as f64).round() as u64);
                            ctx.paint_flyout(None);
                        }
                    }
                    return Some(LRESULT(0));
                }
                let hit = ctx.hit_test_flyout(x, y);
                let entered = !ctx.flyout_hovered;
                ctx.flyout_hovered = true;
                ctx.cancel_leave_close();
                if entered {
                    unsafe {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                if hit != ctx.flyout_hit_hover {
                    ctx.flyout_hit_hover = hit;
                    ctx.paint_flyout(None);
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                if ctx.seek_dragging {
                    return Some(LRESULT(0));
                }
                ctx.flyout_hovered = false;
                ctx.flyout_hit_hover = FlyoutHit::None;
                ctx.paint_flyout(None);
                ctx.schedule_leave_close();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = unpack_xy(lparam);
                let hit = ctx.hit_test_flyout(x, y);
                let active = ctx.media.is_active_unblocked();
                if hit == FlyoutHit::Seekbar
                    && active
                    && ctx.media.can_seek
                    && ctx.media.duration_ms > 0
                {
                    if let Some([l, r]) = ctx.flyout_rects.seekbar_track {
                        let frac = ((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0);
                        ctx.seek_dragging = true;
                        ctx.seek_preview_ms =
                            Some((frac as f64 * ctx.media.duration_ms as f64).round() as u64);
                        ctx.cancel_leave_close();
                        unsafe {
                            SetCapture(hwnd);
                        }
                        ctx.paint_flyout(None);
                    }
                }
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                if ctx.seek_dragging {
                    ctx.seek_dragging = false;
                    if let Some(ms) = ctx.seek_preview_ms.take() {
                        if ctx.media.is_active_unblocked() && ctx.media.can_seek {
                            ctx.smtc.send(MediaCommand::SeekToMs(ms));
                        }
                    }
                    ctx.paint_flyout(None);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = unpack_xy(lparam);
                let active = ctx.media.is_active_unblocked();
                if ctx.seek_dragging {
                    ctx.seek_dragging = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let target_ms = ctx
                        .flyout_rects
                        .seekbar_track
                        .filter(|_| active && ctx.media.duration_ms > 0)
                        .map(|[l, r]| {
                            let frac = ((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0);
                            (frac as f64 * ctx.media.duration_ms as f64).round() as u64
                        })
                        .or(ctx.seek_preview_ms);
                    ctx.seek_preview_ms = None;
                    if let Some(ms) = target_ms {
                        ctx.media.position_ms = ms;
                        ctx.media.last_timeline_update_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        ctx.smtc.send(MediaCommand::SeekToMs(ms));
                    }
                    ctx.paint_flyout(None);
                    return Some(LRESULT(0));
                }
                let hit = ctx.hit_test_flyout(x, y);
                match hit {
                    FlyoutHit::Prev if active && ctx.media.can_previous => {
                        ctx.smtc.send(MediaCommand::Previous);
                    }
                    FlyoutHit::PlayPause if active && ctx.media.can_play_pause => {
                        ctx.smtc.send(MediaCommand::PlayPause);
                    }
                    FlyoutHit::Next if active && ctx.media.can_next => {
                        ctx.smtc.send(MediaCommand::Next);
                    }
                    FlyoutHit::Repeat if active && ctx.media.can_repeat => {
                        ctx.smtc.send(MediaCommand::ToggleRepeat);
                    }
                    FlyoutHit::Shuffle if active && ctx.media.can_shuffle => {
                        ctx.smtc.send(MediaCommand::ToggleShuffle);
                    }
                    FlyoutHit::Seekbar
                        if active && ctx.media.can_seek && ctx.media.duration_ms > 0 =>
                    {
                        if let Some([l, r]) = ctx.flyout_rects.seekbar_track {
                            let frac = ((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0);
                            let target_ms =
                                (frac as f64 * ctx.media.duration_ms as f64).round() as u64;
                            ctx.media.position_ms = target_ms;
                            ctx.smtc.send(MediaCommand::SeekToMs(target_ms));
                            ctx.paint_flyout(None);
                        }
                    }
                    FlyoutHit::Seekbar => {
                        // Read-only seekbar (e.g. QQ Music does not support SMTC seek): ignore click cleanly
                    }
                    FlyoutHit::Body => {
                        if active && !ctx.cfg.disable_left_click_switch {
                            ctx.hide_flyout();
                            ctx.smtc.send(MediaCommand::ActivatePlayer);
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_SEEKBAR => {
                if !ctx.flyout_open || !ctx.media.is_playing || !alcor_core::qos::is_display_on() {
                    unsafe {
                        let _ = KillTimer(Some(ctx.flyout_hwnd), TIMER_SEEKBAR);
                    }
                } else if !ctx.seek_dragging {
                    ctx.paint_flyout(None);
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
