//! Windows integration stays outside the GPUI view model.
use crate::{
    Options,
    native_runtime::{Host, HostEvent},
    sampler::Control,
};
use gpui_kit::{App, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[path = "file_drop.rs"]
mod file_drop;
#[path = "file_picker.rs"]
pub(crate) mod file_picker;

pub(crate) fn attach_window(host: &Host, options: &Options, window: &mut Window, cx: &mut App) {
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
    {
        host.bind_window(windows::Win32::Foundation::HWND(handle.hwnd.get() as _));
    }
    if let Some(native) = host.get_window("main") {
        if options.hidden
            && let Err(error) = native.prepare_hidden_size(options.width, options.height)
        {
            log::warn!(
                "initial native size failed: {}",
                alcor_core::diagnostics::failure(&error.to_string())
            );
        }
        if options.hidden {
            // SetWindowPos dispatches WM_SIZE synchronously while this window is
            // already borrowed. Refresh GPUI's viewport after that callback returns.
            window.bounds_changed(cx);
        }
        if !options.test
            && let (Ok(hwnd), Ok(dir)) = (native.hwnd(), host.path().app_config_dir())
        {
            crate::window_state::install(hwnd, dir.join("preferences.json"));
        }
        crate::shell::follow_visibility(&native);
        if let Ok(hwnd) = native.hwnd() {
            crate::hotkey::install_key_context(hwnd);
            file_drop::install(host, hwnd);
            alcor_service::admin::window_relaunch(&host.config().identifier, hwnd);
            crate::shell::alcor_runtime::apply_window_icon(hwnd);
            crate::window_motion::install(hwnd, crate::shell::resync_visibility);
            crate::activation::install(hwnd);
            if !options.test {
                crate::window_picker::install(host, hwnd);
            }
        }
        crate::shell::apply_theme(host, host.settings().get().theme);

        let hwnd = native.hwnd().expect("native window").0 as isize;
        host.app()
            .sampler
            .send(Control::SetWindowProbe(Box::new(move || {
                crate::shell::sampling_state(windows::Win32::Foundation::HWND(hwnd as _))
            })));
        if !options.test {
            crate::shell::hotkey::init(host, &native);
        }
        if !options.test || crate::shell::test_tray_delay().is_some() {
            let _ = crate::shell::build_tray(host);
        }
        crate::shell::apply_taskbar_monitor(host, &host.settings().get().taskbar_monitor);
        if options.hidden {
            crate::shell::started_hidden(host.app().task_manager_start);
        }
    }
    if let Err(error) = crate::instance::install(host, |app, args| {
        // An administrator start's verified handoff replaces this process.
        if !alcor_core::privilege::is_elevated()
            && alcor_service::admin::trusted_handoff(&app.config().identifier, &args)
        {
            app.exit(0);
            return;
        }
        alcor_service::admin::acknowledge(&args);
        if alcor_service::taskmgr::ready::queue(&args) {
            // Ensure stale standby/desktop_unseen flags from Modern Standby lid wake never
            // stall GPUI's event loop before the 10 s Task Manager replacement handshake.
            if let Some(false) = crate::shell::session_power::wake_for_user_activation() {
                log::info!("sampler: standby=false");
            }
            app.app().sampler.send(Control::Refresh);
            app.emit(HostEvent::TaskManagerReady);
        } else if !args.iter().any(|arg| arg == "--hidden") {
            if let Some(false) = crate::shell::session_power::wake_for_user_activation() {
                log::info!("sampler: standby=false");
            }
            crate::shell::show_main(app);
        }
    }) {
        log::error!("instance receiver failed: code={}", error.code().0);
    }
}
/// Keeps the main window above other windows (`on`), or returns it to the
/// normal level.
pub(crate) fn keep_on_top(host: &Host, on: bool) {
    crate::shell::main_wndproc::set_user_always_on_top(on);
    if let Some(hwnd) = host
        .get_window("main")
        .and_then(|native| native.hwnd().ok())
        && let Err(error) = crate::activation::keep_on_top(hwnd, on)
    {
        alcor_core::diagnostics::warn(
            "keep window on top",
            format!("on={on} code={:#010x}", error.code().0),
        );
    }
}
pub(crate) fn supports_backdrop() -> bool {
    crate::shell::supports_mica()
}
pub(crate) fn is_dark(theme: crate::settings::Theme) -> bool {
    crate::shell::dark(theme)
}
pub(crate) fn system_motion() -> bool {
    crate::shell::animations_enabled()
}
/// `pid`'s front-most taskbar window, its handle and placement, or `None`
/// when none is available.
pub(crate) fn process_window(pid: u32) -> Option<alcor_core::app_windows::ProcessWindow> {
    alcor_core::app_windows::window(pid)
}
/// Starts the crosshair window picker session on the main window.
pub(crate) fn start_window_picker(host: &Host) {
    crate::window_picker::start(host);
}
/// Starts the crosshair window picker session from a touch press-and-drag.
pub(crate) fn start_window_picker_touch(host: &Host) {
    crate::window_picker::start_touch(host);
}
/// Cancels an active crosshair window picker session.
pub(crate) fn cancel_window_picker(host: &Host) {
    crate::window_picker::cancel(host);
}
/// The longest time between the two clicks of a double-click.
pub(crate) fn double_click_time() -> std::time::Duration {
    let ms = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
    std::time::Duration::from_millis(u64::from(ms))
}
fn native(window: &Window) -> Option<windows::Win32::Foundation::HWND> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => {
            Some(windows::Win32::Foundation::HWND(handle.hwnd.get() as _))
        }
        _ => None,
    }
}

pub(crate) fn dark_frame(window: &Window, dark: bool) {
    if let Some(hwnd) = native(window) {
        crate::shell::dark_frame(hwnd, dark);
    }
}

pub(crate) fn show_beneath(
    window: &Window,
    bounds: gpui_kit::gpui::Bounds<gpui_kit::gpui::Pixels>,
) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_BOTTOM, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SetWindowLongPtrW, SetWindowPos, WS_EX_NOACTIVATE,
    };
    if let Some(hwnd) = native(window) {
        let bounds = bounds.to_device_pixels(window.scale_factor());
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                bounds.origin.x.0,
                bounds.origin.y.0,
                bounds.size.width.0,
                bounds.size.height.0,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

pub(crate) fn double_click_distance() -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK,
    };
    unsafe {
        (
            GetSystemMetrics(SM_CXDOUBLECLK),
            GetSystemMetrics(SM_CYDOUBLECLK),
        )
    }
}

pub(crate) const KERNEL_SENSORS_SUPPORTED: bool = alcor_service::driver::SUPPORTED;
pub(crate) const INSTALLER_ARCH: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    "x64"
};

pub(crate) fn update_targets() -> [String; 2] {
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    [platform.clone(), format!("{platform}-nsis")]
}

/// Describes why the current process's window station cannot display windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NonInteractiveSession {
    pub session_id: Option<u32>,
    pub station_flags: Option<u32>,
}

impl NonInteractiveSession {
    pub(crate) fn session_label(&self) -> String {
        self.session_id
            .map_or_else(|| "unknown".into(), |id| id.to_string())
    }

    pub(crate) fn station_flags_label(&self) -> String {
        self.station_flags
            .map_or_else(|| "unavailable".into(), |flags| format!("{flags:#010x}"))
    }
}

impl std::fmt::Display for NonInteractiveSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.session_id {
            Some(id) => write!(
                f,
                "cannot start Alcor in a non-interactive Windows session (session {id}); launch it from an interactive desktop session"
            ),
            None => write!(
                f,
                "cannot start Alcor in a non-interactive Windows session; launch it from an interactive desktop session"
            ),
        }
    }
}

fn window_station_check(
    session_id: Option<u32>,
    station_flags: Option<u32>,
) -> Result<(), NonInteractiveSession> {
    use windows::Win32::UI::WindowsAndMessaging::WSF_VISIBLE;
    if station_flags.is_some_and(|flags| flags & (WSF_VISIBLE as u32) != 0) {
        Ok(())
    } else {
        Err(NonInteractiveSession {
            session_id,
            station_flags,
        })
    }
}

/// Checks whether this process's window station can display desktop windows
/// (`WSF_VISIBLE`). Services, OpenSSH logins and non-interactive scheduled
/// tasks run in Session 0 without a visible window station.
pub(crate) fn require_interactive_desktop() -> Result<(), NonInteractiveSession> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
    };

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    }

    let mut session = 0u32;
    let session_id =
        (unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } != 0).then_some(session);
    let station_flags = unsafe { GetProcessWindowStation() }
        .ok()
        .and_then(|station| {
            let mut flags = USEROBJECTFLAGS::default();
            unsafe {
                GetUserObjectInformationW(
                    HANDLE(station.0),
                    UOI_FLAGS,
                    Some((&raw mut flags).cast()),
                    std::mem::size_of::<USEROBJECTFLAGS>() as u32,
                    None,
                )
            }
            .is_ok()
            .then_some(flags.dwFlags)
        });
    window_station_check(session_id, station_flags)
}

#[cfg(test)]
mod tests {
    use super::{NonInteractiveSession, require_interactive_desktop, window_station_check};
    use windows::Win32::UI::WindowsAndMessaging::WSF_VISIBLE;

    #[test]
    fn visible_window_station_is_accepted_and_non_interactive_is_rejected() {
        assert_eq!(
            window_station_check(Some(1), Some(WSF_VISIBLE as u32)),
            Ok(())
        );
        assert_eq!(
            window_station_check(Some(2), Some((WSF_VISIBLE as u32) | 0x2)),
            Ok(())
        );

        let session0 = window_station_check(Some(0), Some(0)).unwrap_err();
        assert_eq!(
            session0,
            NonInteractiveSession {
                session_id: Some(0),
                station_flags: Some(0),
            }
        );
        assert_eq!(session0.session_label(), "0");
        assert_eq!(session0.station_flags_label(), "0x00000000");
        assert!(session0.to_string().contains("session 0"));

        let missing = window_station_check(None, None).unwrap_err();
        assert_eq!(missing.session_label(), "unknown");
        assert_eq!(missing.station_flags_label(), "unavailable");
        assert!(missing.to_string().contains("non-interactive"));

        // Must never panic regardless of whether tests run on a desktop or over SSH.
        let _ = require_interactive_desktop();
    }
}
