//! Session lock, Remote Desktop, display-off and suspend coordination on the main window.
//!
//! Keeps Alcor's frame clock paused while nobody can see the desktop (locked session or
//! local display off outside Remote Desktop) and pauses sampling/workers during system
//! suspend or Modern Standby display-off without breaking Remote Desktop sessions.

use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::{
        Power::{GetPwrCapabilities, POWERBROADCAST_SETTING, SYSTEM_POWER_CAPABILITIES},
        RemoteDesktop::{
            NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
            WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSDisconnected, WTSFreeMemory,
            WTSINFOEXW, WTSQuerySessionInformationW, WTSRegisterSessionNotification,
            WTSSessionInfoEx, WTSUnRegisterSessionNotification,
        },
        SystemServices::GUID_CONSOLE_DISPLAY_STATE,
    },
    UI::WindowsAndMessaging::{
        PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
        WA_INACTIVE, WM_ACTIVATE, WM_NCDESTROY, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE,
        WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT,
        WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    },
};
use windows::core::PWSTR;

static SESSION_EVENTS: AtomicBool = AtomicBool::new(false);
static LOCK: AtomicU8 = AtomicU8::new(0);
static SESSION: AtomicU8 = AtomicU8::new(0);
static DISPLAY: AtomicU8 = AtomicU8::new(0);
static POWER: AtomicU8 = AtomicU8::new(0);

/// Whether the machine supports Modern Standby (AoAc).
static MODERN: OnceLock<bool> = OnceLock::new();

const LOCKED: u8 = 1;
const UNLOCKED: u8 = 2;
const DISPLAY_OFF: u8 = 1;
const REMOTE: u8 = 2;

fn pause_sampling(suspended: bool, display: u8, modern_standby: bool, session: u8) -> bool {
    suspended || (modern_standby && display == DISPLAY_OFF && session != REMOTE)
}

/// Whether nobody can see this session's desktop: the lock screen covers it,
/// or the display it is on is off. A connected remote session uses the client's
/// display regardless of the console monitor's state. An unknown state counts
/// as seen.
fn desktop_unseen(lock: u8, display: u8, session: u8) -> bool {
    lock == LOCKED || (display == DISPLAY_OFF && session != REMOTE)
}

/// Returns whether the active session is currently connected over Remote Desktop.
pub(crate) fn is_remote_session() -> bool {
    match SESSION.load(Relaxed) {
        REMOTE => true,
        0 => query_session().1 == REMOTE,
        _ => false,
    }
}

/// Registers WTS session lock/unlock and Remote Desktop notifications on `hwnd`.
pub(crate) fn register(hwnd: HWND) {
    if unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }.is_ok() {
        SESSION_EVENTS.store(true, Relaxed);
    }
}

fn sync() -> Option<bool> {
    let display = DISPLAY.load(Relaxed);
    let session = match SESSION.load(Relaxed) {
        // No session event has arrived since Alcor started. Query Windows only
        // when the console display is off, sparing ordinary local startups.
        0 if display == DISPLAY_OFF => query_session().1,
        known => known,
    };
    // Test instances drive their own visibility rather than tracking the host session.
    if !gpui_kit::gpui::windows_system_pointer_ignored() {
        gpui_windows::set_desktop_unseen(desktop_unseen(LOCK.load(Relaxed), display, session));
    }
    sync_sampling(display, session)
}

fn sync_sampling(display: u8, session: u8) -> Option<bool> {
    let modern = *MODERN.get_or_init(|| {
        let mut caps = SYSTEM_POWER_CAPABILITIES::default();
        unsafe { GetPwrCapabilities(&mut caps) != 0 && caps.AoAc != 0 }
    });
    let paused = pause_sampling(POWER.load(Relaxed) != 0, display, modern, session);
    alcor_core::standby::set_paused(paused).then_some(paused)
}

fn screen(l: LPARAM) -> Option<u8> {
    if l.0 == 0 {
        return None;
    }
    // SAFETY: `PBT_POWERSETTINGCHANGE` passes a valid `POWERBROADCAST_SETTING`.
    let data = unsafe { &*(l.0 as *const POWERBROADCAST_SETTING) };
    if data.PowerSetting != GUID_CONSOLE_DISPLAY_STATE || data.DataLength < 4 {
        return None;
    }
    let state = unsafe { *(data.Data.as_ptr().cast::<u32>()) };
    Some(state as u8 + 1)
}

/// Recovers from stale `DISPLAY_OFF` / `POWER` flags when explicit interactive
/// user activity proves the desktop is awake (e.g. session unlock, Task Manager
/// replacement activation, or non-locked lid open). Returns `Some(false)` if
/// standby sampling was unpaused.
pub(crate) fn wake_for_user_activation() -> Option<bool> {
    POWER.store(0, Relaxed);
    if DISPLAY.load(Relaxed) == DISPLAY_OFF {
        DISPLAY.store(2, Relaxed);
    }
    alcor_core::qos::set_display_on(true);
    if LOCK.load(Relaxed) == LOCKED && read_session().0 != LOCKED {
        LOCK.store(UNLOCKED, Relaxed);
        alcor_core::qos::set_session_locked(false);
    }
    sync()
}

/// Promotes `DISPLAY` from `DISPLAY_OFF` when the laptop lid opens and the
/// session is not locked/suspended, guarding against Modern Standby sequences
/// where `GUID_CONSOLE_DISPLAY_STATE(1)` is omitted or reordered.
pub(crate) fn on_lid_opened() -> Option<bool> {
    if POWER.load(Relaxed) != 0 || LOCK.load(Relaxed) == LOCKED {
        return None;
    }
    if DISPLAY.load(Relaxed) == DISPLAY_OFF {
        DISPLAY.store(2, Relaxed);
    }
    alcor_core::qos::set_display_on(true);
    sync()
}

/// Processes session/power messages on the main window.
/// Returns `Some(true)` when sampling just entered standby, `Some(false)` when
/// it just resumed from standby, or `None` when standby state did not change.
pub(crate) fn message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Option<bool> {
    match (msg, w.0 as u32) {
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => {
            LOCK.store(LOCKED, Relaxed);
            alcor_core::qos::set_session_locked(true);
        }
        (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => {
            LOCK.store(UNLOCKED, Relaxed);
            alcor_core::qos::set_session_locked(false);
            POWER.store(0, Relaxed);
            if DISPLAY.load(Relaxed) == DISPLAY_OFF {
                DISPLAY.store(2, Relaxed);
            }
            alcor_core::qos::set_display_on(true);
        }
        (WM_WTSSESSION_CHANGE, WTS_CONSOLE_CONNECT) => {
            SESSION.store(1, Relaxed);
        }
        (WM_WTSSESSION_CHANGE, WTS_REMOTE_CONNECT) => {
            SESSION.store(REMOTE, Relaxed);
            alcor_core::qos::set_display_on(true);
        }
        (WM_WTSSESSION_CHANGE, WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT) => {
            SESSION.store(3, Relaxed);
            if DISPLAY.load(Relaxed) == DISPLAY_OFF {
                alcor_core::qos::set_display_on(false);
            }
        }
        (WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE) => {
            let value = screen(l)?;
            let old = DISPLAY.swap(value, Relaxed);
            if old == 0 || old == value {
                return sync();
            }
        }
        (WM_POWERBROADCAST, PBT_APMSUSPEND) => {
            POWER.store(1, Relaxed);
        }
        (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) => {
            POWER.store(0, Relaxed);
        }
        // An activated window is on screen: recover if an unlock or display-on broadcast was missed.
        (WM_ACTIVATE, state)
            if state & 0xffff != WA_INACTIVE
                && (LOCK.load(Relaxed) == LOCKED
                    || DISPLAY.load(Relaxed) == DISPLAY_OFF
                    || POWER.load(Relaxed) != 0
                    || !alcor_core::qos::is_display_on()) =>
        {
            if LOCK.load(Relaxed) == LOCKED {
                if read_session().0 == LOCKED {
                    return None;
                }
                LOCK.store(UNLOCKED, Relaxed);
                alcor_core::qos::set_session_locked(false);
            }
            POWER.store(0, Relaxed);
            if DISPLAY.load(Relaxed) == DISPLAY_OFF {
                DISPLAY.store(2, Relaxed);
            }
            alcor_core::qos::set_display_on(true);
        }
        (WM_NCDESTROY, _) => {
            if SESSION_EVENTS.swap(false, Relaxed) {
                let _ = unsafe { WTSUnRegisterSessionNotification(hwnd) };
            }
            SESSION.store(0, Relaxed);
            LOCK.store(0, Relaxed);
            alcor_core::qos::set_session_locked(false);
            DISPLAY.store(0, Relaxed);
            POWER.store(0, Relaxed);
            gpui_windows::set_desktop_unseen(false);
            return alcor_core::standby::set_paused(false).then_some(false);
        }
        _ => return None,
    }
    sync()
}

fn query_session() -> (u8, u8) {
    let (locked, session) = read_session();
    if SESSION_EVENTS.load(Relaxed) {
        let _ = LOCK.compare_exchange(0, locked, Relaxed, Relaxed);
        let _ = SESSION.compare_exchange(0, session, Relaxed, Relaxed);
        let eff_lock = LOCK.load(Relaxed);
        if eff_lock != 0 {
            alcor_core::qos::set_session_locked(eff_lock == LOCKED);
        }
        return (eff_lock, SESSION.load(Relaxed));
    }
    if locked != 0 {
        alcor_core::qos::set_session_locked(locked == LOCKED);
    }
    (locked, session)
}

fn read_session() -> (u8, u8) {
    let mut data = PWSTR::null();
    let mut bytes = 0;
    let result = unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut data,
            &mut bytes,
        )
    };
    if result.is_err() || data.is_null() {
        return (0, 0);
    }
    unsafe {
        let info = data.0.cast::<WTSINFOEXW>();
        let state = if bytes as usize >= size_of::<WTSINFOEXW>() && (*info).Level == 1 {
            let level = &(*info).Data.WTSInfoExLevel1;
            let locked = match level.SessionFlags as u32 {
                WTS_SESSIONSTATE_LOCK => LOCKED,
                WTS_SESSIONSTATE_UNLOCK => UNLOCKED,
                _ => 0,
            };
            let session = if level.SessionState == WTSDisconnected {
                3
            } else if level
                .WinStationName
                .starts_with(&[b'R' as u16, b'D' as u16, b'P' as u16])
            {
                REMOTE
            } else {
                1
            };
            (locked, session)
        } else {
            (0, 0)
        };
        WTSFreeMemory(data.0.cast());
        state
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sampling_waits_for_resume_and_on_modern_standby_for_display_return() {
        for display in 0..=3 {
            for session in [0, 1, 3] {
                assert!(super::pause_sampling(true, display, false, session));
                assert!(super::pause_sampling(true, display, true, session));
                assert!(!super::pause_sampling(false, display, false, session));
                assert_eq!(
                    super::pause_sampling(false, display, true, session),
                    display == 1
                );
            }
            for modern in [false, true] {
                assert!(super::pause_sampling(true, display, modern, super::REMOTE));
                assert!(!super::pause_sampling(
                    false,
                    display,
                    modern,
                    super::REMOTE
                ));
            }
        }
    }

    #[test]
    fn the_desktop_is_unseen_while_locked_or_on_a_dark_display_of_its_own() {
        for session in 0..=3 {
            for display in 0..=3 {
                assert!(super::desktop_unseen(super::LOCKED, display, session));
                for lock in [0, super::UNLOCKED] {
                    assert_eq!(
                        super::desktop_unseen(lock, display, session),
                        display == super::DISPLAY_OFF && session != super::REMOTE
                    );
                }
            }
        }
    }

    #[test]
    fn lid_open_and_user_activation_heal_stale_display_off_without_bypassing_lock() {
        use std::sync::atomic::Ordering::Relaxed;

        let saved_lock = super::LOCK.load(Relaxed);
        let saved_display = super::DISPLAY.load(Relaxed);
        let saved_power = super::POWER.load(Relaxed);
        let saved_session = super::SESSION.load(Relaxed);
        let saved_qos_display = alcor_core::qos::is_display_on();
        let saved_qos_locked = alcor_core::qos::is_session_locked();

        // While locked, opening the lid must keep DISPLAY_OFF and qos display off so
        // Secure Desktop does not wake desktop/replay early.
        super::LOCK.store(super::LOCKED, Relaxed);
        super::DISPLAY.store(super::DISPLAY_OFF, Relaxed);
        super::POWER.store(0, Relaxed);
        super::SESSION.store(1, Relaxed);
        alcor_core::qos::set_display_on(false);
        alcor_core::qos::set_session_locked(true);
        assert_eq!(super::on_lid_opened(), None);
        assert_eq!(super::DISPLAY.load(Relaxed), super::DISPLAY_OFF);
        assert!(!alcor_core::qos::is_display_on());

        // While unlocked and not suspended, lid open self-heals stale DISPLAY_OFF.
        super::LOCK.store(super::UNLOCKED, Relaxed);
        alcor_core::qos::set_session_locked(false);
        let _ = super::on_lid_opened();
        assert_eq!(super::DISPLAY.load(Relaxed), 2);
        assert!(alcor_core::qos::is_display_on());

        // Explicit user activation self-heals both stale POWER and DISPLAY_OFF.
        super::POWER.store(1, Relaxed);
        super::DISPLAY.store(super::DISPLAY_OFF, Relaxed);
        alcor_core::qos::set_display_on(false);
        let _ = super::wake_for_user_activation();
        assert_eq!(super::POWER.load(Relaxed), 0);
        assert_eq!(super::DISPLAY.load(Relaxed), 2);
        assert!(alcor_core::qos::is_display_on());

        // Restore global atomics.
        super::LOCK.store(saved_lock, Relaxed);
        super::DISPLAY.store(saved_display, Relaxed);
        super::POWER.store(saved_power, Relaxed);
        super::SESSION.store(saved_session, Relaxed);
        alcor_core::qos::set_display_on(saved_qos_display);
        alcor_core::qos::set_session_locked(saved_qos_locked);
        let _ = super::sync();
    }
}
