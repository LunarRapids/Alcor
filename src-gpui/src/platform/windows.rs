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

/// Loads the cached `(big, small)` HICON handles for Alcor from the embedded
/// PE icon resource (`1`), falling back to parsing the bundled `icon.ico` bytes
/// in memory so the icon is never lost even if resource lookup fails.
fn cached_app_icons() -> (isize, isize) {
    use std::sync::OnceLock;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, GetSystemMetrics, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED,
        LoadImageW, LookupIconIdFromDirectoryEx, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    };
    use windows::core::PCWSTR;

    static ICONS: OnceLock<(isize, isize)> = OnceLock::new();
    *ICONS.get_or_init(|| unsafe {
        let big_w = GetSystemMetrics(SM_CXICON).max(48);
        let big_h = GetSystemMetrics(SM_CYICON).max(48);
        let sm_w = GetSystemMetrics(SM_CXSMICON).max(16);
        let sm_h = GetSystemMetrics(SM_CYSMICON).max(16);

        let mut big_hicon = 0isize;
        let mut sm_hicon = 0isize;

        if let Ok(module) = GetModuleHandleW(None) {
            let resource = PCWSTR(1usize as *const u16);
            let flags = LR_DEFAULTCOLOR | LR_SHARED;
            if let Ok(big) =
                LoadImageW(Some(module.into()), resource, IMAGE_ICON, big_w, big_h, flags)
            {
                big_hicon = big.0 as isize;
            }
            if let Ok(small) =
                LoadImageW(Some(module.into()), resource, IMAGE_ICON, sm_w, sm_h, flags)
            {
                sm_hicon = small.0 as isize;
            }
        }

        if big_hicon == 0 || sm_hicon == 0 {
            const RAW_ICO: &[u8] = include_bytes!("../../../resources/icons/icon.ico");
            let load_from_ico = |w: i32, h: i32| -> isize {
                let offset =
                    LookupIconIdFromDirectoryEx(RAW_ICO.as_ptr(), true, w, h, LR_DEFAULTCOLOR);
                if offset > 0 && (offset as usize) < RAW_ICO.len() {
                    CreateIconFromResourceEx(
                        &RAW_ICO[offset as usize..],
                        true,
                        0x00030000,
                        w,
                        h,
                        LR_DEFAULTCOLOR,
                    )
                    .map(|h| h.0 as isize)
                    .unwrap_or(0)
                } else {
                    0
                }
            };
            if big_hicon == 0 {
                big_hicon = load_from_ico(big_w, big_h);
            }
            if sm_hicon == 0 {
                sm_hicon = load_from_ico(sm_w, sm_h);
            }
        }
        (big_hicon, sm_hicon)
    })
}

/// Applies Alcor's embedded icon directly onto both the main HWND (`WM_SETICON`)
/// and its window class (`GCLP_HICON` / `GCLP_HICONSM`), and permits `WM_GETICON`
/// across UIPI so Medium-integrity Explorer always renders the Alcor taskbar icon
/// even when Alcor runs elevated or after Explorer restarts.
pub(crate) fn apply_window_icon(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        ChangeWindowMessageFilterEx, GCLP_HICON, GCLP_HICONSM, ICON_BIG, ICON_SMALL, MSGFLT_ALLOW,
        SendMessageW, SetClassLongPtrW, WM_GETICON, WM_SETICON,
    };

    let (big, small) = cached_app_icons();
    unsafe {
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_GETICON, MSGFLT_ALLOW, None);
        if big != 0 {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big)),
            );
            let _ = SetClassLongPtrW(hwnd, GCLP_HICON, big);
        }
        if small != 0 {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small)),
            );
            let _ = SetClassLongPtrW(hwnd, GCLP_HICONSM, small);
        }
    }
}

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
            apply_window_icon(hwnd);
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
            app.emit(HostEvent::TaskManagerReady);
        } else if !args.iter().any(|arg| arg == "--hidden") {
            crate::shell::show_main(app);
        }
    }) {
        log::error!("instance receiver failed: code={}", error.code().0);
    }
}
/// Keeps the main window above other windows (`on`), or returns it to the
/// normal level.
pub(crate) fn keep_on_top(host: &Host, on: bool) {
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
/// Cancels an active crosshair window picker session.
pub(crate) fn cancel_window_picker(host: &Host) {
    crate::window_picker::cancel(host);
}
/// The longest time between the two clicks of a double-click.
pub(crate) fn double_click_time() -> std::time::Duration {
    let ms = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
    std::time::Duration::from_millis(u64::from(ms))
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
