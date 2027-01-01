use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static TEMP_MAIN_TOPMOST: AtomicBool = AtomicBool::new(false);
static USER_ALWAYS_ON_TOP: AtomicBool = AtomicBool::new(false);
static DESK_DESIGNER_DIRTY: AtomicBool = AtomicBool::new(false);

/// Records whether the user explicitly pinned Alcor's main window via the titlebar
/// keep-on-top button so `WM_KILLFOCUS` never strips an intentional user pin.
pub(crate) fn set_user_always_on_top(on: bool) {
    USER_ALWAYS_ON_TOP.store(on, Ordering::Release);
    if on {
        TEMP_MAIN_TOPMOST.store(false, Ordering::Release);
    }
}

/// Temporarily lifts Alcor's main window into the topmost band when the user pins an external
/// window, recording `TEMP_MAIN_TOPMOST` so `WM_KILLFOCUS` reliably restores `HWND_NOTOPMOST`
/// instead of trapping Alcor permanently topmost.
pub(crate) fn lift_main_temporarily_topmost(hwnd: HWND) {
    if USER_ALWAYS_ON_TOP.load(Ordering::Acquire) {
        return;
    }
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex & WS_EX_TOPMOST.0) == 0 {
        TEMP_MAIN_TOPMOST.store(true, Ordering::Release);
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

/// Updates whether the Desktop Monitor layout designer has unsaved changes.
pub(crate) fn set_desk_designer_dirty(dirty: bool) {
    DESK_DESIGNER_DIRTY.store(dirty, Ordering::Release);
}

/// Fast atomic check used by `WM_CLOSE` to decide whether closing the main
/// window should pause and ask the user about unsaved layout changes.
pub(crate) fn desk_designer_is_dirty() -> bool {
    DESK_DESIGNER_DIRTY.load(Ordering::Acquire)
}

const WTS_REMOTE_CONNECT: u32 = 0x3;
const WTS_REMOTE_DISCONNECT: u32 = 0x4;

/// Filters `WM_SETTINGCHANGE` broadcasts so unrelated system broadcasts ("Environment",
/// "intl", "Policy") never trigger WinRT accent lookups or media-widget redraws.
fn is_theme_setting_change(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        return true;
    }
    let ptr = lparam.0 as *const u16;
    let mut len = 0usize;
    unsafe {
        while len < 64 && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let eq = |ascii: &[u8]| {
            slice.len() == ascii.len()
                && slice
                    .iter()
                    .zip(ascii.iter())
                    .all(|(&w, &b)| w == u16::from(b))
        };
        eq(b"ImmersiveColorSet") || eq(b"WindowsThemeElement")
    }
}

use alcor_core::tr;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};

use super::foreground::{
    hide_main, resync_visibility, show_main, toggle_main_by_click, warm_flyouts,
};
use super::{
    Anchor, RUNTIME, TRAY_MESSAGE, sync_system_theme, taskbar, taskbar_light,
    taskbar_monitor_anchor, tray_anchor, wide,
};
use crate::{
    native_runtime::{Host, HostEvent},
    sampler::Control,
    settings::TrayMenu,
};

/// The hover card waits this long after the shell reports the pointer
/// resting on the tray icon (`NIN_POPUPOPEN`), so that a pointer passing
/// over the icon opens nothing.
const CARD_DELAY_MS: u32 = 400;
/// The main window's timer for the hover card, and where it opens.
const CARD_TIMER: usize = 0x4152_4344;

/// The hover card opens beside `anchor` once the pointer has rested a
/// little longer, unless `cancel_card` comes first.
fn delay_card(hwnd: HWND, anchor: Anchor) {
    *RUNTIME.card_due.lock().unwrap() = Some(anchor);
    unsafe {
        SetTimer(Some(hwnd), CARD_TIMER, CARD_DELAY_MS, None);
    }
}

/// The hover card's wait ends: it opens, unless it was cancelled meanwhile.
fn card_due(app: &Host, hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), CARD_TIMER);
    }
    if let Some(anchor) = RUNTIME.card_due.lock().unwrap().take() {
        RUNTIME.card_open.store(true, Ordering::Relaxed);
        app.emit(HostEvent::TrayCard {
            open: true,
            anchor: Some(anchor),
        });
    }
}

/// Closes any open or pending hover card without waking GPUI when none was active.
fn dismiss_card(app: &Host, hwnd: Option<HWND>) {
    if let Some(hwnd) = hwnd {
        cancel_card(hwnd);
    }
    if RUNTIME.card_open.swap(false, Ordering::Relaxed) {
        app.emit(HostEvent::TrayCard {
            open: false,
            anchor: None,
        });
    }
}

/// The pointer resting on the tray icon (`rest`) or leaving it, as the
/// shell reports it, at the sample tray position (the tests' `trayHover`):
/// the hover card waits as it does for the shell.
pub fn tray_hover(app: &Host, rest: bool) {
    let Some(hwnd) = app.get_window("main").and_then(|window| window.hwnd().ok()) else {
        return;
    };
    if rest {
        delay_card(hwnd, sample_anchor());
    } else {
        dismiss_card(app, Some(hwnd));
    }
}

/// The pointer left the icon, or clicked it: a card on its way stays away.
fn cancel_card(hwnd: HWND) {
    if RUNTIME.card_due.lock().unwrap().take().is_some() {
        unsafe {
            let _ = KillTimer(Some(hwnd), CARD_TIMER);
        }
    }
}

/// When the right button last went down on the tray icon or the taskbar
/// monitor.
pub fn right_press() -> Option<Instant> {
    *RUNTIME.right_press.lock().unwrap()
}

/// The right button went down on the tray icon or the taskbar monitor (the
/// tests' `trayPress`).
pub fn mark_right_press() {
    *RUNTIME.right_press.lock().unwrap() = Some(Instant::now());
}

pub(super) fn taskbar_created_message() -> u32 {
    *RUNTIME
        .taskbar_created_msg
        .get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

fn tray_menu(app: &Host, hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let show = wide(&tr!("tray.show"));
        let settings = app.settings().get();
        let gamebar_label = if settings.desktop_monitor.enabled
            || super::alcor_runtime::is_game_auto_open_desk_active()
        {
            wide(&tr!("tray.hideDesktop"))
        } else {
            wide(&tr!("tray.showDesktop"))
        };
        let is_rec = super::alcor_runtime::is_recording();
        let is_rec_paused = super::alcor_runtime::is_record_paused();
        let rec_label = if is_rec {
            let secs = super::alcor_runtime::record_progress()
                .map(|(s, _)| s)
                .unwrap_or(0);
            let time = format!("{:02}:{:02}", secs / 60, secs % 60);
            wide(&tr!("tray.stopRecord", time = time))
        } else {
            wide(&tr!("tray.startRecord"))
        };
        let rec_pause_label = if is_rec_paused {
            wide(&tr!("tray.resumeRecord"))
        } else {
            wide(&tr!("tray.pauseRecord"))
        };
        let replay_active = super::alcor_runtime::is_replay_active();
        let replay_label = if replay_active {
            wide(&tr!("tray.stopReplay"))
        } else {
            wide(&tr!("tray.startReplay"))
        };
        let save_replay_label = wide(&tr!("tray.saveReplay"));
        let screenshot_label = wide(&tr!("tray.screenshot"));
        let preset_cycle_label = wide(&tr!("tray.cyclePreset"));
        let quit = wide(&tr!("tray.quit"));

        let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(show.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 7, PCWSTR(rec_label.as_ptr()));
        if is_rec {
            let _ = AppendMenuW(menu, MF_STRING, 8, PCWSTR(rec_pause_label.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_STRING, 5, PCWSTR(replay_label.as_ptr()));
        if replay_active {
            let _ = AppendMenuW(menu, MF_STRING, 6, PCWSTR(save_replay_label.as_ptr()));
        }
        if settings.alcor.screenshot.enabled {
            let _ = AppendMenuW(menu, MF_STRING, 9, PCWSTR(screenshot_label.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 4, PCWSTR(gamebar_label.as_ptr()));
        let has_multiple_presets = if settings.alcor.desktop_minimal_mode {
            settings.alcor.desktop_minimal_presets.len() > 1
        } else {
            settings.alcor.desktop_presets.len() > 1
        };
        if has_multiple_presets {
            let _ = AppendMenuW(menu, MF_STRING, 10, PCWSTR(preset_cycle_label.as_ptr()));
        }
        let mod_win_count = super::alcor_window_ctrl::modified_window_count();
        if mod_win_count > 0 {
            let restore_label = wide(&tr!("tray.restoreWindows", count = mod_win_count));
            let _ = AppendMenuW(menu, MF_STRING, 11, PCWSTR(restore_label.as_ptr()));
        }
        if let Some(version) = RUNTIME.update.lock().unwrap().as_deref() {
            let text = wide(&tr!("tray.update", version = version));
            let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(text.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(quit.as_ptr()));
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(hwnd);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        match selected {
            1 => show_main(app),
            2 => {
                show_main(app);
                app.emit(HostEvent::ShowUpdate);
            }
            3 => app.exit(0),
            4 => super::alcor_runtime::toggle_gamebar(app),
            5 => {
                let app_c = app.clone();
                std::thread::spawn(move || super::alcor_runtime::toggle_replay(&app_c));
            }
            6 => {
                let app_c = app.clone();
                std::thread::spawn(move || super::alcor_runtime::save_replay(&app_c));
            }
            7 => {
                let app_c = app.clone();
                std::thread::spawn(move || super::alcor_runtime::toggle_record(&app_c));
            }
            8 => {
                let app_c = app.clone();
                std::thread::spawn(move || super::alcor_runtime::toggle_record_pause(&app_c));
            }
            9 => {
                let app_c = app.clone();
                std::thread::spawn(move || super::alcor_runtime::take_screenshot(&app_c));
            }
            10 => super::alcor_runtime::cycle_desk_preset(app),
            11 => {
                let _ = super::alcor_window_ctrl::restore_all_modified_windows();
            }
            _ => {}
        }
    }
}

/// `NIN_SELECT | NINF_KEY`, which the `windows` crate does not export.
const NIN_KEYSELECT: u32 = WM_USER | 1;

/// What a tray callback asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayAction {
    /// A click: show or hide the window.
    Toggle,
    /// Middle-click quick action on the tray icon.
    Middle,
    /// Enter or Space on the icon.
    KeyToggle,
    /// A right click or the menu key: the quick panel or the menu.
    Context,
    /// The right button went down on the icon.
    Press,
    /// The pointer rests on the icon / left it.
    CardOpen,
    CardClose,
    /// The pointer moved over the icon: a flyout may follow.
    Warm,
    /// A click on the icon's notification (`notify_update`), on screen or
    /// in the notification center.
    Notification,
}

/// The action of a tray callback's event. With version 4 a right click
/// comes as `WM_CONTEXTMENU` after `WM_RBUTTONUP`; before it, only the latter.
fn tray_action(event: u32, version_4: bool) -> Option<TrayAction> {
    match event {
        WM_LBUTTONUP => Some(TrayAction::Toggle),
        WM_MBUTTONUP => Some(TrayAction::Middle),
        NIN_KEYSELECT => Some(TrayAction::KeyToggle),
        WM_CONTEXTMENU => Some(TrayAction::Context),
        WM_RBUTTONUP if !version_4 => Some(TrayAction::Context),
        WM_RBUTTONDOWN => Some(TrayAction::Press),
        NIN_POPUPOPEN => Some(TrayAction::CardOpen),
        NIN_POPUPCLOSE => Some(TrayAction::CardClose),
        WM_MOUSEMOVE => Some(TrayAction::Warm),
        NIN_BALLOONUSERCLICK => Some(TrayAction::Notification),
        _ => None,
    }
}

/// The tray icon and its display; when the shell cannot say where the icon
/// is, a one-pixel icon at `point`.
fn tray_anchor_at(hwnd: HWND, point: POINT) -> Anchor {
    let id = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: 1,
        guidItem: RUNTIME.tray_id.get().copied().unwrap_or_default(),
    };
    let icon = unsafe { Shell_NotifyIconGetRect(&id) }.unwrap_or(RECT {
        left: point.x,
        top: point.y,
        right: point.x + 1,
        bottom: point.y + 1,
    });
    anchor_around(icon)
}

/// A flyout's anchor beside `icon` and its display, and the hidden icons
/// flyout when the icon is in it.
pub(super) fn anchor_around(icon: RECT) -> Anchor {
    Anchor {
        overflow: overflow_at(&icon).map(|(window, rect)| tray_anchor::Overflow {
            rect: corners(rect),
            window: window.0 as isize,
        }),
        ..anchor_at(icon)
    }
}

/// A flyout's anchor beside `window` on the desktop (the desktop
/// monitor's), level with `part` of it, inside the work area of its
/// display.
pub(super) fn anchor_beside(part: RECT, window: RECT) -> Anchor {
    Anchor {
        aside: Some(corners(window)),
        ..anchor_at(part)
    }
}

/// A flyout's anchor at `rect` on its display, beside nothing else.
fn anchor_at(rect: RECT) -> Anchor {
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    Anchor {
        icon: corners(rect),
        work: corners(info.rcWork),
        monitor: corners(info.rcMonitor),
        scale: dpi_x.max(96) as f32 / 96.,
        overflow: None,
        aside: None,
    }
}

fn corners(rect: RECT) -> [i32; 4] {
    [rect.left, rect.top, rect.right, rect.bottom]
}

/// What a pointer on the taskbar monitor asks for: a click shows or hides
/// the window, as on the tray icon; a right click opens or closes the
/// monitor's panel over it (`alcor-taskbar-monitor`). A test instance's
/// monitor sits on a stand-in taskbar and never shows the window or the
/// panel this way.
fn taskbar_action(app: &Host, action: taskbar::Action) {
    let test = std::env::args().any(|arg| arg == "--test");
    let hwnd = app.get_window("main").and_then(|window| window.hwnd().ok());
    match action {
        taskbar::Action::Toggle => {
            dismiss_card(app, hwnd);
            close_taskbar_card(app);
            if !test {
                toggle_main_by_click(app);
            }
        }
        taskbar::Action::Context => {
            dismiss_card(app, hwnd);
            close_taskbar_card(app);
            if !test && let Some(anchor) = taskbar_monitor_anchor() {
                app.emit(HostEvent::TaskbarMonitor(anchor));
            }
        }
        taskbar::Action::Warm => warm_flyouts(true),
        taskbar::Action::Press => mark_right_press(),
        // Resting on a test instance's monitor on its stand-in opens
        // nothing: tests open the cards themselves (`taskbarCard`).
        taskbar::Action::Rest => {
            if !test && taskbar::hovered().is_some() {
                RUNTIME.taskbar_card.store(true, Ordering::Relaxed);
                app.emit(HostEvent::TaskbarCard(true));
            }
        }
        taskbar::Action::Leave => close_taskbar_card(app),
        taskbar::Action::Cut => app.emit(HostEvent::TaskbarCut),
        taskbar::Action::Reach => app.emit(HostEvent::TaskbarReach),
        taskbar::Action::Adjust => app.emit(HostEvent::TaskbarAdjust),
    }
}

/// Sends the card that resting on the taskbar monitor opened away, without
/// waking the interface when none was asked for.
fn close_taskbar_card(app: &Host) {
    if RUNTIME.taskbar_card.swap(false, Ordering::Relaxed) {
        app.emit(HostEvent::TaskbarCard(false));
    }
}

/// The shell's hidden icons flyout, when the icon at `icon` is in it: the
/// top-level window there belongs to the shell (the taskbar's process) and
/// is not a taskbar. Its class differs between Windows versions
/// (`TopLevelWindowForOverflowXamlIsland`, `NotifyIconOverflowWindow`).
fn overflow_at(icon: &RECT) -> Option<(HWND, RECT)> {
    let centre = POINT {
        x: (icon.left + icon.right) / 2,
        y: (icon.top + icon.bottom) / 2,
    };
    unsafe {
        let window = GetAncestor(WindowFromPoint(centre), GA_ROOT);
        if window.is_invalid() || !IsWindowVisible(window).as_bool() {
            return None;
        }
        let mut class = [0u16; 64];
        let length = GetClassNameW(window, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        if matches!(class.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return None;
        }
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        let (mut shell, mut owner) = (0u32, 0u32);
        GetWindowThreadProcessId(taskbar, Some(&mut shell));
        GetWindowThreadProcessId(window, Some(&mut owner));
        if shell == 0 || owner != shell {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect).ok()?;
        // A flyout, not a desktop-sized shell window.
        let mut taskbar_rect = RECT::default();
        GetWindowRect(taskbar, &mut taskbar_rect).ok()?;
        let wide =
            (taskbar_rect.right - taskbar_rect.left).max(taskbar_rect.bottom - taskbar_rect.top);
        ((rect.right - rect.left) < wide / 2 && (rect.bottom - rect.top) < wide / 2)
            .then_some((window, rect))
    }
}

/// Where a tray icon near the right end of the primary display's taskbar
/// would be, for test instances, which open the flyouts without the shell.
pub fn sample_anchor() -> Anchor {
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    let scale = |logical: i32| {
        logical * unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() }.max(96) as i32 / 96
    };
    let (work, whole) = (info.rcWork, info.rcMonitor);
    Anchor {
        icon: [
            work.right - scale(160),
            whole.bottom - scale(40),
            work.right - scale(136),
            whole.bottom - scale(8),
        ],
        work: [work.left, work.top, work.right, work.bottom],
        monitor: [whole.left, whole.top, whole.right, whole.bottom],
        scale: unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() }.max(96) as f32 / 96.,
        overflow: None,
        aside: None,
    }
}

fn tray_callback(app: &Host, hwnd: HWND, w: WPARAM, l: LPARAM) {
    let version_4 = RUNTIME.version_4.load(Ordering::Relaxed);
    let Some(action) = tray_action((l.0 as u32) & 0xffff, version_4) else {
        return;
    };
    // Version 4 gives the anchor point with the event; otherwise the pointer.
    let point = if version_4 {
        POINT {
            x: (w.0 & 0xffff) as u16 as i16 as i32,
            y: ((w.0 >> 16) & 0xffff) as u16 as i16 as i32,
        }
    } else {
        let mut point = POINT::default();
        let _ = unsafe { GetCursorPos(&mut point) };
        point
    };
    let close_card = || dismiss_card(app, Some(hwnd));
    match action {
        TrayAction::Toggle => {
            close_card();
            toggle_main_by_click(app);
        }
        TrayAction::Middle => {
            close_card();
            let action = app.settings().get().alcor.tray_middle_action;
            match action {
                crate::settings::TrayMiddleAction::None => {}
                crate::settings::TrayMiddleAction::ToggleDesktopMonitor => {
                    super::alcor_runtime::toggle_gamebar(app);
                }
                crate::settings::TrayMiddleAction::QuickScreenshot => {
                    let app_c = app.clone();
                    std::thread::spawn(move || super::alcor_runtime::take_screenshot(&app_c));
                }
                crate::settings::TrayMiddleAction::ToggleRecord => {
                    let app_c = app.clone();
                    std::thread::spawn(move || super::alcor_runtime::toggle_record(&app_c));
                }
                crate::settings::TrayMiddleAction::SaveReplay => {
                    let app_c = app.clone();
                    std::thread::spawn(move || super::alcor_runtime::save_replay(&app_c));
                }
            }
        }
        TrayAction::KeyToggle => {
            let mut last = RUNTIME.key_select.lock().unwrap();
            if last.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(300)) {
                return;
            }
            *last = Some(Instant::now());
            drop(last);
            toggle_main_by_click(app);
        }
        TrayAction::Context => {
            close_card();
            if app.settings().get().tray_menu == TrayMenu::Menu {
                tray_menu(app, hwnd);
            } else {
                app.emit(HostEvent::TrayPanel(tray_anchor_at(hwnd, point)));
            }
        }
        TrayAction::CardOpen => {
            if app.settings().get().tray_card {
                delay_card(hwnd, tray_anchor_at(hwnd, point));
            }
        }
        TrayAction::CardClose => close_card(),
        TrayAction::Warm => warm_flyouts(true),
        TrayAction::Press => mark_right_press(),
        TrayAction::Notification => {
            close_card();
            // The dialog first: the window coming back then finds it open
            // and says nothing about the background refresh rate.
            app.emit(HostEvent::ShowUpdate);
            show_main(app);
        }
    }
}

pub(super) unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let transition = super::session_power::message(hwnd, message, w, l);
    if let Some(app) = RUNTIME.host.get() {
        if let Some(paused) = transition {
            app.app().sampler.send(Control::Standby(paused));
            if let Some(worker) = RUNTIME.tray.lock().unwrap().as_ref() {
                worker.set_standby(paused);
            }
            if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
                monitor.power_changed();
            }
        }
        if message != 0 && message == taskbar_created_message() {
            if let Some(worker) = RUNTIME.tray.lock().unwrap().clone() {
                worker.recreate();
            }
            super::alcor_runtime::on_taskbar_created(app);
        }
        if message == TRAY_MESSAGE {
            tray_callback(app, hwnd, w, l);
            return LRESULT(0);
        }
        if message == WM_TIMER && w.0 == CARD_TIMER {
            card_due(app, hwnd);
            return LRESULT(0);
        }
        if message == taskbar::MESSAGE {
            if let Some(action) = taskbar::Action::from(w.0) {
                taskbar_action(app, action);
            }
            return LRESULT(0);
        }
        if message == WM_CLOSE {
            if desk_designer_is_dirty() {
                app.emit(HostEvent::DesignerClosePrompt);
                return LRESULT(0);
            }
            if app.settings().get().close_to_tray {
                if let Some(window) = app.get_window("main") {
                    hide_main(&window);
                }
            } else {
                app.exit(0);
            }
            return LRESULT(0);
        }
        if message == WM_SETFOCUS {
            app.app().sampler.send(Control::Refresh);
            super::hotkey::retry_failed(app);
            // Layer-1 topmost anti-deadlock: if Alcor has pinned an external window,
            // temporarily lift Alcor into the topmost band while focused so it can never be buried.
            if super::alcor_window_ctrl::has_tracked_topmost_window() {
                let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
                if (ex & WS_EX_TOPMOST.0) == 0 {
                    TEMP_MAIN_TOPMOST.store(true, Ordering::Release);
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
        }
        if message == WM_ACTIVATE && (w.0 & 0xffff) == WA_INACTIVE as usize {
            if TEMP_MAIN_TOPMOST.swap(false, Ordering::AcqRel)
                && !USER_ALWAYS_ON_TOP.load(Ordering::Acquire)
            {
                crate::activation::lower_behind_foreground(hwnd, HWND(l.0 as _));
            }
        }
        if message == WM_KILLFOCUS {
            app.emit(HostEvent::Blur);
            if TEMP_MAIN_TOPMOST.swap(false, Ordering::AcqRel)
                && !USER_ALWAYS_ON_TOP.load(Ordering::Acquire)
            {
                crate::activation::lower_behind_foreground(hwnd, HWND::default());
            }
        }
        if message == WM_WTSSESSION_CHANGE {
            match w.0 as u32 {
                WTS_SESSION_LOCK => {
                    super::alcor_runtime::cancel_record_countdown(Some(app));
                    super::alcor_runtime::notify_game_auto();
                    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
                        monitor.power_changed();
                    }
                }
                WTS_SESSION_UNLOCK => {
                    // Wake sampler (from 600s lock-screen sleep), game automation, and media widget immediately.
                    app.app().sampler.send(Control::Refresh);
                    super::alcor_runtime::on_session_unlock();
                    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
                        monitor.power_changed();
                    }
                }
                WTS_REMOTE_CONNECT => {
                    super::alcor_runtime::on_remote_session_change(app, true);
                }
                WTS_REMOTE_DISCONNECT => {
                    super::alcor_runtime::on_remote_session_change(app, false);
                }
                _ => {}
            }
        }
        if message == 0x0320
            || (message == WM_SETTINGCHANGE && is_theme_setting_change(l))
        /* WM_DWMCOLORIZATIONCOLORCHANGED */
        {
            sync_system_theme(app);
            // The taskbar's theme can change apart from the apps'.
            if let Some(worker) = RUNTIME.tray.lock().unwrap().clone() {
                worker.taskbar(taskbar_light());
            }
            super::alcor_runtime::sync_theme(app);
        }
        if message == WM_DISPLAYCHANGE {
            super::alcor_runtime::on_display_change(app);
        }
        if message == WM_POWERBROADCAST {
            super::alcor_runtime::handle_power_broadcast_event(app, w.0 as u32, l.0);
            if matches!(
                w.0 as u32,
                PBT_POWERSETTINGCHANGE | PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND
            ) && let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref()
            {
                monitor.power_changed();
            }
        }
        // Cleanly release DXGI/WASAPI & temp replay segments and mark clean shutdown on logoff/shutdown
        // without clearing the persisted `alcor.replay.enabled` state.
        if message == WM_ENDSESSION && w.0 != 0 {
            super::alcor_runtime::shutdown();
        }
    }
    let result = unsafe { DefSubclassProc(hwnd, message, w, l) };
    // A fade reports the completed change itself (window_motion).
    if message == WM_WINDOWPOSCHANGED && !crate::window_motion::changing_visibility() {
        resync_visibility(hwnd);
    }
    result
}

#[cfg(test)]
mod tray_action_tests {
    use super::{NIN_KEYSELECT, TrayAction, tray_action};
    use windows::Win32::UI::Shell::{
        NIN_BALLOONHIDE, NIN_BALLOONSHOW, NIN_BALLOONTIMEOUT, NIN_BALLOONUSERCLICK, NIN_POPUPCLOSE,
        NIN_POPUPOPEN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_CONTEXTMENU, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
    };

    #[test]
    fn a_right_click_opens_once_with_either_callback_version() {
        assert_eq!(tray_action(WM_RBUTTONUP, true), None);
        assert_eq!(tray_action(WM_CONTEXTMENU, true), Some(TrayAction::Context));
        assert_eq!(tray_action(WM_RBUTTONUP, false), Some(TrayAction::Context));
        for version_4 in [true, false] {
            assert_eq!(
                tray_action(WM_LBUTTONUP, version_4),
                Some(TrayAction::Toggle)
            );
            assert_eq!(tray_action(WM_LBUTTONDOWN, version_4), None);
            assert_eq!(
                tray_action(WM_RBUTTONDOWN, version_4),
                Some(TrayAction::Press)
            );
            assert_eq!(tray_action(WM_MOUSEMOVE, version_4), Some(TrayAction::Warm));
        }
        assert_eq!(
            tray_action(NIN_KEYSELECT, true),
            Some(TrayAction::KeyToggle)
        );
        assert_eq!(tray_action(NIN_POPUPOPEN, true), Some(TrayAction::CardOpen));
        assert_eq!(
            tray_action(NIN_POPUPCLOSE, true),
            Some(TrayAction::CardClose)
        );
        assert_eq!(
            tray_action(NIN_BALLOONUSERCLICK, true),
            Some(TrayAction::Notification)
        );
        // Shown, closed or timed out by itself: nothing to do.
        for event in [NIN_BALLOONSHOW, NIN_BALLOONHIDE, NIN_BALLOONTIMEOUT] {
            assert_eq!(tray_action(event, true), None);
        }
    }
}
