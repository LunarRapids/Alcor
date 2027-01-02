//! Native window lifecycle, backdrop, tray, the taskbar monitor and
//! visibility-driven sampling.
pub(crate) mod alcor_audio_ctrl;
pub(crate) mod alcor_drain_alert;
pub(crate) mod alcor_hw_alert;
pub(crate) mod alcor_media_widget;
pub(crate) mod alcor_popups;
pub(crate) mod alcor_render;
pub(crate) mod alcor_rtss;
pub(crate) mod alcor_runtime;
pub(crate) mod alcor_screenshot;
pub(crate) mod alcor_telemetry;
pub(crate) mod alcor_window_ctrl;
pub(crate) mod desk;
pub(crate) mod displays;
pub(crate) mod flyout;
mod foreground;
mod gdi_icon;
pub(crate) mod hotkey;
pub(crate) mod main_wndproc;
pub(crate) use main_wndproc::set_desk_designer_dirty;
mod pixels;
pub(crate) mod session_power;
mod taskbar;
mod taskbar_draw;
mod tray;
mod tray_icon;
mod tray_identity;

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use windows::{
    Win32::{
        Foundation::*,
        Graphics::Dwm::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{GUID, w},
};

use crate::{
    native_runtime::{Host, HostEvent},
    sampler::{Control, WindowState},
    settings::{Settings, TaskbarMonitor, Theme, Thresholds, ValueFormat},
};

use crate::tray_anchor;
pub(crate) use alcor_view_logic::taskbar_layout::Target as TaskbarTarget;
pub use foreground::{
    dismiss_on_foreground, follow_visibility, hide_main, open_url, resync_visibility, show_main,
    show_main_at_page, started_hidden, toggle_main, window_state,
};
pub(crate) use foreground::{ignored_pointer, ignores_pointer};
pub(crate) use gdi_icon::{TaskbarGroup, TaskbarLook, clear_preview_painter};
pub use gdi_icon::{taskbar_color, taskbar_gaps, taskbar_preview};
pub use main_wndproc::{mark_right_press, right_press, sample_anchor, tray_hover};
pub(crate) use taskbar::{Adjust as TaskbarAdjust, Adjusted as TaskbarAdjusted};
pub(crate) use taskbar_draw::default_family as taskbar_default_family;
pub(crate) use tray_anchor::Anchor;

use foreground::unhook_foreground;
use gdi_icon::NativeTray;
use main_wndproc::{anchor_around, anchor_beside, taskbar_created_message};

pub(super) const TRAY_MESSAGE: u32 = WM_APP + 82;

/// Consolidated host shell runtime state shared across the main window, tray
/// worker, taskbar monitor, and WinEvent foreground hooks.
struct ShellRuntime {
    pub(super) host: OnceLock<Host>,
    pub(super) view: AtomicU8,
    pub(super) has_shown: AtomicBool,
    pub(super) away: Mutex<Option<(bool, Option<Instant>)>>,
    pub(super) update: Mutex<Option<String>>,
    tray: Mutex<Option<Arc<tray::Worker>>>,
    pub(super) taskbar: Mutex<Option<taskbar::Monitor>>,
    pub(super) tray_id: OnceLock<GUID>,
    pub(super) version_4: AtomicBool,
    pub(super) key_select: Mutex<Option<Instant>>,
    pub(super) right_press: Mutex<Option<Instant>>,
    pub(super) card_due: Mutex<Option<Anchor>>,
    pub(super) card_open: AtomicBool,
    /// The card of the readings the taskbar monitor has no room for was
    /// asked for, and not sent away since.
    pub(super) taskbar_card: AtomicBool,
    pub(super) tray_delay: OnceLock<Option<Duration>>,
    pub(super) active_app: AtomicIsize,
    pub(super) active_app_hook: AtomicIsize,
    pub(super) watching_active_app: AtomicBool,
    pub(super) system_dark: AtomicU8,
    pub(super) system_accent: AtomicU64,
    pub(super) warmed: Mutex<Option<Instant>>,
    pub(super) mica_supported: OnceLock<bool>,
    pub(super) os_build: OnceLock<Option<u32>>,
    pub(super) flyout: AtomicBool,
    pub(super) desktop_monitor: AtomicBool,
    pub(super) taskbar_created_msg: OnceLock<u32>,
    pub(super) dismiss: Mutex<Option<(isize, isize, isize)>>,
}

impl ShellRuntime {
    const fn new() -> Self {
        Self {
            host: OnceLock::new(),
            view: AtomicU8::new(WindowState::Hidden as u8),
            has_shown: AtomicBool::new(false),
            away: Mutex::new(None),
            update: Mutex::new(None),
            tray: Mutex::new(None),
            taskbar: Mutex::new(None),
            tray_id: OnceLock::new(),
            version_4: AtomicBool::new(false),
            key_select: Mutex::new(None),
            right_press: Mutex::new(None),
            card_due: Mutex::new(None),
            card_open: AtomicBool::new(false),
            taskbar_card: AtomicBool::new(false),
            tray_delay: OnceLock::new(),
            active_app: AtomicIsize::new(0),
            active_app_hook: AtomicIsize::new(0),
            watching_active_app: AtomicBool::new(false),
            system_dark: AtomicU8::new(0),
            system_accent: AtomicU64::new(0),
            warmed: Mutex::new(None),
            mica_supported: OnceLock::new(),
            os_build: OnceLock::new(),
            flyout: AtomicBool::new(false),
            desktop_monitor: AtomicBool::new(false),
            taskbar_created_msg: OnceLock::new(),
            dismiss: Mutex::new(None),
        }
    }
}

static RUNTIME: ShellRuntime = ShellRuntime::new();

/// Opaque native window handle kept inside `shell` so frontend modules stay
/// free of Win32 imports.
#[derive(Clone, Copy)]
pub(crate) struct WindowHandle(pub(crate) HWND);

impl WindowHandle {
    pub(crate) fn raw(self) -> isize {
        self.0.0 as isize
    }
}

pub(crate) fn hwnd_of(window: &gpui_kit::gpui::Window) -> HWND {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => HWND(handle.hwnd.get() as _),
        _ => HWND::default(),
    }
}

/// The window's title on the desktop, by which tests tell windows apart.
pub(crate) fn window_title(window: &gpui_kit::gpui::Window) -> String {
    let mut title = [0u16; 256];
    let length = unsafe { GetWindowTextW(hwnd_of(window), &mut title) };
    String::from_utf16_lossy(&title[..length.max(0) as usize])
}

/// Raw HWND value of the main Alcor window, or `0` when unavailable.
pub(crate) fn main_hwnd_raw() -> isize {
    RUNTIME
        .host
        .get()
        .and_then(|host| host.get_window("main"))
        .and_then(|win| win.hwnd().ok())
        .map_or(0, |hwnd| hwnd.0 as isize)
}

/// Tells DWM whether a window's native frame/titlebar should use dark mode.
pub(crate) fn dark_frame(hwnd: HWND, dark: bool) {
    let dark = windows::core::BOOL::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of_val(&dark) as u32,
        );
    }
}

pub(crate) fn round_corners(hwnd: HWND) {
    unsafe {
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        );
    }
}

pub(crate) fn is_visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd).as_bool() }
}

/// Fault injection stays inside an explicitly isolated test instance.
pub(crate) fn test_tray_delay() -> Option<Duration> {
    *RUNTIME.tray_delay.get_or_init(|| {
        let args: Vec<_> = std::env::args().collect();
        if !args.iter().any(|arg| arg == "--test")
            || !args.windows(2).any(|pair| {
                pair[0] == "--identifier" && pair[1].starts_with("dev.alcor.taskmanager.test.")
            })
        {
            return None;
        }
        let millis = std::env::var("ALCOR_TEST_TRAY_DELAY_MS")
            .ok()?
            .parse::<u64>()
            .ok()?;
        (1..=10_000)
            .contains(&millis)
            .then(|| Duration::from_millis(millis))
    })
}

pub(super) fn notify_icon(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    if let Some(delay) = test_tray_delay() {
        std::thread::sleep(delay);
        return true;
    }
    unsafe { Shell_NotifyIconW(message, data).as_bool() }
}

/// Whether the taskbar is light (`SystemUsesLightTheme`; dark when unset,
/// as on Windows 10 by default).
pub(crate) fn taskbar_light() -> bool {
    use windows::Win32::System::Registry::*;
    let mut light = 0u32;
    let mut bytes = 4;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut bytes),
        );
    }
    light != 0
}

pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn app_title() -> String {
    alcor_app::config::app_title()
}

pub fn animations_enabled() -> bool {
    let mut enabled = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    enabled.as_bool()
}

pub fn supports_mica() -> bool {
    *RUNTIME.mica_supported.get_or_init(detect_mica)
}

fn detect_mica() -> bool {
    // An HWND swap chain ignores alpha. Paint the theme background in that
    // mode so translucent controls and charts have the intended backdrop.
    if gpui_kit::gpui::windows_opaque_window_requested() {
        return false;
    }
    let build = os_build();
    // Only isolated development tests may substitute the backdrop's OS build.
    // Keep the composition renderer unchanged to exercise the real solid fallback.
    let test_build = if cfg!(debug_assertions) {
        let args: Vec<_> = std::env::args().collect();
        (args.iter().any(|arg| arg == "--test")
            && args.windows(2).any(|pair| {
                pair[0] == "--identifier" && pair[1].starts_with("dev.alcor.taskmanager.test.")
            }))
        .then(|| {
            std::env::var("ALCOR_TEST_BACKDROP_BUILD")
                .ok()?
                .parse()
                .ok()
        })
        .flatten()
    } else {
        None
    };
    supports_system_backdrop(test_build.or(build))
}

/// The Windows build number, as the system reports it whatever the
/// compatibility settings.
fn os_build() -> Option<u32> {
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> NTSTATUS;
    }
    *RUNTIME.os_build.get_or_init(|| {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        unsafe { RtlGetVersion(&mut info) }
            .is_ok()
            .then_some(info.dwBuildNumber)
    })
}

fn supports_system_backdrop(build: Option<u32>) -> bool {
    // The renderer uses DWMWA_SYSTEMBACKDROP_TYPE, introduced in Windows 11 22H2.
    // On build 22000, requesting Mica would leave the transparent surface unfilled.
    build.is_some_and(|build| build >= 22621)
}

pub fn dark(theme: Theme) -> bool {
    match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => {
            use windows::Win32::System::Registry::*;
            let mut light = 1u32;
            let mut bytes = 4;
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
    }
}

/// Fast non-allocating FNV-1a fingerprint of the live Windows accent palette so
/// `WM_SETTINGCHANGE` / `WM_DWMCOLORIZATIONCOLORCHANGED` refreshes the UI only when the
/// effective light/dark mode or accent color actually changed (zero polling).
fn current_accent_fingerprint() -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, s: &str| {
        for &b in s.as_bytes() {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0100_0000_01b3);
        }
        *h ^= 0xff;
        *h = h.wrapping_mul(0x0100_0000_01b3);
    };
    if let Some(a) = alcor_core::theme::accent_colors() {
        mix(&mut h, &a.accent);
        mix(&mut h, &a.light2);
        mix(&mut h, &a.dark1);
    }
    h
}

pub fn apply_theme(app: &Host, theme: Theme) {
    let is_dark = dark(theme);
    RUNTIME
        .system_dark
        .store(if is_dark { 2 } else { 1 }, Ordering::Relaxed);
    RUNTIME
        .system_accent
        .store(current_accent_fingerprint(), Ordering::Relaxed);
    let dark = i32::from(is_dark);
    if let Some(window) = app.get_window("main")
        && let Ok(hwnd) = window.hwnd()
    {
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const i32).cast(),
                4,
            );
        }
    }
    app.emit(HostEvent::ThemeChanged { dark: is_dark });
}

/// Re-evaluates system light/dark mode and live Windows accent color on
/// `WM_SETTINGCHANGE` / `WM_DWMCOLORIZATIONCOLORCHANGED`, refreshing even when an
/// explicit Light/Dark theme is selected so accent color changes apply immediately
/// while skipping redundant wakeups when neither mode nor accent changed.
pub(super) fn sync_system_theme(app: &Host) {
    let theme = app.settings().get().theme;
    let is_dark = dark(theme);
    let code = if is_dark { 2 } else { 1 };
    let accent = current_accent_fingerprint();
    let dark_changed = RUNTIME.system_dark.load(Ordering::Relaxed) != code;
    let accent_changed = RUNTIME.system_accent.load(Ordering::Relaxed) != accent;
    if !dark_changed && !accent_changed {
        return;
    }
    apply_theme(app, theme);
}

pub fn apply_language(app: &Host) {
    if let Some(window) = app.get_window("main") {
        let _ = window.set_title(&app_title());
    }
    set_tray_tooltip(app, &app_title());
    app.emit(HostEvent::LanguageChanged);
}

pub fn build_tray(app: &Host) -> anyhow::Result<()> {
    if app.exit_code().is_some() {
        return Ok(());
    }
    let Some(window) = app.get_window("main") else {
        return Ok(());
    };
    let hwnd = window.hwnd()?.0 as isize;
    let mut slot = RUNTIME.tray.lock().unwrap();
    if let Some(worker) = slot.as_ref() {
        worker.recreate();
        return Ok(());
    }
    let guid = tray_identity::guid(&app.config().identifier, &std::env::current_exe()?);
    let _ = RUNTIME.tray_id.set(guid);
    let mut native = NativeTray::new(hwnd, guid);
    let settings = app.settings().get();
    let tray_needs_live = match settings.tray_icon {
        crate::settings::TrayIcon::Hidden => false,
        crate::settings::TrayIcon::Logo => !settings.tray_card,
        _ => true,
    };
    alcor_core::qos::set_tray_live_readings(tray_needs_live);
    apply_thresholds_enabled(settings.alcor.thresholds_enabled);
    TRAY_STATUS_DOT_ENABLED.store(settings.alcor.tray_status_dot, Ordering::Release);
    let initial = tray::Update {
        title: app_title(),
        hidden: settings.tray_icon == crate::settings::TrayIcon::Hidden,
        look: settings.tray_icon,
        tip: !settings.tray_card,
        light: taskbar_light(),
        badge: desired_tray_badge(),
        ..Default::default()
    };
    let worker =
        tray::Worker::spawn(initial, move |update| native.write(update)).inspect_err(|error| {
            alcor_core::diagnostics::warn(
                "tray worker creation",
                alcor_core::diagnostics::io(error),
            )
        })?;
    worker.thresholds(&settings.thresholds);
    worker.style(
        settings.tray_icon != crate::settings::TrayIcon::Hidden,
        settings.tray_icon,
        settings.tray_metric,
        !settings.tray_card,
    );
    worker.badge(desired_tray_badge());
    *slot = Some(Arc::new(worker));
    drop(slot);
    alcor_runtime::init(app, HWND(hwnd as _));
    Ok(())
}

pub fn shutdown(_app: &Host) {
    alcor_runtime::shutdown();
    unhook_foreground();
    clear_preview_painter();
    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().take() {
        monitor.close(Duration::from_millis(200));
    }
    if let Some(worker) = RUNTIME.tray.lock().unwrap().take() {
        worker.shutdown(Duration::from_millis(100));
    }
}

/// Puts the taskbar monitor on the taskbar, takes it off, or moves it, as
/// its settings say. A test instance (`--test`) puts it on a stand-in
/// taskbar of its own and never touches the shell's.
pub fn apply_taskbar_monitor(app: &Host, monitor: &TaskbarMonitor) {
    let mut running = RUNTIME.taskbar.lock().unwrap();
    if !monitor.enabled {
        // Waited for outside the lock: the interface hands it readings.
        let stopping = running.take();
        drop(running);
        if let Some(stopping) = stopping {
            stopping.close(Duration::from_millis(200));
        }
        return;
    }
    let look = TaskbarLook::from(monitor);
    let place = monitor.place;
    if let Some(running) = running.as_ref() {
        running.place(
            place,
            monitor.offsets,
            look,
            monitor.display.clone(),
            monitor.font.clone(),
        );
        return;
    }
    let Some(main) = app.get_window("main").and_then(|window| window.hwnd().ok()) else {
        return;
    };
    let test = std::env::args().any(|arg| arg == "--test");
    match taskbar::Monitor::spawn(
        main,
        place,
        monitor.offsets,
        look,
        monitor.display.clone(),
        monitor.font.clone(),
        test,
    ) {
        Ok(started) => *running = Some(started),
        Err(error) => alcor_core::diagnostics::warn(
            "taskbar monitor creation",
            alcor_core::diagnostics::io(&error),
        ),
    }
}

/// Wakes the taskbar monitor thread immediately so it re-evaluates taskbar room
/// after the taskbar media widget moves sides, resizes, or hides.
pub(super) fn nudge_taskbar_monitor() {
    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
        monitor.look();
    }
}

/// Notifies the taskbar monitor when the effective AC/DC power policy changes
/// (including manual `PowerPolicyMode` switches) so its check timer updates immediately.
pub(super) fn taskbar_power_changed() {
    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
        monitor.power_changed();
    }
}

/// Puts a test instance's stand-in taskbars, and the taskbar monitor with
/// them, on an edge of the primary display: "bottom", "top", "left" or
/// "right"; false for another.
pub fn set_test_taskbar_edge(edge: &str) -> bool {
    use tray_anchor::Edge;
    let edge = match edge {
        "bottom" => Edge::Bottom,
        "top" => Edge::Top,
        "left" => Edge::Left,
        "right" => Edge::Right,
        _ => return false,
    };
    taskbar::set_test_edge(edge);
    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
        monitor.look();
    }
    true
}

/// Makes a test instance's stand-in taskbars `length` logical pixels long
/// along their edge, or as long as before for none, and the taskbar monitor
/// looks for its room on them again.
pub fn set_test_taskbar_length(length: Option<i32>) {
    taskbar::set_test_length(length);
    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
        monitor.look();
    }
}

/// The readings the taskbar monitor has no room for, by their keys as
/// saved, in its order: all of them while none fits, none while it is not
/// on a taskbar.
pub fn taskbar_cut() -> Vec<String> {
    taskbar::cut()
}

/// Where the taskbar monitor lies, as the settings page offers its offset;
/// asked, the monitor keeps working it out for a few seconds more (the page
/// asks each time it is drawn) and says when it changes
/// (`HostEvent::TaskbarReach`). None while the monitor shows nowhere or has
/// not worked it out yet.
pub fn taskbar_reach() -> Option<taskbar::Reach> {
    let (reach, watched) = taskbar::watch_reach();
    if !watched && let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
        monitor.wake();
    }
    reach
}

/// Asks something of the taskbar monitor being moved along the taskbar by
/// hand: to begin, move or end (`HostEvent::TaskbarAdjust` follows).
pub fn taskbar_adjust(ask: TaskbarAdjust) {
    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
        monitor.adjust(ask);
    }
}

/// The taskbar monitor being moved along the taskbar, as last laid out;
/// none while it is not being moved.
pub fn taskbar_adjusted() -> Option<TaskbarAdjusted> {
    taskbar::adjusted()
}

/// Where `monitor` sits on its taskbar: its chosen place, or the taskbar's usual one.
pub fn taskbar_place(monitor: &TaskbarMonitor) -> crate::settings::TaskbarPlace {
    monitor
        .place
        .unwrap_or_else(|| taskbar_usual_place(&monitor.display))
}

/// Where the monitor sits on the taskbar of `display` while no place was chosen.
pub fn taskbar_usual_place(display: &str) -> crate::settings::TaskbarPlace {
    let test = std::env::args().any(|arg| arg == "--test");
    taskbar::usual_place(display, test)
}

/// New readings for the taskbar monitor, one group per metric it shows.
pub fn set_taskbar_readings(groups: Vec<TaskbarGroup>, format: ValueFormat) {
    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
        monitor.readings(groups, format);
    }
}

/// Where the taskbar monitor's panel opens: over the monitor, as a tray
/// flyout over the tray icon; none while the monitor does not show.
pub fn taskbar_monitor_anchor() -> Option<Anchor> {
    taskbar::shown_rect().map(anchor_of)
}

/// The taskbar monitor's window on screen, physical pixels (left, top,
/// right, bottom), while it shows.
pub fn taskbar_monitor_rect() -> Option<[i32; 4]> {
    taskbar::shown_rect()
}

/// Returns the `HMONITOR` hosting the taskbar monitor (`0` when hidden or unavailable).
pub fn taskbar_monitor_hmon() -> isize {
    let Some([l, t, r, b]) = taskbar::shown_rect() else {
        return 0;
    };
    let pt = windows::Win32::Foundation::POINT {
        x: (l + r) / 2,
        y: (t + b) / 2,
    };
    unsafe {
        windows::Win32::Graphics::Gdi::MonitorFromPoint(
            pt,
            windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
        )
    }
    .0 as isize
}

/// True when the taskbar monitor detail card was opened by a touch tap.
pub fn taskbar_card_touch_opened() -> bool {
    taskbar::touch_card_opened()
}

/// Clears the touch-opened state on the taskbar monitor detail card.
pub fn clear_taskbar_card_touch_opened() {
    taskbar::clear_touch_card_opened();
}

/// What the pointer rests on in the taskbar monitor (a block of readings
/// of one device, by its first, or the mark counting those cut), and where
/// the card about it opens: beside it, as a tray flyout beside the tray
/// icon.
pub fn taskbar_hovered() -> Option<(TaskbarTarget, Anchor)> {
    let hovered = taskbar::hovered()?;
    Some((hovered.target, anchor_of(hovered.rect)))
}

/// The block `target` is in and where the card about it opens while the
/// taskbar monitor shows it, as if the pointer rested there: for tests,
/// whose instances do not receive the system's pointer (`taskbarCard`).
pub fn rest_on_test_taskbar(target: TaskbarTarget) -> Option<(TaskbarTarget, Anchor)> {
    let (target, anchor) = taskbar::spot(&target)
        .map(|(block, rect)| (block, anchor_of(rect)))
        .or_else(|| taskbar_monitor_anchor().map(|anchor| (target, anchor)))?;
    // Synthetic rests bypass the native Rest message that arms the close event.
    RUNTIME.taskbar_card.store(true, Ordering::Relaxed);
    Some((target, test_work(anchor, *TEST_WORK.lock().unwrap())))
}

/// How tall the work area is that a test's cards of the taskbar monitor
/// open in, logical pixels; none for their display's (`taskbarWork`).
static TEST_WORK: Mutex<Option<i32>> = Mutex::new(None);

/// Has a test's cards of the taskbar monitor open in a work area `height`
/// logical pixels tall, or in their display's for none: what fits in a
/// card then does not depend on the display the test runs on.
pub fn set_test_taskbar_work(height: Option<i32>) {
    *TEST_WORK.lock().unwrap() = height;
}

/// `anchor` with a work area `height` logical pixels tall, or as it is for
/// none: its edge by the taskbar kept (the top for a taskbar at the top,
/// the bottom otherwise), and no taller than the display's.
fn test_work(mut anchor: Anchor, height: Option<i32>) -> Anchor {
    let Some(height) = height else {
        return anchor;
    };
    let height = (height as f32 * anchor.scale).round() as i32;
    let [left, top, right, bottom] = anchor.work;
    anchor.work = if anchor.edge() == tray_anchor::Edge::Top {
        [left, top, right, bottom.min(top + height)]
    } else {
        [left, top.max(bottom - height), right, bottom]
    };
    anchor
}

/// A test's pointer on `target` of the taskbar monitor, or off the monitor
/// for none: what it is on lights up as under the system's pointer
/// (`taskbarHover`).
pub fn set_test_taskbar_hover(target: Option<TaskbarTarget>) {
    if let Some(monitor) = RUNTIME.taskbar.lock().unwrap().as_ref() {
        monitor.test_hover(target);
    }
}

/// What lit up under the pointer as the taskbar monitor was last drawn
/// (a block of readings, by its first, or the mark), and where in its
/// window, physical pixels (left, top, right, bottom): all of it, and each
/// part (`Glow::rects`).
pub fn taskbar_lit() -> Option<(TaskbarTarget, [i32; 4], Vec<[i32; 4]>)> {
    taskbar::lit().map(|lit| (lit.target.clone(), lit.bounds(), lit.rects))
}

fn anchor_of(rect: [i32; 4]) -> Anchor {
    anchor_around(rect_of(rect))
}

/// What the pointer rests on in the desktop monitor (a group, by its first
/// reading's key), and where the card about it opens: beside the monitor,
/// level with the group.
pub fn desk_hovered() -> Option<(String, Anchor)> {
    let hovered = desk::hovered()?;
    Some((hovered.reading.clone(), anchor_beside_desk(&hovered)))
}

/// Where the card of the desktop monitor's group whose first reading is
/// `reading` opens while the monitor shows it, as if the pointer rested
/// there: for tests (`desktopCard`).
pub fn desk_spot(reading: &str) -> Option<Anchor> {
    desk::spot(reading).map(|placed| anchor_beside_desk(&placed))
}

/// The desktop monitor's client area on screen, physical pixels (left,
/// top, right, bottom), while it shows.
pub fn desk_monitor_rect() -> Option<[i32; 4]> {
    desk::shown_rect()
}

fn anchor_beside_desk(placed: &desk::Placed) -> Anchor {
    anchor_beside(rect_of(placed.part), rect_of(placed.window))
}

fn rect_of([left, top, right, bottom]: [i32; 4]) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

/// Where the pointer is on screen, physical pixels.
pub fn cursor() -> [i32; 2] {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    [point.x, point.y]
}

/// The display the taskbar monitor was put on (empty for the primary one)
/// and whether the primary display's taskbar stands in for its; none while
/// it is not shown.
pub fn taskbar_monitor_on() -> Option<(String, bool)> {
    taskbar::shown_on()
}

pub fn set_tray_tooltip(_app: &Host, text: &str) {
    if let Some(worker) = RUNTIME.tray.lock().unwrap().clone() {
        worker.title(text);
    }
}

pub fn set_flyout_open(open: bool) {
    RUNTIME.flyout.store(open, Ordering::Relaxed);
    alcor_core::qos::set_flyout_open(open || RUNTIME.card_open.load(Ordering::Relaxed));
}

pub(crate) fn flyout_open() -> bool {
    RUNTIME.flyout.load(Ordering::Relaxed)
}

pub(crate) fn set_card_open(open: bool) {
    let was = RUNTIME.card_open.swap(open, Ordering::Relaxed);
    alcor_core::qos::set_flyout_open(open || RUNTIME.flyout.load(Ordering::Relaxed));
    if open
        && !was
        && let Some(app) = RUNTIME.host.get()
    {
        app.app().sampler.send(Control::Refresh);
    }
}

pub fn set_desktop_monitor_shown(shown: bool) {
    let before = RUNTIME.desktop_monitor.swap(shown, Ordering::Relaxed);
    // Shown while the window is away: a fresh sample at the faster pace.
    if shown
        && !before
        && let Some(app) = RUNTIME.host.get()
    {
        app.app().sampler.send(Control::Refresh);
    }
}

/// The window's state as the sampler paces itself by it.
pub fn sampling_state(hwnd: HWND) -> WindowState {
    if RUNTIME.flyout.load(Ordering::Relaxed)
        || RUNTIME.desktop_monitor.load(Ordering::Relaxed)
        || taskbar::live()
    {
        WindowState::Shown
    } else {
        window_state(hwnd)
    }
}

/// Whether threshold alert coloring is enabled for the tray icon.
static TRAY_LIMITS_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

pub(super) fn tray_limits_enabled() -> bool {
    TRAY_LIMITS_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The limits that colour the readings, as saved: the tray icon follows
/// them with its next sample (the monitors follow the interface's copy).
pub fn apply_thresholds(thresholds: &Thresholds) {
    if let Some(worker) = RUNTIME.tray.lock().unwrap().clone() {
        worker.thresholds(thresholds);
    }
}

/// Master switch for threshold alert coloring on the tray icon.
pub fn apply_thresholds_enabled(enabled: bool) {
    TRAY_LIMITS_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

/// A new sample for the tray icon and the CPU/memory tooltip.
pub fn set_tray_reading(snapshot: &alcor_core::Snapshot) {
    if !alcor_core::qos::tray_live_readings() {
        return;
    }
    if let Some(worker) = RUNTIME.tray.lock().unwrap().clone() {
        let sample = tray::Sample::from(snapshot);
        worker.reading(&sample.title(), sample);
    }
}

/// The tray icon's look, its hover card and what a right click opens.
pub fn apply_tray(settings: &Settings) {
    let tray_needs_live = match settings.tray_icon {
        crate::settings::TrayIcon::Hidden => false,
        crate::settings::TrayIcon::Logo => !settings.tray_card,
        _ => true,
    };
    let prev = alcor_core::qos::tray_live_readings();
    alcor_core::qos::set_tray_live_readings(tray_needs_live);
    if let Some(app) = RUNTIME.host.get() {
        alcor_runtime::sync_monitor_hardware_mask_from_settings(settings, &app.app().sampler);
        if !prev && tray_needs_live {
            app.app().sampler.send(crate::sampler::Control::Refresh);
        }
    }
    if let Some(worker) = RUNTIME.tray.lock().unwrap().clone() {
        worker.style(
            settings.tray_icon != crate::settings::TrayIcon::Hidden,
            settings.tray_icon,
            settings.tray_metric,
            !settings.tray_card,
        );
    }
    if !settings.tray_card
        && RUNTIME.card_open.swap(false, Ordering::Relaxed)
        && let Some(app) = RUNTIME.host.get()
    {
        app.emit(HostEvent::TrayCard {
            open: false,
            anchor: None,
        });
    }
}

/// `text` in a fixed-size, null-terminated UTF-16 field, cut between characters.
pub(super) fn fill_wide(field: &mut [u16], text: &str) {
    let mut at = 0;
    for c in text.chars() {
        let mut units = [0u16; 2];
        let units = c.encode_utf16(&mut units);
        if at + units.len() >= field.len() {
            break;
        }
        field[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    if let Some(end) = field.get_mut(at) {
        *end = 0;
    }
}

/// A Windows notification from the tray icon that an update waits; a click
/// on it shows the window with the update dialog (`TrayAction::Notification`).
/// Windows shows it under the program's name and icon, with no registration:
/// it drops notifications of an AppUserModelID that only the registry names,
/// and only an installation has a Start menu shortcut to name one.
pub fn notify_update(title: &str, text: &str) {
    if let Some(worker) = RUNTIME.tray.lock().unwrap().clone() {
        worker.notify(title, text);
    }
}

/// Whether the priority-ordered top-right tray status dot is enabled.
static TRAY_STATUS_DOT_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

pub fn apply_tray_status_dot(enabled: bool) {
    TRAY_STATUS_DOT_ENABLED.store(enabled, Ordering::Release);
    sync_tray_badge();
}

pub(super) fn desired_tray_badge() -> tray_icon::TrayBadge {
    if !TRAY_STATUS_DOT_ENABLED.load(Ordering::Acquire) {
        return tray_icon::TrayBadge::None;
    }
    if alcor_runtime::is_recording() {
        tray_icon::TrayBadge::Recording
    } else if alcor_runtime::is_replay_active() {
        tray_icon::TrayBadge::Replay
    } else if RUNTIME.update.lock().unwrap().is_some() {
        tray_icon::TrayBadge::Update
    } else {
        tray_icon::TrayBadge::None
    }
}

pub fn set_tray_update(_app: &Host, version: Option<&str>) {
    *RUNTIME.update.lock().unwrap() = version.map(str::to_owned);
    sync_tray_badge();
}

pub fn sync_tray_badge() {
    let badge = desired_tray_badge();
    if let Some(worker) = RUNTIME.tray.lock().unwrap().clone() {
        worker.badge(badge);
    }
}

#[cfg(test)]
mod backdrop_tests {
    use super::supports_system_backdrop;

    #[test]
    fn system_backdrop_requires_the_api_available_since_windows_11_22h2() {
        for build in [None, Some(19045), Some(22000), Some(22620)] {
            assert!(!supports_system_backdrop(build), "build={build:?}");
        }
        for build in [22621, 22631, 26100] {
            assert!(supports_system_backdrop(Some(build)), "build={build}");
        }
    }
}
