//! External window control (`置顶窗口` / `不透明度` / `还原`) with strict system & Alcor
//! self-protection and 3-layer topmost anti-deadlock tracking.

#![cfg(windows)]

use std::collections::HashMap;
use std::sync::{Condvar, Mutex, OnceLock};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{BOOL, PWSTR};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetLayeredWindowAttributes, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST,
    IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, LWA_ALPHA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, WS_EX_LAYERED,
    WS_EX_TOPMOST,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ExternalWindowState {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub topmost: bool,
    pub opacity_pct: u8,
    pub hung: bool,
    pub controllable: bool,
}

#[derive(Debug, Clone, Copy)]
struct TrackedMod {
    orig_topmost: bool,
    orig_layered: bool,
    cur_topmost: bool,
    cur_opacity: u8,
}

static TRACKED_WINDOWS: Mutex<Option<HashMap<isize, TrackedMod>>> = Mutex::new(None);

fn query_pid_exe_name(pid: u32) -> Option<String> {
    if pid <= 4 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        let base = full.rsplit(['\\', '/']).next().unwrap_or(&full).trim();
        (!base.is_empty()).then(|| base.to_string())
    }
}

pub(crate) fn is_protected_window_process(pid: u32, exe_name: &str) -> bool {
    if alcor_app::automation::protocol::is_mcp_protected_process(pid, exe_name) {
        return true;
    }
    let lower = exe_name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "searchhost.exe"
            | "startmenuexperiencehost.exe"
            | "shellexperiencehost.exe"
            | "securityhealthsystray.exe"
    )
}

fn is_protected_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return true;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid <= 4 || pid == std::process::id() {
        return true;
    }
    if let Some(exe) = query_pid_exe_name(pid)
        && is_protected_window_process(pid, &exe)
    {
        return true;
    }
    let mut cls_buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut cls_buf) } as usize;
    let cls = String::from_utf16_lossy(&cls_buf[..len]);
    matches!(
        cls.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "Shell_InputSwitchTopLevelWindow"
            | "TaskListThumbnailWnd"
    )
}

/// Finds the primary visible top-level window belonging to `pid` (if any).
pub(crate) fn find_primary_window_for_pid(target_pid: u32) -> Option<isize> {
    find_primary_window_for_pids(&[target_pid])
}

/// Finds the largest visible top-level window across any of `target_pids` (supports
/// multi-process Chromium/Electron apps where child PIDs share one main window).
pub(crate) fn find_primary_window_for_pids(target_pids: &[u32]) -> Option<isize> {
    let self_pid = std::process::id();
    let valid: Vec<u32> = target_pids
        .iter()
        .copied()
        .filter(|&p| p != 0 && p != self_pid)
        .collect();
    if valid.is_empty() {
        return None;
    }
    struct Ctx<'a> {
        pids: &'a [u32],
        best_hwnd: isize,
        best_area: i64,
    }
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx<'_>) };
        if !unsafe { IsWindowVisible(hwnd).as_bool() } || is_protected_window(hwnd) {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if !ctx.pids.contains(&pid) {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return BOOL(1);
        }
        let w = (rect.right - rect.left).max(0) as i64;
        let h = (rect.bottom - rect.top).max(0) as i64;
        let area = w * h;
        let iconic = unsafe { IsIconic(hwnd).as_bool() };
        if (area > ctx.best_area && area >= 2500) || (ctx.best_hwnd == 0 && iconic) {
            ctx.best_hwnd = hwnd.0 as isize;
            ctx.best_area = area;
        }
        BOOL(1)
    }

    let mut ctx = Ctx {
        pids: &valid,
        best_hwnd: 0,
        best_area: 0,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut Ctx<'_> as isize));
    }
    (ctx.best_hwnd != 0).then_some(ctx.best_hwnd)
}

/// Queries live state (dimensions, topmost, opacity, hung status) for an external window.
pub(crate) fn query_window_state(hwnd_raw: isize) -> Option<ExternalWindowState> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return None;
    }
    let controllable = !is_protected_window(hwnd);
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let mut rect = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let topmost = (ex & WS_EX_TOPMOST.0) != 0;
    let opacity_pct = if (ex & WS_EX_LAYERED.0) != 0 {
        let mut alpha = 255u8;
        let ok = unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), None) }.is_ok();
        if ok {
            ((u16::from(alpha) * 100 + 127) / 255).clamp(20, 100) as u8
        } else {
            100
        }
    } else {
        100
    };
    let mut title_buf = [0u16; 256];
    let tlen = unsafe { GetWindowTextW(hwnd, &mut title_buf) } as usize;
    let title = String::from_utf16_lossy(&title_buf[..tlen]).trim().to_string();
    let hung = unsafe { IsHungAppWindow(hwnd).as_bool() };

    Some(ExternalWindowState {
        hwnd: hwnd_raw,
        pid,
        title,
        width: (rect.right - rect.left).max(0),
        height: (rect.bottom - rect.top).max(0),
        topmost,
        opacity_pct,
        hung,
        controllable,
    })
}

fn ensure_tracked(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let orig_topmost = (ex & WS_EX_TOPMOST.0) != 0;
    let orig_layered = (ex & WS_EX_LAYERED.0) != 0;
    if let Ok(mut guard) = TRACKED_WINDOWS.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        map.entry(raw).or_insert(TrackedMod {
            orig_topmost,
            orig_layered,
            cur_topmost: orig_topmost,
            cur_opacity: 100,
        });
    }
}

fn prune_dead_locked(map: &mut HashMap<isize, TrackedMod>) {
    map.retain(|&raw, m| {
        let alive = unsafe { IsWindow(Some(HWND(raw as *mut _))).as_bool() };
        alive && (m.cur_topmost != m.orig_topmost || m.cur_opacity < 100)
    });
}

/// Sets or clears always-on-top for an external window.
pub(crate) fn set_window_topmost(hwnd_raw: isize, topmost: bool) -> Result<(), &'static str> {
    let hwnd = HWND(hwnd_raw as *mut _);
    if is_protected_window(hwnd) {
        return Err("protected");
    }
    if is_uipi_blocked(hwnd) {
        return Err("access_denied");
    }
    ensure_tracked(hwnd);
    let insert_after = if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    let res = unsafe {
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
    if res.is_err() {
        return Err("access_denied");
    }
    if let Ok(mut guard) = TRACKED_WINDOWS.lock() {
        if let Some(ref mut map) = *guard {
            if let Some(m) = map.get_mut(&hwnd_raw) {
                m.cur_topmost = topmost;
            }
            prune_dead_locked(map);
        }
    }
    if topmost {
        // Keep Desktop Monitor strictly above even user-pinned external topmost windows.
        super::desk::reassert_topmost_current();
    }
    Ok(())
}

/// Checks whether UIPI will block a non-elevated Alcor from modifying `hwnd` (target process is elevated).
fn is_uipi_blocked(hwnd: HWND) -> bool {
    if alcor_core::privilege::is_elevated() {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid <= 4 {
        return true;
    }
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::OpenProcessToken;
    unsafe {
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            // Cannot even query limited info: treat as protected/higher privilege.
            return true;
        };
        let mut tok = windows::Win32::Foundation::HANDLE::default();
        let blocked = if OpenProcessToken(proc_h, TOKEN_QUERY, &mut tok).is_ok() {
            let mut elev = TOKEN_ELEVATION::default();
            let mut ret = 0u32;
            let ok = GetTokenInformation(
                tok,
                TokenElevation,
                Some((&mut elev as *mut TOKEN_ELEVATION).cast()),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret,
            )
            .is_ok();
            let _ = CloseHandle(tok);
            ok && elev.TokenIsElevated != 0
        } else {
            true
        };
        let _ = CloseHandle(proc_h);
        blocked
    }
}

/// Sets external window opacity (`20..=100`). At `100`, removes `WS_EX_LAYERED` if Alcor added it.
pub(crate) fn set_window_opacity(hwnd_raw: isize, pct: u8) -> Result<(), &'static str> {
    let hwnd = HWND(hwnd_raw as *mut _);
    if is_protected_window(hwnd) {
        return Err("protected");
    }
    if is_uipi_blocked(hwnd) {
        return Err("access_denied");
    }
    let clamped = pct.clamp(20, 100);
    ensure_tracked(hwnd);

    let orig_layered = TRACKED_WINDOWS
        .lock()
        .ok()
        .and_then(|g| g.as_ref()?.get(&hwnd_raw).map(|m| m.orig_layered))
        .unwrap_or(false);

    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if clamped >= 100 {
            if (ex & WS_EX_LAYERED.0) != 0 {
                let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
                if !orig_layered {
                    let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex & !WS_EX_LAYERED.0) as isize);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE
                            | SWP_NOSIZE
                            | SWP_NOACTIVATE
                            | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                            | windows::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED,
                    );
                }
            }
        } else {
            let added_layered = (ex & WS_EX_LAYERED.0) == 0;
            if added_layered {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex | WS_EX_LAYERED.0) as isize);
            }
            let alpha = ((u16::from(clamped) * 255 + 50) / 100).clamp(51, 255) as u8;
            if SetLayeredWindowAttributes(
                hwnd,
                windows::Win32::Foundation::COLORREF(0),
                alpha,
                LWA_ALPHA,
            )
            .is_err()
            {
                if added_layered {
                    let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
                }
                return Err("access_denied");
            }
        }
    }

    if let Ok(mut guard) = TRACKED_WINDOWS.lock() {
        if let Some(ref mut map) = *guard {
            if let Some(m) = map.get_mut(&hwnd_raw) {
                m.cur_opacity = clamped;
            }
            prune_dead_locked(map);
        }
    }
    Ok(())
}

#[derive(Default)]
struct AsyncQueue {
    /// Latest coalesced opacity target per HWND (`20..=100`).
    opacity: HashMap<isize, u8>,
    /// Latest coalesced topmost target per HWND.
    topmost: HashMap<isize, bool>,
}

struct AsyncWorker {
    queue: Mutex<AsyncQueue>,
    cv: Condvar,
}

fn worker() -> &'static AsyncWorker {
    static WORKER: OnceLock<AsyncWorker> = OnceLock::new();
    WORKER.get_or_init(|| {
        let state = AsyncWorker {
            queue: Mutex::new(AsyncQueue::default()),
            cv: Condvar::new(),
        };
        // Spawn a single background thread so cross-process SetWindowPos /
        // SetLayeredWindowAttributes calls never stall the GPUI main UI thread.
        let _ = std::thread::Builder::new()
            .name("alcor-winctrl".into())
            .spawn(|| {
                alcor_core::qos::apply_background_eco_qos();
                let w = worker();
                loop {
                    let (top_ops, op_ops) = {
                        let mut q = w.queue.lock().unwrap_or_else(|e| e.into_inner());
                        while q.topmost.is_empty() && q.opacity.is_empty() {
                            q = w.cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                        (
                            std::mem::take(&mut q.topmost),
                            std::mem::take(&mut q.opacity),
                        )
                    };
                    for (hwnd, top) in top_ops {
                        if set_window_topmost(hwnd, top).is_err()
                            && let Ok(mut guard) = TRACKED_WINDOWS.lock()
                            && let Some(ref mut map) = *guard
                        {
                            if let Some(m) = map.get_mut(&hwnd) {
                                m.cur_topmost = m.orig_topmost;
                            }
                            prune_dead_locked(map);
                        }
                    }
                    for (hwnd, pct) in op_ops {
                        if set_window_opacity(hwnd, pct).is_err()
                            && let Ok(mut guard) = TRACKED_WINDOWS.lock()
                            && let Some(ref mut map) = *guard
                        {
                            if let Some(m) = map.get_mut(&hwnd) {
                                m.cur_opacity = 100;
                            }
                            prune_dead_locked(map);
                        }
                    }
                }
            });
        state
    })
}

/// Non-blocking opacity update (coalesces rapid slider drag updates on a background thread).
pub(crate) fn set_window_opacity_async(hwnd_raw: isize, pct: u8) -> Result<(), &'static str> {
    let hwnd = HWND(hwnd_raw as *mut _);
    if is_protected_window(hwnd) {
        return Err("protected");
    }
    if is_uipi_blocked(hwnd) {
        return Err("access_denied");
    }
    let clamped = pct.clamp(20, 100);
    ensure_tracked(hwnd);
    if let Ok(mut guard) = TRACKED_WINDOWS.lock() {
        if let Some(ref mut map) = *guard {
            if let Some(m) = map.get_mut(&hwnd_raw) {
                m.cur_opacity = clamped;
            }
        }
    }
    let w = worker();
    {
        let mut q = w.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.opacity.insert(hwnd_raw, clamped);
    }
    w.cv.notify_one();
    Ok(())
}

/// Non-blocking topmost toggle (executes `SetWindowPos` off the UI thread).
pub(crate) fn set_window_topmost_async(hwnd_raw: isize, topmost: bool) -> Result<(), &'static str> {
    let hwnd = HWND(hwnd_raw as *mut _);
    if is_protected_window(hwnd) {
        return Err("protected");
    }
    if is_uipi_blocked(hwnd) {
        return Err("access_denied");
    }
    ensure_tracked(hwnd);
    if let Ok(mut guard) = TRACKED_WINDOWS.lock() {
        if let Some(ref mut map) = *guard {
            if let Some(m) = map.get_mut(&hwnd_raw) {
                m.cur_topmost = topmost;
            }
        }
    }
    let w = worker();
    {
        let mut q = w.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.topmost.insert(hwnd_raw, topmost);
    }
    w.cv.notify_one();
    Ok(())
}

/// Non-blocking restore (restores original topmost + 100% opacity off the UI thread).
pub(crate) fn restore_window_async(hwnd_raw: isize) -> Result<(), &'static str> {
    let orig_top = TRACKED_WINDOWS
        .lock()
        .ok()
        .and_then(|g| g.as_ref()?.get(&hwnd_raw).map(|m| m.orig_topmost))
        .unwrap_or(false);
    let _ = set_window_topmost_async(hwnd_raw, orig_top)?;
    let _ = set_window_opacity_async(hwnd_raw, 100)?;
    Ok(())
}

/// Restores one external window back to its original topmost state + 100% opaque.
pub(crate) fn restore_window(hwnd_raw: isize) -> Result<(), &'static str> {
    let orig_top = TRACKED_WINDOWS
        .lock()
        .ok()
        .and_then(|g| g.as_ref()?.get(&hwnd_raw).map(|m| m.orig_topmost))
        .unwrap_or(false);
    let r1 = set_window_topmost(hwnd_raw, orig_top);
    let r2 = set_window_opacity(hwnd_raw, 100);
    if r1.is_ok() && r2.is_ok()
        && let Ok(mut guard) = TRACKED_WINDOWS.lock()
        && let Some(ref mut map) = *guard
    {
        map.remove(&hwnd_raw);
    }
    r1.and(r2)
}

/// Tray emergency restore: unpins and restores 100% opacity on every Alcor-modified window.
pub(crate) fn restore_all_modified_windows() -> usize {
    let hwnds: Vec<isize> = TRACKED_WINDOWS
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|m| m.keys().copied().collect()))
        .unwrap_or_default();
    let mut restored = 0usize;
    for raw in hwnds {
        if restore_window(raw).is_ok() {
            restored += 1;
        }
    }
    restored
}

/// Count of live external windows currently modified by Alcor (drives dynamic tray menu item).
pub(crate) fn modified_window_count() -> usize {
    if let Ok(mut guard) = TRACKED_WINDOWS.lock() {
        if let Some(ref mut map) = *guard {
            prune_dead_locked(map);
            return map.len();
        }
    }
    0
}

/// True if at least one live Alcor-pinned external window is still topmost
/// (drives Layer-1 focus anti-deadlock: temporarily elevate Alcor while focused).
pub(crate) fn has_tracked_topmost_window() -> bool {
    if let Ok(mut guard) = TRACKED_WINDOWS.lock() {
        if let Some(ref mut map) = *guard {
            prune_dead_locked(map);
            return map.values().any(|m| m.cur_topmost);
        }
    }
    false
}

/// Scans visible top-level windows and returns PIDs of hung (unresponsive) applications.
pub(crate) fn scan_hung_pids() -> Vec<(u32, String)> {
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !unsafe { IsWindowVisible(hwnd).as_bool() } || is_protected_window(hwnd) {
            return BOOL(1);
        }
        if unsafe { IsHungAppWindow(hwnd).as_bool() } {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid > 4 {
                let mut buf = [0u16; 128];
                let len = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
                let title = String::from_utf16_lossy(&buf[..len]).trim().to_string();
                let out = unsafe { &mut *(lparam.0 as *mut Vec<(u32, String)>) };
                if !out.iter().any(|(p, _)| *p == pid) {
                    out.push((pid, title));
                }
            }
        }
        BOOL(1)
    }
    let mut out: Vec<(u32, String)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut out as *mut Vec<(u32, String)> as isize));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::is_protected_window_process;

    #[test]
    fn protects_windows_core_shell_and_alcor_processes() {
        for name in [
            "csrss.exe",
            "DWM.EXE",
            "lsass.exe",
            "winlogon.exe",
            "explorer.exe",
            "LockApp.exe",
            "LogonUI.exe",
            "Taskmgr.exe",
            "SearchHost.exe",
            "StartMenuExperienceHost.exe",
            "ShellExperienceHost.exe",
            "alcor.exe",
            "alcor-service.exe",
            "alcor-admin.exe",
        ] {
            assert!(
                is_protected_window_process(12345, name),
                "expected '{name}' to be protected"
            );
        }
        assert!(is_protected_window_process(0, "notepad.exe"));
        assert!(is_protected_window_process(4, "notepad.exe"));
        assert!(is_protected_window_process(std::process::id(), "notepad.exe"));
        assert!(!is_protected_window_process(99999, "notepad.exe"));
        assert!(!is_protected_window_process(99999, "Code.exe"));
    }
}
