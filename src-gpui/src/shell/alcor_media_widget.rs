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
use alcor_app::settings::{AlcorMediaSettings, TaskbarPlace};
use alcor_media::smtc::{MediaCommand, MediaState, RepeatMode, SmtcController};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW, INFINITE,
    SetWaitableTimer, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEINPUT, ReleaseCapture, SendInput, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_LBUTTON,
};
use windows::Win32::UI::Input::Pointer::{GetPointerInfo, GetPointerType, POINTER_INFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, EVENT_OBJECT_CREATE, EVENT_OBJECT_LOCATIONCHANGE,
    FindWindowExW, FindWindowW, GA_ROOT, GW_CHILD, GWL_EXSTYLE, GWL_STYLE, GWLP_USERDATA,
    GetAncestor, GetCursorPos, GetMessageW, GetParent, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HWND_TOP, HWND_TOPMOST, IDC_ARROW, IsWindow, KillTimer, LoadCursorW,
    MA_NOACTIVATE, MSG, MSGFLT_ALLOW, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    OBJID_WINDOW, PA_NOACTIVATE, PM_REMOVE, POINTER_INPUT_TYPE, PT_TOUCH, PeekMessageW,
    PostMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassW, RegisterWindowMessageW, SW_HIDE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    WM_APP, WM_CAPTURECHANGED, WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_POINTERACTIVATE, WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERUP, WM_POINTERUPDATE,
    WM_QUIT, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW,
    WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// Live horizontal offset reach reported by the taskbar media widget so the
/// Components page offset slider renders the exact same full-display tick and
/// remaining-room caption as the Taskbar Monitor offset slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaOffsetReach {
    /// Actual taskbar side the player is currently placed on (`Start` or `Tray`).
    pub side: TaskbarPlace,
    /// Maximum logical-px offset before even the compact icon runs out of room.
    pub most: u16,
    /// Farthest logical-px offset at which the full (unshrunk, level 0) player
    /// still fits without progressive shrinking; `None` if even 0 px is tight.
    pub whole: Option<u16>,
}

/// Lock-free packed `MediaOffsetReach` (0 means not currently shown / unknown).
/// Bit layout:
/// - bit 0: valid (1)
/// - bit 1: side == Start
/// - bit 2: whole_present
/// - bits 16..32: most (u16)
/// - bits 32..48: whole (u16)
static MEDIA_OFFSET_REACH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn pack_offset_reach(r: MediaOffsetReach) -> u64 {
    let mut bits: u64 = 1;
    if r.side == TaskbarPlace::Start {
        bits |= 1 << 1;
    }
    if let Some(w) = r.whole {
        bits |= 1 << 2;
        bits |= u64::from(w) << 32;
    }
    bits |= u64::from(r.most) << 16;
    bits
}

fn unpack_offset_reach(bits: u64) -> Option<MediaOffsetReach> {
    if (bits & 1) == 0 {
        return None;
    }
    let side = if (bits & (1 << 1)) != 0 {
        TaskbarPlace::Start
    } else {
        TaskbarPlace::Tray
    };
    let whole = if (bits & (1 << 2)) != 0 {
        Some(((bits >> 32) & 0xFFFF) as u16)
    } else {
        None
    };
    let most = ((bits >> 16) & 0xFFFF) as u16;
    Some(MediaOffsetReach { side, most, whole })
}

/// Returns the current available horizontal offset reach (logical px) if known.
pub fn offset_reach() -> Option<MediaOffsetReach> {
    unpack_offset_reach(MEDIA_OFFSET_REACH.load(Ordering::Relaxed))
}

const MSG_REFRESH_STATE: u32 = WM_APP + 201;
const MSG_UPDATE_CONFIG: u32 = WM_APP + 202;
const MSG_CLOSE_WIDGET: u32 = WM_APP + 203;
const MSG_RELAYOUT_DEBOUNCED: u32 = WM_APP + 204;
const MSG_TASKBAR_CREATED: u32 = WM_APP + 205;
const MSG_WIDGET_DESTROYED: u32 = WM_APP + 206;
const MSG_FLYOUT_STATE_CHANGED: u32 = WM_APP + 207;
const MSG_FLYOUT_SCHEDULE_LEAVE: u32 = WM_APP + 208;
const MSG_FLYOUT_CANCEL_LEAVE: u32 = WM_APP + 209;
const MSG_DISPLAY_CHANGE: u32 = WM_APP + 210;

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
const TIMER_FULLSCREEN_WATCH: usize = 8;
const TIMER_TOUCH_LONGPRESS: usize = 9;
const TIMER_TOUCH_OUTSIDE_WATCH: usize = 10;
const MEDIA_TOUCH_LONGPRESS_MS: u32 = 500;
const MEDIA_TOUCH_SLOP_PX: i32 = 14;

#[derive(Clone, Copy)]
struct WidgetTouchState {
    pointer_id: u32,
    screen_down: POINT,
    hit: WidgetHit,
    moved: bool,
    long_pressed: bool,
}

fn media_touch_point(wparam: WPARAM, lparam: LPARAM) -> Option<(u32, POINT)> {
    let pid = (wparam.0 & 0xFFFF) as u32;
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
            x: (lparam.0 & 0xFFFF) as i16 as i32,
            y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
        }
    };
    Some((pid, pt))
}

const FULLSCREEN_WATCH_AC_MS: u32 = 800;
const FULLSCREEN_WATCH_DC_MS: u32 = 2000;
const SEEKBAR_TICK_AC_MS: u32 = 500;
const SEEKBAR_TICK_DC_MS: u32 = 1000;

const FLYOUT_ANIM_TICK_AC_MS: i32 = 8; // 125 Hz silky animation on AC
const FLYOUT_ANIM_TICK_DC_MS: i32 = 16; // 60 Hz power-saving animation on battery
const FLYOUT_ENTER_MS: f32 = 160.0;
const FLYOUT_EXIT_MS: f32 = 140.0;

const HOVER_OPEN_MS: u32 = 400;
const LEAVE_CLOSE_MS: u32 = 250;
const UIA_DEBOUNCE_MS: u32 = 250;
const MARQUEE_TICK_AC_MS: u32 = 16; // 60 FPS smooth scrolling on AC
const MARQUEE_TICK_DC_MS: u32 = 33; // 30 FPS low-power scrolling on battery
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
    let next = rect.map(|r| (host.0 as isize, [r.left, r.top, r.right, r.bottom]));
    let changed = {
        let mut guard = MEDIA_OCCUPIED_SPAN
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let changed = *guard != next;
        *guard = next;
        changed
    };
    if changed {
        super::nudge_taskbar_monitor();
    }
}

fn clear_occupied_rect() {
    let changed = {
        let mut guard = MEDIA_OCCUPIED_SPAN
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.take().is_some()
    };
    if changed {
        super::nudge_taskbar_monitor();
    }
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

fn is_taskbar_widgets_shown() -> bool {
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
    };
    static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // Match `shell/taskbar/flags.rs`: group policy `AllowNewsAndInterests == 0` disables Widgets.
    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let mut policy: u32 = 1;
        let mut size = std::mem::size_of::<u32>() as u32;
        let res = unsafe {
            RegGetValueW(
                hive,
                w!(r"Software\Policies\Microsoft\Dsh"),
                w!("AllowNewsAndInterests"),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut policy as *mut u32).cast()),
                Some(&mut size),
            )
        };
        if res.is_ok() && policy == 0 {
            return false;
        }
    }
    let mut val: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let res = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
            w!("TaskbarDa"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut val as *mut u32).cast()),
            Some(&mut size),
        )
    };
    let enabled = if res.is_ok() { val != 0 } else { true };
    if !enabled {
        return false;
    }
    *INSTALLED.get_or_init(|| {
        std::env::var_os("LOCALAPPDATA").is_some_and(|local| {
            std::path::Path::new(&local)
                .join("Packages")
                .read_dir()
                .is_ok_and(|mut packages| {
                    packages.any(|entry| {
                        entry.is_ok_and(|entry| {
                            entry
                                .file_name()
                                .to_string_lossy()
                                .starts_with("MicrosoftWindows.Client.WebExperience")
                        })
                    })
                })
        })
    })
}

/// Finds the actual leftmost visible edge of `TrayNotifyWnd` and its visible child controls
/// (overflow chevron, tray icons, quick settings, clock) so repeated fullscreen transitions
/// never leave a tray icon peeking under the media widget.
fn query_notify_left_edge(tray_hwnd: HWND, tray_rect: RECT, s: f32) -> Option<i32> {
    let notify_hwnd = unsafe {
        FindWindowExW(Some(tray_hwnd), None, w!("TrayNotifyWnd"), PCWSTR::null())
            .unwrap_or_default()
    };
    if notify_hwnd.0.is_null() {
        return Some(tray_rect.right - (180.0 * s) as i32);
    }
    let mut notify_rect = RECT::default();
    if unsafe { GetWindowRect(notify_hwnd, &mut notify_rect) }.is_err() {
        return Some(tray_rect.right - (180.0 * s) as i32);
    }
    let min_valid = tray_rect.left + (80.0 * s) as i32;
    // During early Explorer boot or mid-transition, TrayNotifyWnd can report (0,0,0,0).
    if notify_rect.left <= min_valid || notify_rect.right <= notify_rect.left {
        return None;
    }
    let mut left = notify_rect.left;
    let mut cur = unsafe { GetWindow(notify_hwnd, GW_CHILD) }.ok();
    let mut steps = 0usize;
    while let Some(child) = cur {
        if child.0.is_null() || steps >= 16 {
            break;
        }
        steps += 1;
        if unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(child).as_bool() } {
            let mut cr = RECT::default();
            if unsafe { GetWindowRect(child, &mut cr) }.is_ok()
                && cr.right > cr.left
                && cr.left >= min_valid
                && cr.left < left
            {
                left = cr.left;
            }
        }
        cur =
            unsafe { GetWindow(child, windows::Win32::UI::WindowsAndMessaging::GW_HWNDNEXT) }.ok();
    }
    Some(left)
}

/// Returns the first visible, overlapping non-Alcor sibling sitting in front of `widget`
/// inside `tray` (e.g. Explorer's `DesktopWindowContentBridge`), or `None` if unobstructed.
unsafe fn overlapping_shell_sibling_above(tray: HWND, widget: HWND) -> Option<HWND> {
    let mut my_rect = RECT::default();
    let has_rect = unsafe { GetWindowRect(widget, &mut my_rect) }.is_ok()
        && my_rect.right > my_rect.left
        && my_rect.bottom > my_rect.top;
    let mut cur = unsafe { GetWindow(tray, GW_CHILD) }.ok();
    let mut steps = 0usize;
    while let Some(child) = cur {
        if child == widget {
            return None;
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
            if !super::desk::utf16_matches_any(
                &cls[..n],
                &[b"AlcorTaskbarMonitor", b"AlcorMediaTaskbarWidget"],
            ) {
                let mut cr = RECT::default();
                let overlaps = !has_rect
                    || (unsafe { GetWindowRect(child, &mut cr) }.is_ok()
                        && cr.right > cr.left
                        && cr.bottom > cr.top
                        && cr.left < my_rect.right
                        && cr.right > my_rect.left
                        && cr.top < my_rect.bottom
                        && cr.bottom > my_rect.top);
                if overlaps {
                    return Some(child);
                }
            }
        }
        cur =
            unsafe { GetWindow(child, windows::Win32::UI::WindowsAndMessaging::GW_HWNDNEXT) }.ok();
    }
    None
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
    VolSlider,
    AudioDevice,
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
    vol_slider: Option<[f32; 4]>,
    vol_track: Option<[f32; 2]>,
    audio_device: Option<[f32; 4]>,
}

struct SharedState {
    config: Mutex<AlcorMediaSettings>,
    light_taskbar: AtomicBool,
    closed: AtomicBool,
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
            closed: AtomicBool::new(false),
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
        let should_clear_span = {
            let mut guard = self.shared.config.lock().unwrap_or_else(|e| e.into_inner());
            let clear = guard.place != cfg.place || !cfg.enabled;
            *guard = cfg;
            clear
        };
        if should_clear_span {
            // Clear stale span synchronously before returning so Taskbar Monitor can
            // immediately lay out on the vacated side without seeing a 1-frame collision.
            clear_occupied_rect();
        }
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

    pub fn notify_display_change(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    MSG_DISPLAY_CHANGE,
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
        self.shared.closed.store(true, Ordering::Release);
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
    flyout_touch_active: AtomicBool,
    flyout_last_touch_ms: std::sync::atomic::AtomicU64,
    closed: AtomicBool,
    inputs: Mutex<FlyoutInputs>,
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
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
    is_secondary_tray: bool,
    on_fallback_tray: bool,
    widget_hwnd: HWND,
    flyout_bridge: Arc<FlyoutBridge>,
    flyout_spawned: bool,
    boot_settle_until: Option<Instant>,
    boot_timer_ms: u32,
    boot_attach_tries: u8,
    taskbar_centered: Option<bool>,
    taskbar_widgets: Option<bool>,
    deferred_relayout: bool,
    deferred_display_change: bool,
    fullscreen_watch_armed: bool,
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
    z_guard: super::desk::TopmostGuard,
    widget_touch: Option<WidgetTouchState>,
    widget_mouse_down_hit: Option<WidgetHit>,
    flyout_touch_opened: bool,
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
    vol_dragging: bool,
    touch_pointer_id: Option<u32>,
    touch_down_hit: Option<(FlyoutHit, POINT, bool)>,
    mouse_down_hit: Option<FlyoutHit>,
    audio: super::alcor_audio_ctrl::AudioFlyoutState,
    flyout_w: i32,
    flyout_h: i32,
    flyout_dcomp: Option<DCompSurface>,
    flyout_canvas: Option<Canvas>,
    flyout_glow_cache: Option<(u64, Rgb)>,
    flyout_scratch: Vec<u8>,
    flyout_anim_phase: u8, // 0=hidden, 1=entering, 2=visible, 3=exiting
    flyout_anim_start: Instant,
    flyout_base_x: i32,
    flyout_base_y: i32,
    flyout_slide_dir: i32,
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
    let Some(painter) = Painter::new(12, "", 0) else {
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
        vol_dragging: false,
        touch_pointer_id: None,
        touch_down_hit: None,
        mouse_down_hit: None,
        audio: super::alcor_audio_ctrl::AudioFlyoutState::default(),
        flyout_w: 340,
        flyout_h: 156,
        flyout_dcomp: None,
        flyout_canvas: None,
        flyout_glow_cache: None,
        flyout_scratch: Vec::new(),
        flyout_anim_phase: 0,
        flyout_anim_start: Instant::now(),
        flyout_base_x: 0,
        flyout_base_y: 0,
        flyout_slide_dir: 1,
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

    if !bridge.closed.load(Ordering::Acquire) {
        let mut msg = MSG::default();
        let handles = [anim_timer];
        'flyout_loop: loop {
            if bridge.closed.load(Ordering::Acquire) {
                break 'flyout_loop;
            }
            let mut drained = 0u32;
            unsafe {
                while drained < 64 && PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    drained += 1;
                    if msg.message == WM_QUIT {
                        break 'flyout_loop;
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
                    ctx.tick_flyout_anim();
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
                unsafe {
                    MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                }
            };
            if wait_res == WAIT_OBJECT_0 {
                ctx.tick_flyout_anim();
            }
        }
    }

    bridge.flyout_hwnd.store(0, Ordering::Release);
    bridge.flyout_open.store(false, Ordering::Release);
    ctx.flyout_dcomp = None;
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
    let Some(painter) = Painter::new(12, "", 0) else {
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
        flyout_touch_active: AtomicBool::new(false),
        flyout_last_touch_ms: std::sync::atomic::AtomicU64::new(0),
        closed: AtomicBool::new(false),
        inputs: Mutex::new(FlyoutInputs {
            media: initial_media.clone(),
            cfg: initial_cfg.clone(),
            light_taskbar: initial_light,
            widget_screen_rect: RECT::default(),
            tray_hwnd_raw: 0,
            dpi_scale: 1.0,
        }),
    });

    let flyout_spawned = initial_cfg.enabled;
    if flyout_spawned {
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
        is_secondary_tray: false,
        on_fallback_tray: false,
        widget_hwnd: HWND::default(),
        flyout_bridge: flyout_bridge.clone(),
        flyout_spawned,
        boot_settle_until: None,
        boot_timer_ms: 0,
        boot_attach_tries: 0,
        taskbar_centered: None,
        taskbar_widgets: None,
        deferred_relayout: false,
        deferred_display_change: false,
        fullscreen_watch_armed: false,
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
        z_guard: super::desk::TopmostGuard::new(),
        widget_touch: None,
        widget_mouse_down_hit: None,
        flyout_touch_opened: false,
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

    if !ctx.shared.closed.load(Ordering::Acquire) {
        if ctx.cfg.enabled {
            ctx.attach_to_taskbar();
            ctx.relayout_and_paint(true);
        }

        // Pure event-driven message loop: zero periodic health timers when idle!
        let mut msg = MSG::default();
        unsafe {
            while !ctx.shared.closed.load(Ordering::Acquire)
                && GetMessageW(&mut msg, None, 0, 0).as_bool()
            {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    ctx.shutting_down = true;
    ctx.stop_boot_attach_timer();
    ctx.stop_fullscreen_watch();
    ctx.uninstall_win_event_hook();
    flyout_bridge.closed.store(true, Ordering::Release);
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
            if super::desk::utf16_eq_ascii(&cls[..n], b"AlcorTaskbarMonitor") {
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

    /// Arms a lightweight watch timer ONLY when a relayout or display change was deferred
    /// during active fullscreen gaming while the display is ON. When the display is off,
    /// keeps zero timers armed and relies on the display-wake notification to relayout.
    fn arm_fullscreen_watch(&mut self) {
        self.deferred_relayout = true;
        if !alcor_core::qos::is_display_on() || alcor_core::qos::is_session_locked() {
            self.stop_fullscreen_watch();
            return;
        }
        if !self.fullscreen_watch_armed && !self.control_hwnd.0.is_null() {
            self.fullscreen_watch_armed = true;
            let interval = if alcor_core::qos::is_on_ac_power() {
                FULLSCREEN_WATCH_AC_MS
            } else {
                FULLSCREEN_WATCH_DC_MS
            };
            unsafe {
                SetTimer(
                    Some(self.control_hwnd),
                    TIMER_FULLSCREEN_WATCH,
                    interval,
                    None,
                );
            }
        }
    }

    fn stop_fullscreen_watch(&mut self) {
        if self.fullscreen_watch_armed {
            self.fullscreen_watch_armed = false;
            if !self.control_hwnd.0.is_null() {
                unsafe {
                    let _ = KillTimer(Some(self.control_hwnd), TIMER_FULLSCREEN_WATCH);
                }
            }
        }
    }

    fn ensure_widget_window(&mut self, tray: HWND) -> bool {
        if !self.widget_hwnd.0.is_null() && unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() } {
            if unsafe { GetParent(self.widget_hwnd).ok() } == Some(tray) {
                unsafe {
                    let style = GetWindowLongPtrW(self.widget_hwnd, GWL_STYLE);
                    let desired = (style & !(WS_POPUP.0 as isize))
                        | (WS_CHILD.0 as isize)
                        | (WS_CLIPSIBLINGS.0 as isize);
                    if desired != style {
                        SetWindowLongPtrW(self.widget_hwnd, GWL_STYLE, desired);
                    }
                }
                return true;
            }
            // Migrating to a different taskbar HWND: destroy and recreate cleanly instead of
            // cross-thread SetParent, releasing cached GDI layered surface first.
            let old = std::mem::take(&mut self.widget_hwnd);
            WIDGET_HWND_GLOBAL.store(0, Ordering::Release);
            self.widget_surface.release();
            self.widget_visible = false;
            self.widget_touch = None;
            self.widget_mouse_down_hit = None;
            unsafe {
                let _ = DestroyWindow(old);
            }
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
        // Detach implicit thread input queue attachment with Explorer's taskbar thread so
        // elevated Alcor never causes UIPI to block non-elevated SendInput on the taskbar.
        unsafe {
            let ours = windows::Win32::System::Threading::GetCurrentThreadId();
            let theirs = GetWindowThreadProcessId(tray, None);
            if theirs != 0 && theirs != ours {
                let _ = windows::Win32::System::Threading::AttachThreadInput(ours, theirs, false);
            }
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
        let (tray, is_secondary, is_fallback) = find_target_taskbar(&self.cfg.display);
        self.is_secondary_tray = is_secondary;
        self.on_fallback_tray = is_fallback;
        if tray.0.is_null() || !unsafe { IsWindow(Some(tray)).as_bool() } {
            self.tray_hwnd = HWND::default();
            TRAY_HWND_GLOBAL.store(0, Ordering::Release);
            if self.cfg.enabled
                && alcor_core::qos::is_display_on()
                && !alcor_core::qos::is_session_locked()
            {
                self.boot_attach_tries = self.boot_attach_tries.saturating_add(1);
                let interval = if self.boot_attach_tries >= 20 {
                    2000
                } else {
                    BOOT_ATTACH_FAST_MS
                };
                self.arm_boot_attach_timer(interval);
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
            if self.cfg.enabled
                && alcor_core::qos::is_display_on()
                && !alcor_core::qos::is_session_locked()
            {
                self.boot_attach_tries = self.boot_attach_tries.saturating_add(1);
                let interval = if self.boot_attach_tries >= 20 {
                    2000
                } else {
                    BOOT_ATTACH_FAST_MS
                };
                self.arm_boot_attach_timer(interval);
            }
            return;
        }
        if !self.ensure_widget_window(tray) {
            if self.cfg.enabled
                && alcor_core::qos::is_display_on()
                && !alcor_core::qos::is_session_locked()
            {
                self.boot_attach_tries = self.boot_attach_tries.saturating_add(1);
                let interval = if self.boot_attach_tries >= 20 {
                    2000
                } else {
                    BOOT_ATTACH_FAST_MS
                };
                self.arm_boot_attach_timer(interval);
            }
            return;
        }
        self.boot_attach_tries = 0;
        self.tray_hwnd = tray;
        TRAY_HWND_GLOBAL.store(tray.0 as isize, Ordering::Release);
        unsafe {
            let dpi = GetDpiForWindow(tray);
            self.dpi_scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };

            let mut pid = 0u32;
            let tray_tid = GetWindowThreadProcessId(tray, Some(&mut pid));
            self.explorer_pid = pid;
            if pid != 0 {
                // Strictly lock SetWinEventHook to the taskbar thread (not all explorer.exe threads)
                // so File Explorer windows never flood cross-process WinEvents into this worker.
                let hook = SetWinEventHook(
                    EVENT_OBJECT_CREATE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    None,
                    Some(explorer_win_event_proc),
                    pid,
                    tray_tid,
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
            if self.is_secondary_tray && offset_from_left <= (8.0 * self.dpi_scale).round() as i32 {
                // Windows 11 26H2 leaves the hidden legacy `Start` proxy at `tray_rect.left` on
                // secondary taskbars even when buttons are centered around `tray_w / 2`.
                let half = ((tray_w as f32) * 0.14).max(72.0 * self.dpi_scale).round() as i32;
                return (tray_rect.left + tray_w / 2 + half).min(notify_left);
            }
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
            self.marquee_start = None;
            MEDIA_OFFSET_REACH.store(0, Ordering::Relaxed);
            if !self.widget_hwnd.0.is_null()
                && unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() }
            {
                unsafe {
                    let _ = KillTimer(Some(self.widget_hwnd), TIMER_MARQUEE);
                    let _ = KillTimer(Some(self.widget_hwnd), TIMER_HOVER_OPEN);
                }
                if self.widget_visible {
                    self.widget_visible = false;
                    unsafe {
                        let _ = ShowWindow(self.widget_hwnd, SW_HIDE);
                    }
                }
            } else {
                self.widget_visible = false;
            }
            set_occupied_rect(self.tray_hwnd, None);
            if !self.cfg.enabled {
                self.stop_boot_attach_timer();
                self.stop_fullscreen_watch();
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
        // Vertical taskbars are unsupported for horizontal media strips: hide cleanly with 0 timer wakeups.
        if tray_h > tray_w {
            self.stop_boot_attach_timer();
            self.hide_flyout();
            if self.widget_visible && !self.widget_hwnd.0.is_null() {
                unsafe {
                    let _ = ShowWindow(self.widget_hwnd, SW_HIDE);
                }
                self.widget_visible = false;
                set_occupied_rect(self.tray_hwnd, None);
            }
            return;
        }
        if tray_w < 200 || tray_h < 24 {
            self.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
            return;
        }
        let tray_h = tray_h.max(32);
        let dpi = unsafe { GetDpiForWindow(self.tray_hwnd) };
        self.dpi_scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
        let s = self.dpi_scale;

        let notify_left = if self.is_secondary_tray {
            tray_rect.right - (84.0 * s).round() as i32
        } else {
            let Some(edge) = query_notify_left_edge(self.tray_hwnd, tray_rect, s) else {
                self.arm_boot_attach_timer(BOOT_ATTACH_FAST_MS);
                return;
            };
            edge
        };

        let centered = *self
            .taskbar_centered
            .get_or_insert_with(is_taskbar_centered);
        // Windows 11 renders the Weather/Widgets button on BOTH primary and secondary centered
        // taskbars whenever Widgets is enabled; reserve its width on every horizontal taskbar.
        let widgets_shown = *self
            .taskbar_widgets
            .get_or_insert_with(is_taskbar_widgets_shown);
        let safety_gap = (10.0 * s).round() as i32;
        let place_left = self.cfg.place == TaskbarPlace::Start && centered;
        let user_offset_logical = self.cfg.offsets.of(self.cfg.place);
        let user_offset_px = (f32::from(user_offset_logical) * s).round() as i32;

        let (raw_avail, available_w, left_anchor_x) = if place_left {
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
            let widgets_reserve = if widgets_shown {
                (160.0 * s).round() as i32
            } else {
                0
            };
            let base_origin = tray_rect.left + safety_gap + widgets_reserve;
            let raw = if start_valid {
                let offset_from_left = start_rect.left - tray_rect.left;
                let left_limit =
                    if self.is_secondary_tray && offset_from_left <= (8.0 * s).round() as i32 {
                        let half = ((tray_w as f32) * 0.14).max(72.0 * s).round() as i32;
                        tray_rect.left + tray_w / 2 - half
                    } else {
                        start_rect.left
                    };
                (left_limit - safety_gap - base_origin).max(0)
            } else {
                // Explorer has not finished relocating `Start` onto this monitor yet:
                // wait cleanly for the settle timer instead of overlapping taskbar buttons.
                0
            };
            let min_compact = self.desired_width_for_level(4, s);
            let clamped_off = user_offset_px.clamp(0, (raw - min_compact).max(0));
            let avail = (raw - clamped_off).max(0);
            (raw, avail, Some(base_origin + clamped_off))
        } else {
            let center_right = self.query_center_buttons_right_edge(tray_rect, notify_left);
            let max_left_room = (notify_left - tray_rect.left - safety_gap * 2).max(0);
            let raw = ((notify_left - safety_gap) - (center_right + safety_gap))
                .min(max_left_room)
                .max(0);
            let min_compact = self.desired_width_for_level(4, s);
            let clamped_off = user_offset_px.clamp(0, (raw - min_compact).max(0));
            let avail = (raw - clamped_off).max(0);
            (raw, avail, None)
        };
        let raw_logical = (raw_avail as f32 / s).round().max(0.0) as u32;
        let min_compact_logical = (self.desired_width_for_level(4, s) as f32 / s)
            .round()
            .max(0.0) as u32;
        let full_logical = (self.desired_width_for_level(0, s) as f32 / s)
            .round()
            .max(0.0) as u32;
        let max_cap = u32::from(alcor_app::settings::MAX_TASKBAR_OFFSET);
        let reach_most = raw_logical.saturating_sub(min_compact_logical).min(max_cap) as u16;
        let reach_whole = raw_logical
            .checked_sub(full_logical)
            .map(|v| v.min(max_cap) as u16);
        let effective_side = if place_left {
            TaskbarPlace::Start
        } else {
            TaskbarPlace::Tray
        };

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
        MEDIA_OFFSET_REACH.store(
            pack_offset_reach(MediaOffsetReach {
                side: effective_side,
                most: reach_most,
                whole: reach_whole,
            }),
            Ordering::Relaxed,
        );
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

        let screen_left = if let Some(origin) = left_anchor_x {
            origin.min((tray_rect.right - safety_gap - widget_w).max(tray_rect.left + safety_gap))
        } else {
            let min_compact = self.desired_width_for_level(4, s);
            let clamped_off = user_offset_px.clamp(0, (raw_avail - min_compact).max(0));
            let screen_right = notify_left - safety_gap - clamped_off;
            (screen_right - widget_w).max(tray_rect.left + safety_gap)
        };
        let screen_top = tray_rect.top + (tray_h - widget_h) / 2;

        let new_rect = RECT {
            left: screen_left,
            top: screen_top,
            right: screen_left + widget_w,
            bottom: screen_top + widget_h,
        };
        // Compare against BOTH cached state and real Win32 window rect so silent Explorer
        // coordinate shifts after fullscreen resolution/DPI switches are always corrected.
        let mut actual_rect = RECT::default();
        let actual_matches = unsafe { GetWindowRect(self.widget_hwnd, &mut actual_rect) }.is_ok()
            && actual_rect.left == new_rect.left
            && actual_rect.top == new_rect.top
            && actual_rect.right == new_rect.right
            && actual_rect.bottom == new_rect.bottom;
        let geom_changed = !self.widget_visible
            || !actual_matches
            || self.shrink_level != chosen_level
            || self.widget_w != widget_w
            || self.widget_h != widget_h
            || self.widget_screen_rect.left != new_rect.left
            || self.widget_screen_rect.top != new_rect.top
            || self.widget_screen_rect.right != new_rect.right
            || self.widget_screen_rect.bottom != new_rect.bottom;

        if geom_changed {
            self.z_guard.reset();
        }
        let now = Instant::now();
        self.z_guard.prune_unbeatable(|raw| {
            let h = HWND(raw as *mut _);
            unsafe {
                IsWindow(Some(h)).as_bool()
                    && windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(h).as_bool()
            }
        });
        let blocker = unsafe { overlapping_shell_sibling_above(self.tray_hwnd, self.widget_hwnd) };
        let need_raise = blocker.is_some_and(|b| {
            let b_raw = b.0 as isize;
            !self.z_guard.is_unbeatable(b_raw) && !self.z_guard.in_ping_pong_cooldown(b_raw, now)
        });
        if !geom_changed && !force_paint && !need_raise {
            return;
        }

        let was_visible = self.widget_visible
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.widget_hwnd).as_bool()
            };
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
                let mut flags = SWP_NOACTIVATE;
                if !was_visible {
                    flags |= SWP_SHOWWINDOW;
                }
                let insert_after = if !was_visible || need_raise {
                    Some(HWND_TOP)
                } else {
                    flags |= SWP_NOZORDER;
                    None
                };
                let _ = SetWindowPos(
                    self.widget_hwnd,
                    insert_after,
                    pt.x,
                    pt.y,
                    widget_w,
                    widget_h,
                    flags,
                );
            }
        } else if need_raise {
            unsafe {
                let mut flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                if !was_visible {
                    flags |= SWP_SHOWWINDOW;
                }
                let _ = SetWindowPos(self.widget_hwnd, Some(HWND_TOP), 0, 0, 0, 0, flags);
            }
        }
        if let Some(b) = blocker
            && (geom_changed || need_raise)
        {
            let b_raw = b.0 as isize;
            if unsafe { overlapping_shell_sibling_above(self.tray_hwnd, self.widget_hwnd) }
                == Some(b)
            {
                self.z_guard.mark_unbeatable(b_raw);
            } else {
                self.z_guard.record_success(b_raw, now);
            }
        }
        if geom_changed || force_paint {
            self.paint_widget();
        }
    }

    fn paint_widget(&mut self) {
        if !self.widget_visible
            || self.widget_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.widget_hwnd)).as_bool() }
        {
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
                    let scrolling =
                        overflow > 2.0 && self.marquee_start.is_some() && self.marquee_offset > 0.5;
                    if scrolling {
                        let shift = self.marquee_offset.min(overflow);
                        let fade_l = if shift > 1.0 { 12.0 * s } else { 0.0 };
                        let fade_r = if (overflow - shift) > 1.0 {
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
                    } else {
                        let fitted = fit_text_with_ellipsis(
                            &self.painter,
                            title_str,
                            title_sz,
                            true,
                            text_w,
                        );
                        canvas.draw_text_clipped(
                            &self.painter,
                            fitted.as_ref(),
                            title_sz,
                            true,
                            [cursor_x, title_y],
                            [cursor_x, 0.0, text_right, h as f32],
                            0.0,
                            0.0,
                            ink,
                            if active { 0.96 } else { 0.68 },
                        );
                    }
                }
                if let Some(artist) = artist_str {
                    let y = if two_lines {
                        artist_y
                    } else {
                        h as f32 * 0.5 + self.painter.cap_height(artist_sz) * 0.45
                    };
                    let fitted =
                        fit_text_with_ellipsis(&self.painter, artist, artist_sz, false, text_w);
                    canvas.draw_text_clipped(
                        &self.painter,
                        fitted.as_ref(),
                        artist_sz,
                        false,
                        [cursor_x, y],
                        [cursor_x, 0.0, text_right, h as f32],
                        0.0,
                        0.0,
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
        let tray_hmon = if !self.tray_hwnd.0.is_null() {
            unsafe { MonitorFromWindow(self.tray_hwnd, MONITOR_DEFAULTTONEAREST) }.0 as isize
        } else {
            0
        };
        if !alcor_core::qos::is_display_on()
            || alcor_core::qos::is_session_locked()
            || alcor_core::qos::is_fullscreen_on_monitor(tray_hmon)
        {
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
        self.flyout_touch_opened = false;
        if !self.widget_hwnd.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.widget_hwnd), TIMER_TOUCH_OUTSIDE_WATCH);
            }
        }
        if self.flyout_bridge.flyout_open.load(Ordering::Acquire) {
            self.flyout_bridge.post_to_flyout(MSG_FLYOUT_HIDE);
        }
    }

    fn open_quick_panel(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.widget_hwnd), TIMER_HOVER_OPEN);
        }
        self.hide_flyout();
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (work, mon) = unsafe {
            let hmon = MonitorFromWindow(self.tray_hwnd, MONITOR_DEFAULTTONEAREST);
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
        let r = self.widget_screen_rect;
        let anchor = crate::tray_anchor::Anchor {
            icon: [r.left, r.top, r.right, r.bottom],
            work: [work.left, work.top, work.right, work.bottom],
            monitor: [mon.left, mon.top, mon.right, mon.bottom],
            scale: self.dpi_scale,
            overflow: None,
            aside: None,
        };
        (self.on_open_panel)(anchor);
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
        // Pull fresh timeline + on-demand per-app Core Audio state ONLY when flyout opens (zero idle cost).
        self.media = self.smtc.snapshot();
        let active = self.media.is_active_unblocked();
        self.audio = super::alcor_audio_ctrl::query_audio_state(
            active,
            &self.media.app_id,
            &self.media.app_display_name,
        );
        alcor_media::smtc::set_timeline_notify(true);
        self.smtc.send(MediaCommand::SyncTimeline);
        let s = self.dpi_scale;
        let w = (340.0 * s).round() as i32;
        let h = if self.cfg.seekbar_enabled {
            (226.0 * s).round() as i32
        } else {
            (190.0 * s).round() as i32
        };
        let prev_w = self.flyout_w;
        let prev_h = self.flyout_h;
        self.flyout_w = w;
        self.flyout_h = h;
        if prev_w != w || prev_h != h {
            self.flyout_dcomp = None;
        }

        let light = self.light_taskbar;
        // Align media hover card with Taskbar Monitor's crisp solid surface (zero DWM acrylic cost).
        apply_win11_acrylic_popup(self.flyout_hwnd, !light, false);

        // Position centered over taskbar widget with 10 DIP gap above taskbar, clamped to work area
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let tray_hmon = unsafe {
            let h = HWND(self.tray_hwnd_raw as *mut _);
            MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)
        };
        let (mon, work) = unsafe {
            if GetMonitorInfoW(tray_hmon, &mut mi).as_bool() {
                (mi.rcMonitor, mi.rcWork)
            } else {
                let r = RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                };
                (r, RECT { bottom: 1040, ..r })
            }
        };
        let center_x = (self.widget_screen_rect.left + self.widget_screen_rect.right) / 2;
        let gap = (10.0 * s).round() as i32;
        let min_x = mon.left + gap;
        let max_x = (mon.right - w - gap).max(min_x);
        let x = (center_x - w / 2).clamp(min_x, max_x);
        // Anchor directly adjacent to the live widget rect so BOTH Auto-Hide taskbars
        // (where rcWork == rcMonitor) and top-docked taskbars never overlap or misplace the flyout.
        let mon_mid_y = (mon.top + mon.bottom) / 2;
        let widget_valid_y = self.widget_screen_rect.bottom > self.widget_screen_rect.top;
        let top_docked = widget_valid_y && self.widget_screen_rect.top < mon_mid_y;
        let y = if top_docked {
            // Top-docked taskbar: place flyout below the widget.
            (self.widget_screen_rect.bottom + gap).min((mon.bottom - h - gap).max(mon.top + gap))
        } else if widget_valid_y {
            // Bottom-docked taskbar (standard or Auto-Hide): place directly above widget top edge.
            (self.widget_screen_rect.top - h - gap).max(mon.top + gap)
        } else {
            (work.bottom - h - gap).max(work.top + gap)
        };
        let slide_dir = if top_docked { -1 } else { 1 };
        let slide = (12.0 * s).round() as i32 * slide_dir;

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
        self.flyout_slide_dir = slide_dir;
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
            // Seekbar timer runs ONLY while the flyout is open, media is playing, AND duration is known (zero idle ticks)
            if self.cfg.seekbar_enabled && self.media.is_playing && self.media.duration_ms > 0 {
                let seek_ms = if alcor_core::qos::is_on_ac_power() {
                    SEEKBAR_TICK_AC_MS
                } else {
                    SEEKBAR_TICK_DC_MS
                };
                SetTimer(Some(self.flyout_hwnd), TIMER_SEEKBAR, seek_ms, None);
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
        self.bridge
            .flyout_touch_active
            .store(false, Ordering::Release);
        self.flyout_anim_phase = 0;
        self.touch_pointer_id = None;
        self.touch_down_hit = None;
        self.mouse_down_hit = None;
        self.vol_dragging = false;
        self.seek_dragging = false;
        self.seek_preview_ms = None;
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
        let slide = (12.0 * self.dpi_scale).round() as i32 * self.flyout_slide_dir;
        match self.flyout_anim_phase {
            1 => {
                let t = (self.flyout_anim_start.elapsed().as_secs_f32() * 1000.0) / FLYOUT_ENTER_MS;
                let inv = 1.0 - t.clamp(0.0, 1.0);
                let e = 1.0 - inv * inv * inv;
                let dy = ((1.0 - e) * slide as f32).round() as i32;
                let mut device_lost = false;
                if let (Some(dcomp), Some(c)) = (&mut self.flyout_dcomp, &self.flyout_canvas) {
                    c.to_bgra_bytes_alpha_into(&mut self.flyout_scratch, false, e);
                    if !dcomp.present(self.flyout_w, self.flyout_h, &self.flyout_scratch) {
                        device_lost = true;
                    }
                }
                if device_lost {
                    self.flyout_dcomp = None;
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
                let mut device_lost = false;
                if let (Some(dcomp), Some(c)) = (&mut self.flyout_dcomp, &self.flyout_canvas) {
                    c.to_bgra_bytes_alpha_into(&mut self.flyout_scratch, false, alpha);
                    if !dcomp.present(self.flyout_w, self.flyout_h, &self.flyout_scratch) {
                        device_lost = true;
                    }
                }
                if device_lost {
                    self.flyout_dcomp = None;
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
        let mut canvas = self.flyout_canvas.take().unwrap_or_else(Canvas::empty);
        canvas.reset(w, h);

        let rect = [0.0, 0.0, w as f32, h as f32];
        // Solid surface matching Taskbar Monitor's hover card (#FAFAFC light / #282930 dark).
        let base_rgb = if light {
            rgb_hex(0xFAFAFC)
        } else {
            rgb_hex(0x282930)
        };
        canvas.fill_rounded_rect(rect, 0.0, base_rgb, 1.0);

        // Subtle album-art ambient glow (cached per track revision so hover/seek/volume
        // repaints never re-scan artwork pixels).
        if active {
            if let Some(ref bmp) = self.media.artwork {
                let rev = self.media.track_revision;
                let glow = match self.flyout_glow_cache {
                    Some((cached_rev, rgb)) if cached_rev == rev => rgb,
                    _ => {
                        let rgb = average_artwork_rgb(bmp);
                        self.flyout_glow_cache = Some((rev, rgb));
                        rgb
                    }
                };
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

        // Reserve player badge width FIRST so title NEVER overlaps with player badge,
        // and keep the app name crisp (no blur/fade) while prioritizing fading the song title!
        let mut title_right = r_right;
        if self.cfg.player_info_enabled && active && !self.media.app_display_name.is_empty() {
            let max_badge_w = (r_right - rx - 76.0 * s).max(48.0 * s);
            let mut app_text = self.media.app_display_name.clone();
            let mut raw_w = self.painter.measure_text(&app_text, badge_sz, false) as f32;
            let inner_pad = 6.0 * s;
            if raw_w + inner_pad * 2.0 > max_badge_w {
                let mut chars: Vec<char> = app_text.chars().collect();
                while chars.len() > 2 {
                    chars.pop();
                    let candidate: String = chars.iter().collect::<String>() + "…";
                    let cw = self.painter.measure_text(&candidate, badge_sz, false) as f32;
                    if cw + inner_pad * 2.0 <= max_badge_w {
                        app_text = candidate;
                        raw_w = cw;
                        break;
                    }
                }
            }
            let badge_w = (raw_w + inner_pad * 2.0).min(max_badge_w);
            let px = (r_right - badge_w).max(rx + 68.0 * s);
            if r_right - px >= 28.0 * s {
                canvas.fill_rounded_rect(
                    [px, pad, r_right, pad + 18.0 * s],
                    4.0 * s,
                    ink,
                    if light { 0.08 } else { 0.12 },
                );
                canvas.draw_text_clipped(
                    &self.painter,
                    &app_text,
                    badge_sz,
                    false,
                    [px + inner_pad, pad + 13.0 * s],
                    [px + 2.0 * s, pad, r_right - 2.0 * s, pad + 18.0 * s],
                    0.0,
                    0.0,
                    ink,
                    0.78,
                );
                title_right = (px - 8.0 * s).max(rx + 40.0 * s);
            }
        }

        let title_avail = (title_right - rx).max(0.0);
        let title_fitted =
            fit_text_with_ellipsis(&self.painter, title_str, title_sz, true, title_avail);
        canvas.draw_text_clipped(
            &self.painter,
            title_fitted.as_ref(),
            title_sz,
            true,
            [rx, pad + 16.0 * s],
            [rx, pad, title_right, pad + 26.0 * s],
            0.0,
            0.0,
            ink,
            0.96,
        );
        let artist_avail = (r_right - rx).max(0.0);
        let artist_fitted =
            fit_text_with_ellipsis(&self.painter, artist_str, artist_sz, false, artist_avail);
        canvas.draw_text_clipped(
            &self.painter,
            artist_fitted.as_ref(),
            artist_sz,
            false,
            [rx, pad + 35.0 * s],
            [rx, pad + 20.0 * s, r_right, pad + 44.0 * s],
            0.0,
            0.0,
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
            let sy = h as f32 - 88.0 * s;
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

        // Bottom 2-row stacked Core Audio section:
        // Row 1: Per-app Media Volume (strictly dimmed & disabled when idle or unmatched)
        // Row 2: Output Device selector pill (full width so complete device name displays cleanly)
        {
            let div_y = h as f32 - 70.0 * s;
            let vol_y = h as f32 - 50.0 * s;
            let dev_y = h as f32 - 21.0 * s;
            canvas.fill_rounded_rect(
                [pad, div_y, w as f32 - pad, div_y + 1.0 * s],
                0.5,
                ink,
                if light { 0.08 } else { 0.10 },
            );

            let audio_sz = (11.0 * s).round() as i32;
            let vol_ok = active && self.audio.media_vol_available;
            let vol_label = alcor_core::i18n::text("components.alcor.media.audioVolume");
            let dev_label = alcor_core::i18n::text("components.alcor.media.audioOutput");
            let vol_tw = self.painter.measure_text(&vol_label, audio_sz, false) as f32;
            let dev_tw = self.painter.measure_text(&dev_label, audio_sz, false) as f32;
            let col_w = vol_tw.max(dev_tw).max(46.0 * s) + 8.0 * s;

            // --- Row 1: Media Volume (plain label aligned cleanly with Output Device below) ---
            canvas.draw_text(
                &self.painter,
                &vol_label,
                audio_sz,
                false,
                [pad, vol_y + 4.0 * s],
                ink,
                if vol_ok { 0.86 } else { 0.36 },
            );

            let shown_pct = if self.audio.media_muted {
                0
            } else {
                self.audio.media_vol_pct.min(100)
            };
            let pct_str = if vol_ok {
                format!("{shown_pct}%")
            } else {
                "--".to_string()
            };
            let pct_tw = self.painter.measure_text(&pct_str, audio_sz, false) as f32;
            let pct_w = 34.0 * s;
            let pct_x = w as f32 - pad - pct_w;
            canvas.draw_text(
                &self.painter,
                &pct_str,
                audio_sz,
                false,
                [pct_x + (pct_w - pct_tw), vol_y + 4.0 * s],
                ink,
                if vol_ok { 0.82 } else { 0.34 },
            );

            let v_l = pad + col_w + 6.0 * s;
            let v_r = pct_x - 8.0 * s;
            if v_r > v_l + 24.0 * s {
                let bh = 4.0 * s;
                if vol_ok {
                    self.flyout_rects.vol_slider = Some([
                        v_l - 6.0 * s,
                        vol_y - 11.0 * s,
                        v_r + 6.0 * s,
                        vol_y + 11.0 * s,
                    ]);
                    self.flyout_rects.vol_track = Some([v_l, v_r]);
                } else {
                    self.flyout_rects.vol_slider = None;
                    self.flyout_rects.vol_track = None;
                }
                canvas.fill_rounded_rect(
                    [v_l, vol_y - bh * 0.5, v_r, vol_y + bh * 0.5],
                    bh * 0.5,
                    ink,
                    if !vol_ok {
                        if light { 0.10 } else { 0.12 }
                    } else if light {
                        0.16
                    } else {
                        0.22
                    },
                );
                if vol_ok {
                    let frac = if self.audio.media_muted {
                        0.0
                    } else {
                        f32::from(self.audio.media_vol_pct.min(100)) / 100.0
                    };
                    let fx = v_l + (v_r - v_l) * frac;
                    if fx > v_l {
                        canvas.fill_rounded_rect(
                            [v_l, vol_y - bh * 0.5, fx, vol_y + bh * 0.5],
                            bh * 0.5,
                            accent,
                            0.96,
                        );
                    }
                    let outer_r = if self.vol_dragging {
                        7.2 * s
                    } else if self.flyout_hit_hover == FlyoutHit::VolSlider {
                        6.8 * s
                    } else {
                        6.2 * s
                    };
                    let inner_r = if self.vol_dragging { 4.2 * s } else { 3.4 * s };
                    let ring_bg = if light {
                        rgb_hex(0xFFFFFF)
                    } else {
                        rgb_hex(0x3A3C45)
                    };
                    canvas.fill_circle(
                        fx,
                        vol_y,
                        outer_r + 0.8 * s,
                        ink,
                        if light { 0.18 } else { 0.30 },
                    );
                    canvas.fill_circle(fx, vol_y, outer_r, ring_bg, 1.0);
                    canvas.fill_circle(fx, vol_y, inner_r, accent, 1.0);
                } else {
                    // Disabled resting thumb at start of track
                    let ring_bg = if light {
                        rgb_hex(0xF3F3F5)
                    } else {
                        rgb_hex(0x2F3138)
                    };
                    canvas.fill_circle(v_l + 5.5 * s, vol_y, 5.5 * s, ring_bg, 0.85);
                    canvas.fill_circle(v_l + 5.5 * s, vol_y, 2.8 * s, ink, 0.25);
                }
            }

            // --- Row 2: Per-App Output Device (full remaining width; dimmed & disabled when idle) ---
            let has_multi_dev = self.audio.devices.len() > 1;
            let dev_ok = active && self.audio.media_output_available && has_multi_dev;
            canvas.draw_text(
                &self.painter,
                &dev_label,
                audio_sz,
                false,
                [pad, dev_y + 4.0 * s],
                ink,
                if dev_ok { 0.84 } else { 0.36 },
            );
            let fallback_dev = alcor_core::i18n::text("components.alcor.media.audioDefaultDevice");
            let dev_name = self
                .audio
                .devices
                .iter()
                .find(|d| d.is_selected)
                .or_else(|| self.audio.devices.iter().find(|d| d.is_default))
                .map(|d| d.name.as_str())
                .unwrap_or(fallback_dev.as_str());
            let suffix = if dev_ok { " ▾" } else { "" };
            let dev_left = pad + col_w + 6.0 * s;
            let dev_right = w as f32 - pad;
            if dev_right > dev_left + 12.0 * s {
                let dev_rect = [dev_left, dev_y - 11.5 * s, dev_right, dev_y + 11.5 * s];
                let max_dev_text = (dev_right - dev_left - 16.0 * s).max(12.0 * s);
                let mut fit_name = dev_name.trim().to_string();
                let mut dev_text = format!("{fit_name}{suffix}");
                while (self.painter.measure_text(&dev_text, audio_sz, false) as f32) > max_dev_text
                    && fit_name.chars().count() > 2
                {
                    fit_name.pop();
                    dev_text = format!("{fit_name}…{suffix}");
                }
                if dev_ok {
                    self.flyout_rects.audio_device = Some(dev_rect);
                } else {
                    self.flyout_rects.audio_device = None;
                }
                canvas.fill_rounded_rect(
                    dev_rect,
                    5.5 * s,
                    ink,
                    if !dev_ok {
                        if light { 0.04 } else { 0.05 }
                    } else if self.flyout_hit_hover == FlyoutHit::AudioDevice {
                        hover_a * 1.4
                    } else if light {
                        0.06
                    } else {
                        0.08
                    },
                );
                canvas.draw_text(
                    &self.painter,
                    &dev_text,
                    audio_sz,
                    false,
                    [dev_rect[0] + 8.0 * s, dev_y + 4.0 * s],
                    ink,
                    if dev_ok { 0.88 } else { 0.36 },
                );
            } else {
                self.flyout_rects.audio_device = None;
            }
        }

        canvas.to_bgra_bytes_alpha_into(&mut self.flyout_scratch, false, alpha_scale);
        self.flyout_canvas = Some(canvas);
        if self.flyout_dcomp.is_none() && !self.flyout_hwnd.0.is_null() {
            let hmon = unsafe { MonitorFromWindow(self.flyout_hwnd, MONITOR_DEFAULTTONEAREST) };
            self.flyout_dcomp = DCompSurface::new_for_monitor(self.flyout_hwnd, hmon, w, h).ok();
        }
        let mut device_lost = false;
        if let Some(ref mut dcomp) = self.flyout_dcomp {
            if !dcomp.present(w, h, &self.flyout_scratch) {
                device_lost = true;
            }
        }
        if device_lost && !self.flyout_hwnd.0.is_null() {
            self.flyout_dcomp = None;
            let hmon = unsafe { MonitorFromWindow(self.flyout_hwnd, MONITOR_DEFAULTTONEAREST) };
            if let Ok(mut fresh) = DCompSurface::new_for_monitor(self.flyout_hwnd, hmon, w, h) {
                let _ = fresh.present(w, h, &self.flyout_scratch);
                self.flyout_dcomp = Some(fresh);
            }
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
        if hit_rect(self.flyout_rects.vol_slider, x, y) {
            return FlyoutHit::VolSlider;
        }
        if hit_rect(self.flyout_rects.audio_device, x, y) {
            return FlyoutHit::AudioDevice;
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
            ctx.boot_attach_tries = 0;
            ctx.attach_to_taskbar();
            ctx.relayout_and_paint(true);
            return Some(LRESULT(0));
        }
        match msg {
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | MSG_DISPLAY_CHANGE => {
                if msg == WM_DISPLAYCHANGE || msg == MSG_DISPLAY_CHANGE {
                    super::displays::forget();
                    ctx.boot_attach_tries = 0;
                }
                ctx.taskbar_centered = None;
                ctx.taskbar_widgets = None;
                ctx.hide_flyout();
                if ctx.cfg.enabled {
                    let tray_hmon = if !ctx.tray_hwnd.0.is_null() {
                        unsafe { MonitorFromWindow(ctx.tray_hwnd, MONITOR_DEFAULTTONEAREST) }.0
                            as isize
                    } else {
                        0
                    };
                    if !alcor_core::qos::is_display_on()
                        || alcor_core::qos::is_fullscreen_on_monitor(tray_hmon)
                    {
                        if msg == WM_DISPLAYCHANGE || msg == MSG_DISPLAY_CHANGE {
                            ctx.deferred_display_change = true;
                        }
                        ctx.arm_fullscreen_watch();
                    } else {
                        ctx.widget_visible = false;
                        set_occupied_rect(ctx.tray_hwnd, None);
                        if msg == WM_DISPLAYCHANGE || msg == MSG_DISPLAY_CHANGE {
                            // Force re-attachment so primary/secondary monitor swaps migrate cleanly.
                            ctx.tray_hwnd = HWND::default();
                        }
                        // Explorer finishes relocating Start/TrayNotifyWnd/XAML icons 300-2500ms
                        // after display/fullscreen mode changes; briefly settle so we snap cleanly.
                        ctx.boot_settle_until = Some(Instant::now() + Duration::from_millis(3500));
                        ctx.arm_boot_attach_timer(BOOT_SETTLE_MS);
                        ctx.relayout_and_paint(true);
                    }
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
                let tray_hmon = if !ctx.tray_hwnd.0.is_null() {
                    unsafe { MonitorFromWindow(ctx.tray_hwnd, MONITOR_DEFAULTTONEAREST) }.0 as isize
                } else {
                    0
                };
                let taskbar_hidden = !alcor_core::qos::is_display_on()
                    || alcor_core::qos::is_session_locked()
                    || alcor_core::qos::is_fullscreen_on_monitor(tray_hmon);
                if taskbar_hidden {
                    if widget_dirty {
                        ctx.deferred_paint = true;
                    }
                    ctx.arm_fullscreen_watch();
                    return Some(LRESULT(0));
                }
                if widget_dirty
                    || ctx.deferred_paint
                    || ctx.deferred_relayout
                    || !ctx.widget_visible
                {
                    ctx.deferred_paint = false;
                    ctx.deferred_relayout = false;
                    if ctx.deferred_display_change {
                        ctx.deferred_display_change = false;
                        ctx.tray_hwnd = HWND::default();
                        ctx.widget_visible = false;
                        set_occupied_rect(ctx.tray_hwnd, None);
                    }
                    ctx.relayout_and_paint(true);
                }
                if track_changed && ctx.media.is_active_unblocked() {
                    ctx.start_marquee_3s();
                }
                ctx.refresh_flyout_if_open();
                Some(LRESULT(0))
            }
            MSG_UPDATE_CONFIG => {
                let prev_place = ctx.cfg.place;
                let prev_display = ctx.cfg.display.clone();
                ctx.cfg = ctx
                    .shared
                    .config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if ctx.cfg.enabled && !ctx.flyout_spawned {
                    ctx.flyout_spawned = true;
                    let smtc_f = ctx.smtc.clone();
                    let bridge_f = ctx.flyout_bridge.clone();
                    let _ = std::thread::Builder::new()
                        .name("alcor-media-flyout".into())
                        .spawn(move || run_media_flyout_thread(smtc_f, bridge_f));
                }
                if prev_display != ctx.cfg.display {
                    set_occupied_rect(ctx.tray_hwnd, None);
                    ctx.hide_flyout();
                    ctx.attach_to_taskbar();
                }
                if prev_place != ctx.cfg.place {
                    // Refresh taskbar alignment & Widgets state when switching sides and close
                    // any open hover flyout so it doesn't stay stranded on the old side.
                    ctx.taskbar_centered = None;
                    ctx.taskbar_widgets = None;
                    ctx.hide_flyout();
                }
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
                if ctx.flyout_touch_opened
                    && ctx.flyout_bridge.flyout_open.load(Ordering::Acquire)
                    && !ctx.widget_hwnd.0.is_null()
                {
                    unsafe {
                        let _ =
                            SetTimer(Some(ctx.widget_hwnd), TIMER_TOUCH_OUTSIDE_WATCH, 120, None);
                    }
                } else if !ctx.flyout_bridge.flyout_open.load(Ordering::Acquire) {
                    ctx.flyout_touch_opened = false;
                    if !ctx.widget_hwnd.0.is_null() {
                        unsafe {
                            let _ = KillTimer(Some(ctx.widget_hwnd), TIMER_TOUCH_OUTSIDE_WATCH);
                        }
                    }
                }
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
                ctx.stop_fullscreen_watch();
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
                        if !ctx.cfg.enabled {
                            return Some(LRESULT(0));
                        }
                        let tray_hmon = if !ctx.tray_hwnd.0.is_null() {
                            unsafe { MonitorFromWindow(ctx.tray_hwnd, MONITOR_DEFAULTTONEAREST) }.0
                                as isize
                        } else {
                            0
                        };
                        if !alcor_core::qos::is_display_on()
                            || alcor_core::qos::is_session_locked()
                            || alcor_core::qos::is_fullscreen_on_monitor(tray_hmon)
                        {
                            // Never drop fullscreen tray relayouts: remember and re-verify once
                            // fullscreen exits so added/shifted tray icons never overlap the widget.
                            ctx.arm_fullscreen_watch();
                            return Some(LRESULT(0));
                        }
                        let force = ctx.deferred_paint;
                        ctx.deferred_paint = false;
                        ctx.deferred_relayout = false;
                        ctx.relayout_and_paint(force);
                    }
                    TIMER_FULLSCREEN_WATCH => {
                        if !ctx.cfg.enabled
                            || ctx.shutting_down
                            || !alcor_core::qos::is_display_on()
                            || alcor_core::qos::is_session_locked()
                        {
                            ctx.stop_fullscreen_watch();
                            return Some(LRESULT(0));
                        }
                        let tray_hmon = if !ctx.tray_hwnd.0.is_null() {
                            unsafe { MonitorFromWindow(ctx.tray_hwnd, MONITOR_DEFAULTTONEAREST) }.0
                                as isize
                        } else {
                            0
                        };
                        if alcor_core::qos::is_fullscreen_on_monitor(tray_hmon) {
                            return Some(LRESULT(0));
                        }
                        ctx.stop_fullscreen_watch();
                        ctx.deferred_relayout = false;
                        ctx.taskbar_centered = None;
                        ctx.taskbar_widgets = None;
                        if ctx.deferred_display_change {
                            ctx.deferred_display_change = false;
                            ctx.tray_hwnd = HWND::default();
                            ctx.widget_visible = false;
                            clear_occupied_rect();
                        }
                        let force = ctx.deferred_paint;
                        ctx.deferred_paint = false;
                        // Guard for 3.5s after leaving fullscreen because Win11 Explorer often
                        // reflows TrayNotifyWnd icons 500–2500ms after returning to desktop.
                        ctx.boot_settle_until = Some(Instant::now() + Duration::from_millis(3500));
                        ctx.arm_boot_attach_timer(BOOT_SETTLE_MS);
                        ctx.relayout_and_paint(force);
                    }
                    TIMER_BOOT_ATTACH => {
                        if !ctx.cfg.enabled
                            || ctx.shutting_down
                            || !alcor_core::qos::is_display_on()
                            || alcor_core::qos::is_session_locked()
                        {
                            ctx.stop_boot_attach_timer();
                            return Some(LRESULT(0));
                        }
                        if ctx.on_fallback_tray {
                            let (probe_tray, _, probe_fallback) =
                                find_target_taskbar(&ctx.cfg.display);
                            if !probe_fallback && !probe_tray.0.is_null() {
                                ctx.tray_hwnd = HWND::default();
                                ctx.attach_to_taskbar();
                            }
                        }
                        ctx.relayout_and_paint(false);
                        let attached_to_bar = !ctx.tray_hwnd.0.is_null()
                            && unsafe { IsWindow(Some(ctx.tray_hwnd)).as_bool() }
                            && !ctx.widget_hwnd.0.is_null()
                            && unsafe { IsWindow(Some(ctx.widget_hwnd)).as_bool() }
                            && (!ctx.should_be_visible() || ctx.widget_visible);
                        let settle_done = ctx
                            .boot_settle_until
                            .is_none_or(|until| Instant::now() >= until);
                        if attached_to_bar && settle_done {
                            if ctx.on_fallback_tray && ctx.boot_attach_tries < 5 {
                                // Retry briefly after logon/Explorer restart in case the configured
                                // secondary taskbar appears a few seconds late; once exhausted, stop
                                // polling and rely on `WM_DISPLAYCHANGE` / `WM_TASKBARCREATED`.
                                ctx.boot_attach_tries = ctx.boot_attach_tries.saturating_add(1);
                                ctx.arm_boot_attach_timer(3000);
                            } else {
                                ctx.stop_boot_attach_timer();
                            }
                        } else if !attached_to_bar {
                            ctx.boot_attach_tries = ctx.boot_attach_tries.saturating_add(1);
                            if ctx.boot_attach_tries >= 20 {
                                ctx.arm_boot_attach_timer(2000);
                            }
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
    if msg == WM_POINTERACTIVATE {
        return LRESULT(PA_NOACTIVATE as isize);
    }

    let handled = with_ctx(|ctx| -> Option<LRESULT> {
        match msg {
            WM_DESTROY => {
                if !ctx.shutting_down && ctx.widget_hwnd == hwnd {
                    ctx.widget_hwnd = HWND::default();
                    WIDGET_HWND_GLOBAL.store(0, Ordering::Release);
                    ctx.widget_visible = false;
                    ctx.widget_touch = None;
                    ctx.widget_mouse_down_hit = None;
                    ctx.widget_hovered = false;
                    ctx.widget_hit_hover = WidgetHit::None;
                    MEDIA_OFFSET_REACH.store(0, Ordering::Relaxed);
                    clear_occupied_rect();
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
            WM_POINTERDOWN => {
                if let Some((pid, screen_pt)) = media_touch_point(wparam, lparam) {
                    if ctx.widget_touch.is_some() {
                        return Some(LRESULT(0));
                    }
                    let mut client_pt = screen_pt;
                    let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut client_pt) };
                    let hit = ctx.hit_test_widget(client_pt.x as f32, client_pt.y as f32);
                    ctx.widget_touch = Some(WidgetTouchState {
                        pointer_id: pid,
                        screen_down: screen_pt,
                        hit,
                        moved: false,
                        long_pressed: false,
                    });
                    if hit == WidgetHit::Body {
                        unsafe {
                            let _ = SetTimer(
                                Some(hwnd),
                                TIMER_TOUCH_LONGPRESS,
                                MEDIA_TOUCH_LONGPRESS_MS,
                                None,
                            );
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_POINTERUPDATE => {
                if let Some((pid, screen_pt)) = media_touch_point(wparam, lparam) {
                    if let Some(ts) = ctx.widget_touch.as_mut()
                        && ts.pointer_id == pid
                    {
                        if (screen_pt.x - ts.screen_down.x).abs() > MEDIA_TOUCH_SLOP_PX
                            || (screen_pt.y - ts.screen_down.y).abs() > MEDIA_TOUCH_SLOP_PX
                        {
                            ts.moved = true;
                            unsafe {
                                let _ = KillTimer(Some(hwnd), TIMER_TOUCH_LONGPRESS);
                            }
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_POINTERUP => {
                if let Some((pid, _)) = media_touch_point(wparam, lparam) {
                    let cancelled = ((wparam.0 >> 16) & 0x8000) != 0;
                    if ctx.widget_touch.is_some_and(|t| t.pointer_id == pid) {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_TOUCH_LONGPRESS);
                        }
                        if let Some(ts) = ctx.widget_touch.take()
                            && !cancelled
                            && !ts.moved
                            && !ts.long_pressed
                        {
                            let active = ctx.media.is_active_unblocked();
                            match ts.hit {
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
                                    if !ctx.cfg.disable_hover_flyout {
                                        if ctx.flyout_bridge.flyout_open.load(Ordering::Acquire) {
                                            ctx.hide_flyout();
                                        } else {
                                            ctx.flyout_touch_opened = true;
                                            ctx.cancel_leave_close();
                                            // TIMER_TOUCH_OUTSIDE_WATCH is armed in MSG_FLYOUT_STATE_CHANGED
                                            // once the flyout thread confirms flyout_open == true (no cold-open race).
                                            ctx.open_flyout();
                                        }
                                    } else if active && !ctx.cfg.disable_left_click_switch {
                                        ctx.smtc.send(MediaCommand::ActivatePlayer);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_POINTERCAPTURECHANGED => {
                let pid = (wparam.0 & 0xFFFF) as u32;
                if ctx.widget_touch.is_some_and(|t| t.pointer_id == pid) {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_TOUCH_LONGPRESS);
                    }
                    ctx.widget_touch = None;
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                ctx.flyout_touch_opened = false;
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_TOUCH_OUTSIDE_WATCH);
                }
                let (x, y) = unpack_xy(lparam);
                let hit = ctx.hit_test_widget(x, y);
                let entered = !ctx.widget_hovered;
                ctx.widget_hovered = true;
                ctx.cancel_leave_close();
                if entered {
                    // Quick geometry self-check on hover entry so any silent Explorer tray shift
                    // is corrected immediately before painting hover state or opening the flyout.
                    ctx.relayout_and_paint(false);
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
                ctx.widget_mouse_down_hit = None;
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_HOVER_OPEN);
                }
                ctx.paint_widget();
                ctx.schedule_leave_close();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = unpack_xy(lparam);
                ctx.widget_mouse_down_hit = Some(ctx.hit_test_widget(x, y));
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = unpack_xy(lparam);
                let hit = ctx.hit_test_widget(x, y);
                let down = ctx.widget_mouse_down_hit.take();
                if down != Some(hit) {
                    return Some(LRESULT(0));
                }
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
                        let tray_hmon = if !ctx.tray_hwnd.0.is_null() {
                            unsafe { MonitorFromWindow(ctx.tray_hwnd, MONITOR_DEFAULTTONEAREST) }.0
                                as isize
                        } else {
                            0
                        };
                        let fs_blocking = alcor_core::qos::is_fullscreen_on_monitor(tray_hmon)
                            || alcor_core::qos::is_session_locked();
                        if ctx.widget_hovered && !ctx.cfg.disable_hover_flyout && !fs_blocking {
                            ctx.open_flyout();
                        }
                    }
                    TIMER_TOUCH_LONGPRESS => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_TOUCH_LONGPRESS);
                        }
                        if let Some(ts) = ctx.widget_touch.as_mut()
                            && !ts.moved
                        {
                            ts.long_pressed = true;
                            if !ctx.cfg.disable_right_click_panel {
                                ctx.open_quick_panel();
                            }
                        }
                    }
                    TIMER_TOUCH_OUTSIDE_WATCH => {
                        if !ctx.flyout_touch_opened
                            || !ctx.flyout_bridge.flyout_open.load(Ordering::Acquire)
                            || !alcor_core::qos::is_display_on()
                            || alcor_core::qos::is_session_locked()
                        {
                            unsafe {
                                let _ = KillTimer(Some(hwnd), TIMER_TOUCH_OUTSIDE_WATCH);
                            }
                            if ctx.flyout_touch_opened {
                                ctx.hide_flyout();
                            }
                            ctx.flyout_touch_opened = false;
                        } else if !ctx.flyout_bridge.flyout_touch_active.load(Ordering::Acquire)
                            && ctx.widget_touch.is_none()
                        {
                            // Suppress outside-close right after a touch inside the flyout so
                            // GetCursorPos (which isn't moved by consumed WM_POINTERDOWN) never false-fires.
                            let last_ms = ctx
                                .flyout_bridge
                                .flyout_last_touch_ms
                                .load(Ordering::Acquire);
                            if now_epoch_ms().saturating_sub(last_ms) >= 350 {
                                let primary_down = unsafe {
                                    let vk = if windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                                        windows::Win32::UI::WindowsAndMessaging::SM_SWAPBUTTON,
                                    ) != 0
                                    {
                                        windows::Win32::UI::Input::KeyboardAndMouse::VK_RBUTTON.0 as i32
                                    } else {
                                        VK_LBUTTON.0 as i32
                                    };
                                    (GetAsyncKeyState(vk) as u16 & 0x8000) != 0
                                };
                                if primary_down && !ctx.is_cursor_inside_widget_or_flyout() {
                                    ctx.hide_flyout();
                                }
                            }
                        }
                    }
                    TIMER_LEAVE_CLOSE => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_LEAVE_CLOSE);
                        }
                        if !ctx.flyout_touch_opened && !ctx.is_cursor_inside_widget_or_flyout() {
                            ctx.hide_flyout();
                        }
                    }
                    TIMER_MARQUEE => ctx.tick_marquee(),
                    TIMER_UIA_DEBOUNCE => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_UIA_DEBOUNCE);
                        }
                        if !ctx.cfg.enabled {
                            return Some(LRESULT(0));
                        }
                        let tray_hmon = if !ctx.tray_hwnd.0.is_null() {
                            unsafe { MonitorFromWindow(ctx.tray_hwnd, MONITOR_DEFAULTTONEAREST) }.0
                                as isize
                        } else {
                            0
                        };
                        if !alcor_core::qos::is_display_on()
                            || alcor_core::qos::is_session_locked()
                            || alcor_core::qos::is_fullscreen_on_monitor(tray_hmon)
                        {
                            ctx.arm_fullscreen_watch();
                            return Some(LRESULT(0));
                        }
                        let force = ctx.deferred_paint;
                        ctx.deferred_paint = false;
                        ctx.deferred_relayout = false;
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
                let prev_active = ctx.media.is_active_unblocked();
                let prev_app = ctx.media.app_id.clone();
                let prev_light = ctx.light_taskbar;
                ctx.pull_inputs();
                if ctx.flyout_open && ctx.flyout_anim_phase != 3 {
                    if ctx.light_taskbar != prev_light {
                        apply_win11_acrylic_popup(ctx.flyout_hwnd, !ctx.light_taskbar, false);
                    }
                    let now_active = ctx.media.is_active_unblocked();
                    if now_active != prev_active || ctx.media.app_id != prev_app {
                        ctx.audio = super::alcor_audio_ctrl::query_audio_state(
                            now_active,
                            &ctx.media.app_id,
                            &ctx.media.app_display_name,
                        );
                    }
                    unsafe {
                        if ctx.cfg.seekbar_enabled
                            && ctx.media.is_playing
                            && ctx.media.duration_ms > 0
                            && alcor_core::qos::is_display_on()
                            && !alcor_core::qos::is_session_locked()
                        {
                            let seek_ms = if alcor_core::qos::is_on_ac_power() {
                                SEEKBAR_TICK_AC_MS
                            } else {
                                SEEKBAR_TICK_DC_MS
                            };
                            SetTimer(Some(ctx.flyout_hwnd), TIMER_SEEKBAR, seek_ms, None);
                        } else {
                            let _ = KillTimer(Some(ctx.flyout_hwnd), TIMER_SEEKBAR);
                        }
                    }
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
            WM_POINTERACTIVATE => Some(LRESULT(PA_NOACTIVATE as isize)),
            WM_POINTERDOWN => {
                if let Some((pid, screen_pt)) = media_touch_point(wparam, lparam) {
                    if ctx.touch_pointer_id.is_some() {
                        return Some(LRESULT(0));
                    }
                    let mut client_pt = screen_pt;
                    let _ = unsafe {
                        windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut client_pt)
                    };
                    let x = client_pt.x as f32;
                    let y = client_pt.y as f32;
                    let hit = ctx.hit_test_flyout(x, y);
                    let active = ctx.media.is_active_unblocked();
                    ctx.touch_pointer_id = Some(pid);
                    ctx.touch_down_hit = Some((hit, screen_pt, false));
                    ctx.bridge
                        .flyout_touch_active
                        .store(true, Ordering::Release);
                    ctx.bridge
                        .flyout_last_touch_ms
                        .store(now_epoch_ms(), Ordering::Release);
                    ctx.cancel_leave_close();
                    if hit == FlyoutHit::VolSlider && active && ctx.audio.media_vol_available {
                        if let Some([l, r]) = ctx.flyout_rects.vol_track {
                            let pct = (((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0) * 100.0).round()
                                as u8;
                            ctx.vol_dragging = true;
                            ctx.audio.media_vol_pct = pct;
                            ctx.audio.media_muted = false;
                            super::alcor_audio_ctrl::set_media_volume_async(
                                &ctx.media.app_id,
                                &ctx.media.app_display_name,
                                pct,
                            );
                            ctx.paint_flyout(None);
                        }
                    } else if hit == FlyoutHit::Seekbar
                        && active
                        && ctx.media.can_seek
                        && ctx.media.duration_ms > 0
                    {
                        if let Some([l, r]) = ctx.flyout_rects.seekbar_track {
                            let frac = ((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0);
                            ctx.seek_dragging = true;
                            ctx.seek_preview_ms =
                                Some((frac as f64 * ctx.media.duration_ms as f64).round() as u64);
                            ctx.paint_flyout(None);
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_POINTERUPDATE => {
                if let Some((pid, screen_pt)) = media_touch_point(wparam, lparam) {
                    if ctx.touch_pointer_id == Some(pid) {
                        if let Some((_, down_pt, ref mut moved)) = ctx.touch_down_hit
                            && ((screen_pt.x - down_pt.x).abs() > MEDIA_TOUCH_SLOP_PX
                                || (screen_pt.y - down_pt.y).abs() > MEDIA_TOUCH_SLOP_PX)
                        {
                            *moved = true;
                        }
                        let mut client_pt = screen_pt;
                        let _ = unsafe {
                            windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut client_pt)
                        };
                        let x = client_pt.x as f32;
                        if ctx.vol_dragging
                            && ctx.media.is_active_unblocked()
                            && ctx.audio.media_vol_available
                            && let Some([l, r]) = ctx.flyout_rects.vol_track
                        {
                            let pct = (((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0) * 100.0).round()
                                as u8;
                            if pct != ctx.audio.media_vol_pct || ctx.audio.media_muted {
                                ctx.audio.media_vol_pct = pct;
                                ctx.audio.media_muted = false;
                                super::alcor_audio_ctrl::set_media_volume_async(
                                    &ctx.media.app_id,
                                    &ctx.media.app_display_name,
                                    pct,
                                );
                                ctx.paint_flyout(None);
                            }
                        } else if ctx.seek_dragging
                            && let Some([l, r]) = ctx.flyout_rects.seekbar_track
                            && ctx.media.duration_ms > 0
                        {
                            let frac = ((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0);
                            ctx.seek_preview_ms =
                                Some((frac as f64 * ctx.media.duration_ms as f64).round() as u64);
                            ctx.paint_flyout(None);
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_POINTERUP => {
                if let Some((pid, screen_pt)) = media_touch_point(wparam, lparam) {
                    let cancelled = ((wparam.0 >> 16) & 0x8000) != 0;
                    if ctx.touch_pointer_id == Some(pid) {
                        ctx.touch_pointer_id = None;
                        let down_info = ctx.touch_down_hit.take();
                        ctx.bridge
                            .flyout_touch_active
                            .store(false, Ordering::Release);
                        ctx.bridge
                            .flyout_last_touch_ms
                            .store(now_epoch_ms(), Ordering::Release);
                        if cancelled {
                            if ctx.vol_dragging || ctx.seek_dragging {
                                ctx.vol_dragging = false;
                                ctx.seek_dragging = false;
                                ctx.seek_preview_ms = None;
                                ctx.paint_flyout(None);
                            }
                            return Some(LRESULT(0));
                        }
                        let mut client_pt = screen_pt;
                        let _ = unsafe {
                            windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut client_pt)
                        };
                        let x = client_pt.x as f32;
                        let y = client_pt.y as f32;
                        let active = ctx.media.is_active_unblocked();
                        if ctx.vol_dragging {
                            ctx.vol_dragging = false;
                            ctx.paint_flyout(None);
                            return Some(LRESULT(0));
                        }
                        if ctx.seek_dragging {
                            ctx.seek_dragging = false;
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
                        let matched_down =
                            down_info.is_some_and(|(down_hit, _, moved)| !moved && down_hit == hit);
                        if !matched_down {
                            return Some(LRESULT(0));
                        }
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
                            FlyoutHit::AudioDevice
                                if active
                                    && ctx.audio.media_output_available
                                    && ctx.audio.devices.len() > 1 =>
                            {
                                let cur_idx = ctx
                                    .audio
                                    .devices
                                    .iter()
                                    .position(|d| d.is_selected)
                                    .or_else(|| ctx.audio.devices.iter().position(|d| d.is_default))
                                    .unwrap_or(0);
                                let next_idx = (cur_idx + 1) % ctx.audio.devices.len();
                                let target_id = ctx.audio.devices[next_idx].id.clone();
                                let target_is_default = ctx.audio.devices[next_idx].is_default;
                                if super::alcor_audio_ctrl::set_media_output_device(
                                    &ctx.media.app_id,
                                    &ctx.media.app_display_name,
                                    &target_id,
                                    target_is_default,
                                ) {
                                    for (i, d) in ctx.audio.devices.iter_mut().enumerate() {
                                        d.is_selected = i == next_idx;
                                    }
                                    ctx.paint_flyout(None);
                                }
                            }
                            FlyoutHit::Body => {
                                if active && !ctx.cfg.disable_left_click_switch {
                                    ctx.hide_flyout();
                                    ctx.smtc.send(MediaCommand::ActivatePlayer);
                                }
                            }
                            _ => {}
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_POINTERCAPTURECHANGED => {
                let pid = (wparam.0 & 0xFFFF) as u32;
                if ctx.touch_pointer_id == Some(pid) {
                    ctx.touch_pointer_id = None;
                    ctx.touch_down_hit = None;
                    ctx.bridge
                        .flyout_touch_active
                        .store(false, Ordering::Release);
                    ctx.bridge
                        .flyout_last_touch_ms
                        .store(now_epoch_ms(), Ordering::Release);
                    if ctx.vol_dragging {
                        ctx.vol_dragging = false;
                        ctx.paint_flyout(None);
                    }
                    if ctx.seek_dragging {
                        ctx.seek_dragging = false;
                        if let Some(ms) = ctx.seek_preview_ms.take()
                            && ctx.media.is_active_unblocked()
                            && ctx.media.can_seek
                        {
                            ctx.smtc.send(MediaCommand::SeekToMs(ms));
                        }
                        ctx.paint_flyout(None);
                    }
                }
                Some(LRESULT(0))
            }
            WM_PAINT => {
                unsafe {
                    let mut ps = PAINTSTRUCT::default();
                    let _ = BeginPaint(hwnd, &mut ps);
                    let _ = EndPaint(hwnd, &ps);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let (x, y) = unpack_xy(lparam);
                if ctx.vol_dragging {
                    if ctx.media.is_active_unblocked() && ctx.audio.media_vol_available {
                        if let Some([l, r]) = ctx.flyout_rects.vol_track {
                            let pct = (((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0) * 100.0).round()
                                as u8;
                            if pct != ctx.audio.media_vol_pct || ctx.audio.media_muted {
                                ctx.audio.media_vol_pct = pct;
                                ctx.audio.media_muted = false;
                                super::alcor_audio_ctrl::set_media_volume_async(
                                    &ctx.media.app_id,
                                    &ctx.media.app_display_name,
                                    pct,
                                );
                                ctx.paint_flyout(None);
                            }
                        }
                    }
                    return Some(LRESULT(0));
                }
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
                if ctx.seek_dragging || ctx.vol_dragging {
                    return Some(LRESULT(0));
                }
                ctx.flyout_hovered = false;
                ctx.flyout_hit_hover = FlyoutHit::None;
                ctx.mouse_down_hit = None;
                ctx.paint_flyout(None);
                ctx.schedule_leave_close();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = unpack_xy(lparam);
                let hit = ctx.hit_test_flyout(x, y);
                ctx.mouse_down_hit = Some(hit);
                let active = ctx.media.is_active_unblocked();
                if hit == FlyoutHit::VolSlider && active && ctx.audio.media_vol_available {
                    if let Some([l, r]) = ctx.flyout_rects.vol_track {
                        let pct =
                            (((x - l) / (r - l).max(1.0)).clamp(0.0, 1.0) * 100.0).round() as u8;
                        ctx.vol_dragging = true;
                        ctx.audio.media_vol_pct = pct;
                        ctx.audio.media_muted = false;
                        super::alcor_audio_ctrl::set_media_volume_async(
                            &ctx.media.app_id,
                            &ctx.media.app_display_name,
                            pct,
                        );
                        ctx.cancel_leave_close();
                        unsafe {
                            SetCapture(hwnd);
                        }
                        ctx.paint_flyout(None);
                    }
                    return Some(LRESULT(0));
                }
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
                ctx.mouse_down_hit = None;
                let mut ended_drag = false;
                if ctx.vol_dragging {
                    ctx.vol_dragging = false;
                    ended_drag = true;
                    ctx.paint_flyout(None);
                }
                if ctx.seek_dragging {
                    ctx.seek_dragging = false;
                    ended_drag = true;
                    if let Some(ms) = ctx.seek_preview_ms.take() {
                        if ctx.media.is_active_unblocked() && ctx.media.can_seek {
                            ctx.smtc.send(MediaCommand::SeekToMs(ms));
                        }
                    }
                    ctx.paint_flyout(None);
                }
                if ended_drag {
                    let cursor_inside = unsafe {
                        let mut pt = POINT::default();
                        let mut rc = RECT::default();
                        GetCursorPos(&mut pt).is_ok()
                            && GetWindowRect(hwnd, &mut rc).is_ok()
                            && pt.x >= rc.left
                            && pt.x <= rc.right
                            && pt.y >= rc.top
                            && pt.y <= rc.bottom
                    };
                    if !cursor_inside {
                        ctx.flyout_hovered = false;
                        ctx.flyout_hit_hover = FlyoutHit::None;
                        ctx.schedule_leave_close();
                    } else {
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
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = unpack_xy(lparam);
                let active = ctx.media.is_active_unblocked();
                if ctx.vol_dragging {
                    ctx.vol_dragging = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    ctx.paint_flyout(None);
                    let cursor_inside = unsafe {
                        let mut pt = POINT::default();
                        let mut rc = RECT::default();
                        GetCursorPos(&mut pt).is_ok()
                            && GetWindowRect(hwnd, &mut rc).is_ok()
                            && pt.x >= rc.left
                            && pt.x <= rc.right
                            && pt.y >= rc.top
                            && pt.y <= rc.bottom
                    };
                    if !cursor_inside {
                        ctx.flyout_hovered = false;
                        ctx.flyout_hit_hover = FlyoutHit::None;
                        ctx.schedule_leave_close();
                    } else {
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
                    return Some(LRESULT(0));
                }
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
                    let cursor_inside = unsafe {
                        let mut pt = POINT::default();
                        let mut rc = RECT::default();
                        GetCursorPos(&mut pt).is_ok()
                            && GetWindowRect(hwnd, &mut rc).is_ok()
                            && pt.x >= rc.left
                            && pt.x <= rc.right
                            && pt.y >= rc.top
                            && pt.y <= rc.bottom
                    };
                    if !cursor_inside {
                        ctx.flyout_hovered = false;
                        ctx.flyout_hit_hover = FlyoutHit::None;
                        ctx.schedule_leave_close();
                    } else {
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
                    return Some(LRESULT(0));
                }
                let hit = ctx.hit_test_flyout(x, y);
                let down = ctx.mouse_down_hit.take();
                if down != Some(hit) {
                    return Some(LRESULT(0));
                }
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
                    FlyoutHit::AudioDevice
                        if active
                            && ctx.audio.media_output_available
                            && ctx.audio.devices.len() > 1 =>
                    {
                        let cur_idx = ctx
                            .audio
                            .devices
                            .iter()
                            .position(|d| d.is_selected)
                            .or_else(|| ctx.audio.devices.iter().position(|d| d.is_default))
                            .unwrap_or(0);
                        let next_idx = (cur_idx + 1) % ctx.audio.devices.len();
                        let target_id = ctx.audio.devices[next_idx].id.clone();
                        let target_is_default = ctx.audio.devices[next_idx].is_default;
                        if super::alcor_audio_ctrl::set_media_output_device(
                            &ctx.media.app_id,
                            &ctx.media.app_display_name,
                            &target_id,
                            target_is_default,
                        ) {
                            // Optimistically mark the chosen device selected before re-querying
                            // so UI updates instantaneously while Windows audio engine switches streams.
                            for (i, d) in ctx.audio.devices.iter_mut().enumerate() {
                                d.is_selected = i == next_idx;
                            }
                            ctx.paint_flyout(None);
                        }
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
            WM_MOUSEWHEEL => {
                if ctx.media.is_active_unblocked() && ctx.audio.media_vol_available {
                    let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
                    let step: i32 = if delta > 0 { 4 } else { -4 };
                    let next = (i32::from(ctx.audio.media_vol_pct) + step).clamp(0, 100) as u8;
                    ctx.audio.media_vol_pct = next;
                    ctx.audio.media_muted = false;
                    super::alcor_audio_ctrl::set_media_volume_async(
                        &ctx.media.app_id,
                        &ctx.media.app_display_name,
                        next,
                    );
                    ctx.paint_flyout(None);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_SEEKBAR => {
                if !ctx.flyout_open
                    || !ctx.media.is_playing
                    || ctx.media.duration_ms == 0
                    || !alcor_core::qos::is_display_on()
                    || alcor_core::qos::is_session_locked()
                {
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

/// Truncates `text` to fit within `max_w` pixels using explicit three-dot `...` ellipsis,
/// avoiding mid-glyph alpha fade clipping while preserving adjacent badges.
fn fit_text_with_ellipsis<'a>(
    painter: &Painter,
    text: &'a str,
    size_px: i32,
    bold: bool,
    max_w: f32,
) -> std::borrow::Cow<'a, str> {
    if max_w <= 0.0 || text.is_empty() {
        return std::borrow::Cow::Borrowed("");
    }
    if painter.measure_text(text, size_px, bold) as f32 <= max_w + 0.5 {
        return std::borrow::Cow::Borrowed(text);
    }
    let ellipsis = "...";
    let ell_w = painter.measure_text(ellipsis, size_px, bold) as f32;
    if ell_w >= max_w {
        return std::borrow::Cow::Borrowed(ellipsis);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + ellipsis;
        if painter.measure_text(&candidate, size_px, bold) as f32 <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let prefix: String = chars[..lo].iter().collect();
    let trimmed = prefix.trim_end();
    std::borrow::Cow::Owned(format!("{trimmed}{ellipsis}"))
}

/// Resolves the target taskbar HWND (`Shell_TrayWnd` or matching `Shell_SecondaryTrayWnd`)
/// for `display` (`""` = primary; otherwise CCD monitor device path from `displays::displays()`,
/// or GDI device name `\\.\DISPLAYx`), returning `(hwnd, is_secondary, is_fallback)`.
fn find_target_taskbar(display: &str) -> (HWND, bool, bool) {
    let primary = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default() };
    let want = display.trim();
    if want.is_empty() {
        return (primary, false, false);
    }
    // Resolve CCD display key (e.g. `\\?\DISPLAY#...`) to its live HMONITOR handle via `displays`.
    let target_hmon: Option<(isize, bool)> = super::displays::displays()
        .into_iter()
        .find(|d| d.key.eq_ignore_ascii_case(want))
        .map(|d| (d.monitor, d.primary));
    if let Some((_, true)) = target_hmon {
        return (primary, false, false);
    }

    let matches_display = |hwnd: HWND| -> bool {
        if hwnd.0.is_null() {
            return false;
        }
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if let Some((want_mon, _)) = target_hmon {
            return hmon.0 as isize == want_mon;
        }
        let mut info = windows::Win32::Graphics::Gdi::MONITORINFOEXW {
            monitorInfo: MONITORINFO {
                cbSize: std::mem::size_of::<windows::Win32::Graphics::Gdi::MONITORINFOEXW>() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo) }.as_bool() {
            return false;
        }
        let len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let dev = String::from_utf16_lossy(&info.szDevice[..len]);
        dev.eq_ignore_ascii_case(want)
    };
    if matches_display(primary) {
        return (primary, false, false);
    }
    let mut cur = HWND::default();
    loop {
        let next = unsafe {
            FindWindowExW(
                None,
                if cur.0.is_null() { None } else { Some(cur) },
                w!("Shell_SecondaryTrayWnd"),
                PCWSTR::null(),
            )
            .unwrap_or_default()
        };
        if next.0.is_null() {
            break;
        }
        if matches_display(next) {
            return (next, true, false);
        }
        cur = next;
    }
    (primary, false, true)
}

#[cfg(test)]
mod tests {
    use super::{MediaOffsetReach, TaskbarPlace, pack_offset_reach, unpack_offset_reach};

    #[test]
    fn offset_reach_pack_unpack_round_trips() {
        assert_eq!(unpack_offset_reach(0), None);
        for case in [
            MediaOffsetReach {
                side: TaskbarPlace::Tray,
                most: 420,
                whole: Some(260),
            },
            MediaOffsetReach {
                side: TaskbarPlace::Start,
                most: 600,
                whole: Some(0),
            },
            MediaOffsetReach {
                side: TaskbarPlace::Tray,
                most: 80,
                whole: None,
            },
            MediaOffsetReach {
                side: TaskbarPlace::Start,
                most: 0,
                whole: None,
            },
        ] {
            let packed = pack_offset_reach(case);
            assert_ne!(packed, 0);
            assert_eq!(unpack_offset_reach(packed), Some(case));
        }
    }
}
