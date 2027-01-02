//! A user-requested activation can rise above an obstructing topmost window.
//! The temporary elevation ends when this window loses activation or hides.
//! Keeping the window on top (`keep_on_top`) is the user's own choice and
//! stays until it is turned off.
use std::cell::Cell;
#[cfg(test)]
mod pressure_tests;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        System::{
            StationsAndDesktops::{EnumDesktopWindows, GetThreadDesktop},
            Threading::{GetCurrentProcessId, GetCurrentThreadId},
        },
        UI::{
            Input::KeyboardAndMouse::SetFocus,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::BOOL,
};

const SUBCLASS: usize = 0x4143_5456;
const REQUEST: u32 = WM_APP + 0x48;
struct State {
    raised: Cell<bool>,
}

fn state(hwnd: HWND) -> Option<*const State> {
    crate::subclass::data(hwnd, Some(procedure), SUBCLASS).map(|value| value as *const State)
}

pub(crate) fn install(hwnd: HWND) {
    if state(hwnd).is_some() {
        return;
    }
    let value = Box::into_raw(Box::new(State {
        raised: Cell::new(false),
    }));
    if !unsafe { SetWindowSubclass(hwnd, Some(procedure), SUBCLASS, value as usize) }.as_bool() {
        unsafe {
            drop(Box::from_raw(value));
        }
    } else if unsafe { GetForegroundWindow() } == hwnd {
        raise_if_obstructed(hwnd);
    }
}

fn covers(target: RECT, obstacle: RECT) -> bool {
    let width = i64::from(target.right) - i64::from(target.left);
    let height = i64::from(target.bottom) - i64::from(target.top);
    if width <= 0 || height <= 0 {
        return false;
    }
    let x = (i64::from(target.left) + i64::from(target.right)) / 2;
    let y = (i64::from(target.top) + i64::from(target.bottom)) / 2;
    let area = (i64::from(target.right.min(obstacle.right))
        - i64::from(target.left.max(obstacle.left)))
    .max(0)
        * (i64::from(target.bottom.min(obstacle.bottom)) - i64::from(target.top.max(obstacle.top)))
            .max(0);
    x >= i64::from(obstacle.left)
        && x < i64::from(obstacle.right)
        && y >= i64::from(obstacle.top)
        && y < i64::from(obstacle.bottom)
        && area >= width * height / 3
}

/// Whether `hwnd` is cloaked: on another virtual desktop, or hidden by
/// the system though visible to it.
pub(crate) fn cloaked(hwnd: HWND) -> bool {
    let mut cloak = 0u32;
    let _ =
        unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloak as *mut u32).cast(), 4) };
    cloak != 0
}

/// Whether a topmost window above `hwnd` covers it.
fn obstructed(hwnd: HWND) -> bool {
    covered_by(hwnd, true)
}

/// Whether an application's window above `hwnd` covers it: one opened
/// or used after it, shown over the middle of it and at least a third of
/// it. Topmost windows, tool windows and click-through overlays (a
/// game's or a graphics driver's, often as large as the display) do not
/// count: they float over everything.
pub(crate) fn covered(hwnd: HWND) -> bool {
    covered_by(hwnd, false)
}

static OCCLUSION_CACHE: std::sync::Mutex<Option<(isize, std::time::Instant, bool)>> =
    std::sync::Mutex::new(None);

/// Invalidates the cached occlusion state so window activation or uncover resumes immediately.
pub(crate) fn invalidate_occlusion_cache() {
    if let Ok(mut guard) = OCCLUSION_CACHE.lock() {
        *guard = None;
    }
}

fn visible_window_bounds(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    let got_dwm = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if got_dwm {
        return Some(rect);
    }
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok().map(|_| rect)
}

/// Returns `true` only when `hwnd` is 100% covered by at least one opaque,
/// non-layered, visible window above it in z-order. Cached for 350 ms so
/// calling from high-frequency animation schedulers costs near-zero CPU.
pub(crate) fn is_main_fully_occluded(hwnd: HWND) -> bool {
    use std::time::{Duration, Instant};

    let raw = hwnd.0 as isize;
    if raw == 0 {
        return false;
    }
    let now = Instant::now();
    if let Ok(guard) = OCCLUSION_CACHE.lock()
        && let Some((cached_raw, at, val)) = *guard
        && cached_raw == raw
        && now.duration_since(at) < Duration::from_millis(350)
    {
        return val;
    }

    let Some(target) = visible_window_bounds(hwnd) else {
        return false;
    };
    let width = i64::from(target.right) - i64::from(target.left);
    let height = i64::from(target.bottom) - i64::from(target.top);
    if width <= 0 || height <= 0 {
        return false;
    }

    struct FullCover {
        target: HWND,
        bounds: RECT,
        occluded: bool,
    }
    unsafe extern "system" fn visit_full(candidate: HWND, context: LPARAM) -> BOOL {
        let state = unsafe { &mut *(context.0 as *mut FullCover) };
        if candidate == state.target {
            return false.into();
        }
        unsafe {
            if !IsWindowVisible(candidate).as_bool() || IsIconic(candidate).as_bool() {
                return true.into();
            }
            let style = GetWindowLongPtrW(candidate, GWL_EXSTYLE) as u32;
            // Ignore tool windows, layered/translucent overlays, click-through HUDs, and
            // DirectComposition-only windows that may contain transparent margins.
            if style
                & (WS_EX_TOOLWINDOW.0
                    | WS_EX_LAYERED.0
                    | WS_EX_TRANSPARENT.0
                    | WS_EX_NOREDIRECTIONBITMAP.0)
                != 0
            {
                return true.into();
            }
            if GetAncestor(candidate, GA_ROOTOWNER) == state.target {
                return true.into();
            }
            let mut cloak = 0u32;
            let _ =
                DwmGetWindowAttribute(candidate, DWMWA_CLOAKED, (&mut cloak as *mut u32).cast(), 4);
            if cloak != 0 {
                return true.into();
            }
            if let Some(bounds) = visible_window_bounds(candidate)
                && bounds.left <= state.bounds.left
                && bounds.top <= state.bounds.top
                && bounds.right >= state.bounds.right
                && bounds.bottom >= state.bounds.bottom
            {
                state.occluded = true;
                return false.into();
            }
        }
        true.into()
    }

    let mut search = FullCover {
        target: hwnd,
        bounds: target,
        occluded: false,
    };
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId()).ok();
        let _ = EnumDesktopWindows(
            desktop,
            Some(visit_full),
            LPARAM(&mut search as *mut FullCover as isize),
        );
    }
    if let Ok(mut guard) = OCCLUSION_CACHE.lock() {
        *guard = Some((raw, now, search.occluded));
    }
    search.occluded
}

/// Whether a window above `hwnd` covers it: a topmost one (`topmost`),
/// or an application's ordinary one.
fn covered_by(hwnd: HWND, topmost: bool) -> bool {
    struct Search {
        target: HWND,
        self_pid: u32,
        bounds: RECT,
        topmost: bool,
        found: bool,
    }
    unsafe extern "system" fn visit(candidate: HWND, context: LPARAM) -> BOOL {
        let search = unsafe { &mut *(context.0 as *mut Search) };
        if candidate == search.target {
            return false.into();
        }
        unsafe {
            let style = GetWindowLongPtrW(candidate, GWL_EXSTYLE) as u32;
            let kind = if search.topmost {
                style & WS_EX_TOPMOST.0 != 0
            } else {
                style & (WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) == 0
            };
            if !IsWindowVisible(candidate).as_bool()
                || IsIconic(candidate).as_bool()
                || !kind
                || GetAncestor(candidate, GA_ROOTOWNER) == search.target
            {
                return true.into();
            }
            // Never treat Alcor's own topmost overlays (Desktop Monitor, popups, media flyout)
            // as an obstructing external window that should elevate the main window to HWND_TOPMOST.
            if search.topmost {
                let mut cand_pid = 0u32;
                GetWindowThreadProcessId(candidate, Some(&mut cand_pid));
                if cand_pid == search.self_pid {
                    return true.into();
                }
            }
            let mut cloak = 0u32;
            let _ =
                DwmGetWindowAttribute(candidate, DWMWA_CLOAKED, (&mut cloak as *mut u32).cast(), 4);
            if cloak != 0 {
                return true.into();
            }
            let mut bounds = RECT::default();
            if GetWindowRect(candidate, &mut bounds).is_ok() && covers(search.bounds, bounds) {
                search.found = true;
                return false.into();
            }
        }
        true.into()
    }
    let mut search = Search {
        target: hwnd,
        self_pid: unsafe { GetCurrentProcessId() },
        bounds: RECT::default(),
        topmost,
        found: false,
    };
    unsafe {
        if GetWindowRect(hwnd, &mut search.bounds).is_err() {
            return false;
        }
        let Ok(desktop) = GetThreadDesktop(GetCurrentThreadId()) else {
            return false;
        };
        let _ = EnumDesktopWindows(
            Some(desktop),
            Some(visit),
            LPARAM((&mut search as *mut Search) as isize),
        );
    }
    search.found
}

fn raise_if_obstructed(hwnd: HWND) {
    unsafe {
        if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0
            && obstructed(hwnd)
            && let Some(state) = state(hwnd)
        {
            (*state).raised.set(true);
            if SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
            .is_err()
                && let Some(state) = self::state(hwnd)
            {
                (*state).raised.set(false);
            }
        }
    }
}

/// Whether `hwnd` is currently in a temporary obstruction-driven topmost
/// elevation (rather than pinned on top by the user).
pub(crate) fn temporarily_raised(hwnd: HWND) -> bool {
    state(hwnd).is_some_and(|state| unsafe { (*state).raised.get() })
}

/// Clears any temporary topmost flag before another subsystem lowers `hwnd`.
pub(crate) fn clear_temporary(hwnd: HWND) {
    if let Some(state) = state(hwnd) {
        unsafe { (*state).raised.set(false) };
    }
}

/// Drops `WS_EX_TOPMOST` and places `hwnd` behind the currently active normal
/// foreground window (so clicking a window underneath Alcor immediately covers Alcor
/// instead of leaving Alcor at the top of the non-topmost z-order).
pub(crate) fn lower_behind_foreground(hwnd: HWND, next: HWND) {
    clear_temporary(hwnd);
    let insert_after = restore_after(hwnd, next);
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
}

/// Re-applies temporary topmost elevation if `hwnd` is the foreground window
/// and obstructed by another topmost window.
pub(crate) fn refresh_obstruction(hwnd: HWND) {
    if unsafe { GetForegroundWindow() } == hwnd {
        raise_if_obstructed(hwnd);
    }
}

/// Keeps `hwnd` above other windows (`on`), or returns it to the normal
/// level. The choice ends a temporary elevation: losing activation or
/// hiding no longer lowers the window.
pub(crate) fn keep_on_top(hwnd: HWND, on: bool) -> windows::core::Result<()> {
    if let Some(state) = state(hwnd) {
        unsafe { (*state).raised.set(false) };
    }
    unsafe {
        SetWindowPos(
            hwnd,
            Some(if on { HWND_TOPMOST } else { HWND_NOTOPMOST }),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    }
}

pub(crate) fn focus(hwnd: HWND) {
    unsafe {
        if GetWindowThreadProcessId(hwnd, None) != GetCurrentThreadId() {
            let _ = PostMessageW(Some(hwnd), REQUEST, WPARAM(0), LPARAM(0));
            return;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        raise_if_obstructed(hwnd);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            SwitchToThisWindow(hwnd, true);
        }
        let _ = SetFocus(Some(hwnd));
    }
}

fn restore_after(hwnd: HWND, next: HWND) -> HWND {
    unsafe {
        for candidate in [GetForegroundWindow(), next] {
            let root = GetAncestor(candidate, GA_ROOT);
            if !root.is_invalid()
                && root != hwnd
                && GetAncestor(root, GA_ROOTOWNER) != hwnd
                && IsWindowVisible(root).as_bool()
                && GetWindowLongPtrW(root, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0
            {
                // Inserting behind a normal window also removes WS_EX_TOPMOST.
                // HWND_NOTOPMOST alone would cover the newly active window if
                // its input queue has already completed the foreground switch.
                return root;
            }
        }
    }
    HWND_NOTOPMOST
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    if message == REQUEST {
        focus(hwnd);
        return LRESULT(0);
    }
    if message == WM_ACTIVATE {
        invalidate_occlusion_cache();
    }
    if message == WM_ACTIVATE && w.0 & 0xffff != WA_INACTIVE as usize {
        raise_if_obstructed(hwnd);
    }
    if (message == WM_ACTIVATE && w.0 & 0xffff == WA_INACTIVE as usize)
        || (message == WM_SHOWWINDOW && w.0 == 0)
    {
        let restore = unsafe { &*(data as *const State) }.raised.replace(false);
        let next = if message == WM_ACTIVATE {
            HWND(l.0 as _)
        } else {
            HWND::default()
        };
        if restore
            && unsafe {
                SetWindowPos(
                    hwnd,
                    Some(restore_after(hwnd, next)),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            }
            .is_err()
            && let Some(state) = state(hwnd)
        {
            unsafe {
                (*state).raised.set(true);
            }
        }
    }
    if message == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(procedure), SUBCLASS);
            drop(Box::from_raw(data as *mut State));
        }
    }
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

#[cfg(test)]
mod tests {
    use super::covers;
    use windows::Win32::Foundation::RECT;
    #[test]
    fn large_obstructions_are_distinct_from_small_tooltips_and_empty_windows() {
        let target = RECT {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 800,
        };
        assert!(covers(
            target,
            RECT {
                left: -10,
                top: -10,
                right: 1200,
                bottom: 900
            }
        ));
        assert!(!covers(
            target,
            RECT {
                left: 450,
                top: 390,
                right: 550,
                bottom: 410
            }
        ));
        assert!(!covers(RECT::default(), target));
    }
}
