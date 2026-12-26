//! Unified foreground game recognition engine shared by FPS monitoring (RTSS & ETW),
//! Desktop Monitor preset auto-switching, and Instant Replay game auto-triggering.
//!
//! Priority order:
//! 1. User whitelist (`always treated as a game`)
//! 2. User blacklist (`always ignored`)
//! 3. Built-in non-game filter (shell, browsers, dynamic wallpapers, chat/office, IDEs,
//!    media players, launchers, hardware monitors, Electron/CEF apps)
//! 4. Positive game signals: Windows `GameConfigStore` registry cache (supports windowed games)
//!    or fullscreen / borderless-fullscreen monitor coverage (>= 90%).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Controls which foreground applications are eligible for FPS telemetry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FpsDetectMode {
    /// Only measure recognized games (4-signal detection + user whitelist/blacklist).
    #[default]
    GamesOnly,
    /// Measure any foreground 3D application (still respects user blacklist & ignores shell/Alcor).
    All3d,
}

/// User-configured game recognition rules synced from `AlcorSettings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GameRules {
    pub mode: FpsDetectMode,
    /// Executable filenames always treated as games (lowercase, e.g. `mygame.exe`).
    pub whitelist: Vec<String>,
    /// Executable filenames always ignored by game recognition & FPS.
    pub blacklist: Vec<String>,
}

/// Snapshot of the currently active foreground window's resolved process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundApp {
    pub pid: u32,
    pub exe_name: String,
    pub full_path: String,
    pub is_fullscreen_or_borderless: bool,
    pub window_width: i32,
    pub window_height: i32,
}

/// Maximum entries allowed in whitelist or blacklist (matches process hide rules).
pub const MAX_GAME_RULE_ENTRIES: usize = 128;

/// Normalizes a list of process filenames (lowercase, trimmed, basename only, deduplicated).
pub fn normalize_exe_list(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in items {
        for part in raw.split([',', ';', '\n', '\r']) {
            if let Some(clean) = normalize_single_exe(part)
                && seen.insert(clean.clone())
            {
                out.push(clean);
                if out.len() >= MAX_GAME_RULE_ENTRIES {
                    return out;
                }
            }
        }
    }
    out
}

/// Parses comma/semicolon-separated user text into normalized lowercase executable names.
pub fn parse_exe_list_input(text: &str) -> Vec<String> {
    let items: Vec<String> = text
        .split([',', ';', '\n', '\r'])
        .map(str::to_string)
        .collect();
    normalize_exe_list(&items)
}

/// Appends new executable paths/names to an existing comma-separated input string,
/// preserving existing entries and avoiding case-insensitive duplicates.
pub fn merge_exe_input(existing: &str, added_paths: &[std::path::PathBuf]) -> String {
    let mut list = parse_exe_list_input(existing);
    let mut seen: HashSet<String> = list.iter().cloned().collect();
    for p in added_paths {
        let candidate = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if let Some(clean) = normalize_single_exe(candidate)
            && seen.insert(clean.clone())
            && list.len() < MAX_GAME_RULE_ENTRIES
        {
            list.push(clean);
        }
    }
    list.join(", ")
}

fn normalize_single_exe(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    let base = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    if base.is_empty() || base.len() > 128 {
        return None;
    }
    Some(base.to_ascii_lowercase())
}

struct RulesState {
    mode: FpsDetectMode,
    whitelist: HashSet<String>,
    blacklist: HashSet<String>,
}

impl Default for RulesState {
    fn default() -> Self {
        Self {
            mode: FpsDetectMode::GamesOnly,
            whitelist: HashSet::new(),
            blacklist: HashSet::new(),
        }
    }
}

static RULES: OnceLock<Mutex<RulesState>> = OnceLock::new();

fn rules_lock() -> &'static Mutex<RulesState> {
    RULES.get_or_init(|| Mutex::new(RulesState::default()))
}

/// Updates the process-wide game recognition rules from `AlcorSettings`.
pub fn set_rules(rules: &GameRules) {
    let mut g = rules_lock().lock().unwrap_or_else(|e| e.into_inner());
    g.mode = rules.mode;
    g.whitelist = normalize_exe_list(&rules.whitelist).into_iter().collect();
    g.blacklist = normalize_exe_list(&rules.blacklist).into_iter().collect();
    drop(g);
    invalidate_foreground_cache();
}

/// Returns true if `exe_name` is explicitly in the user's game whitelist.
pub fn is_whitelisted_game(exe_name: &str) -> bool {
    let lower = exe_name.trim().to_ascii_lowercase();
    !lower.is_empty()
        && rules_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .whitelist
            .contains(&lower)
}

/// Returns the active FPS detection mode.
pub fn current_mode() -> FpsDetectMode {
    rules_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .mode
}

/// Returns `true` if the executable is a known non-game desktop/shell/utility process.
pub fn is_builtin_non_game(exe_name: &str, full_path: &str) -> bool {
    let name = exe_name.trim().to_ascii_lowercase();
    if name.is_empty() {
        return true;
    }
    if is_core_shell_or_self(&name) {
        return true;
    }
    if matches!(
        name.as_str(),
        // Dynamic wallpapers & desktop enhancers
        "wallpaper32.exe"
            | "wallpaper64.exe"
            | "ui32.exe"
            | "webwallpaper32.exe"
            | "wallpaperengine.exe"
            | "lively.exe"
            | "rainmeter.exe"
            | "translucenttb.exe"
            | "startallback.exe"
            // System overlays & performance tools
            | "nvidia overlay.exe"
            | "nvidia app.exe"
            | "nvcontainer.exe"
            | "gamebar.exe"
            | "gamebarpresencewriter.exe"
            | "rtss.exe"
            | "rtsshooksloader64.exe"
            | "msiafterburner.exe"
            | "presentmon.exe"
            | "aida64.exe"
            | "hwinfo64.exe"
            | "cpuz.exe"
            | "gpuz.exe"
            // Browsers & WebViews
            | "chrome.exe"
            | "msedge.exe"
            | "firefox.exe"
            | "opera.exe"
            | "opera_gx.exe"
            | "brave.exe"
            | "vivaldi.exe"
            | "arc.exe"
            | "360chrome.exe"
            | "360chromex.exe"
            | "360se.exe"
            | "qqbrowser.exe"
            | "msedgewebview2.exe"
            | "cefsharp.browsersubprocess.exe"
            | "electron.exe"
            // Terminals, editors & IDEs
            | "windowsterminal.exe"
            | "wt.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "code.exe"
            | "cursor.exe"
            | "antigravity.exe"
            | "devenv.exe"
            | "idea64.exe"
            | "clion64.exe"
            | "pycharm64.exe"
            | "webstorm64.exe"
            | "rustrover64.exe"
            | "notepad.exe"
            | "notepad++.exe"
            | "sublime_text.exe"
            | "githubdesktop.exe"
            // Chat, office & productivity apps
            | "wechat.exe"
            | "weixin.exe"
            | "wechatappex.exe"
            | "qq.exe"
            | "tim.exe"
            | "dingtalk.exe"
            | "feishu.exe"
            | "lark.exe"
            | "discord.exe"
            | "telegram.exe"
            | "slack.exe"
            | "notion.exe"
            | "obsidian.exe"
            | "winword.exe"
            | "excel.exe"
            | "powerpnt.exe"
            | "wps.exe"
            | "et.exe"
            | "wpp.exe"
            | "mspaint.exe"
            | "photos.exe"
            | "microsoft.photos.exe"
            | "snipaste.exe"
            | "pixpin.exe"
            | "everything.exe"
            | "clash-verge.exe"
            | "v2rayn.exe"
            // Media players & streaming clients
            | "spotify.exe"
            | "cloudmusic.exe"
            | "qqmusic.exe"
            | "kugou.exe"
            | "potplayermini64.exe"
            | "potplayermini.exe"
            | "vlc.exe"
            | "mpv.exe"
            | "bilibili.exe"
            | "obs64.exe"
            | "obs32.exe"
            // Game launchers & store clients
            | "steam.exe"
            | "steamwebhelper.exe"
            | "epicgameslauncher.exe"
            | "epicwebhelper.exe"
            | "battle.net.exe"
            | "wegame.exe"
            | "tgp_daemon.exe"
            | "riotclientux.exe"
            | "riotclientservices.exe"
            | "eadesktop.exe"
            | "ubisoftconnect.exe"
            | "xboxpcapp.exe"
            | "hoyolauncher.exe"
            | "hyp.exe"
    ) {
        return true;
    }

    #[inline]
    fn contains_ascii_icase(haystack: &str, needle_lower: &[u8]) -> bool {
        let h = haystack.as_bytes();
        let n = needle_lower.len();
        h.len() >= n
            && h.windows(n)
                .any(|w| w.iter().zip(needle_lower).all(|(&a, &b)| a.to_ascii_lowercase() == b))
    }

    contains_ascii_icase(full_path, b"\\windows\\system32\\")
        || contains_ascii_icase(full_path, b"\\windows\\syswow64\\")
        || contains_ascii_icase(full_path, b"\\windows\\systemapps\\")
        || contains_ascii_icase(full_path, b"\\windows\\immersivecontrolpanel\\")
}

/// Core Windows shell processes and Alcor itself (never measured even in `All3d` mode).
pub fn is_core_shell_or_self(exe_lower: &str) -> bool {
    matches!(
        exe_lower,
        "" | "explorer.exe"
            | "dwm.exe"
            | "alcor.exe"
            | "taskmgr.exe"
            | "searchhost.exe"
            | "searchapp.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "textinputhost.exe"
            | "lockapp.exe"
            | "applicationframehost.exe"
            | "systemsettings.exe"
            | "snippingtool.exe"
            | "screenclippinghost.exe"
            | "widgets.exe"
            | "widgetservice.exe"
    )
}

/// Checks (with per-directory memoization) whether an executable lives inside an Electron
/// or Chromium-packaged desktop app bundle (`resources\app.asar` or `chrome_100_percent.pak`).
fn is_packaged_electron_or_cef(full_path: &str) -> bool {
    if full_path.is_empty() {
        return false;
    }
    static CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = full_path.to_ascii_lowercase();
    if let Ok(g) = cache.lock()
        && let Some(&hit) = g.get(&key)
    {
        return hit;
    }
    let detected = Path::new(full_path).parent().is_some_and(|dir| {
        dir.join("resources").join("app.asar").is_file()
            || dir.join("chrome_100_percent.pak").is_file()
    });
    if let Ok(mut g) = cache.lock() {
        if g.len() > 256 {
            g.clear();
        }
        g.insert(key, detected);
    }
    detected
}

struct GameStoreCache {
    exes: HashSet<String>,
    refreshed_at: Option<Instant>,
}

static GAME_STORE_CACHE: OnceLock<Mutex<GameStoreCache>> = OnceLock::new();

/// Queries `HKCU\System\GameConfigStore\Children` with a 45-second cache to identify
/// Windows-recognized games (including windowed games that aren't fullscreen).
pub fn is_in_windows_game_store(exe_lower: &str) -> bool {
    if exe_lower.is_empty() {
        return false;
    }
    let cache = GAME_STORE_CACHE.get_or_init(|| {
        Mutex::new(GameStoreCache {
            exes: HashSet::new(),
            refreshed_at: None,
        })
    });
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    let stale = g
        .refreshed_at
        .is_none_or(|t| t.elapsed() >= Duration::from_secs(45));
    if stale {
        #[cfg(windows)]
        {
            g.exes = read_game_config_store_exes();
        }
        g.refreshed_at = Some(Instant::now());
    }
    g.exes.contains(exe_lower)
}

#[cfg(windows)]
fn read_game_config_store_exes() -> HashSet<String> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_ENUMERATE_SUB_KEYS, KEY_READ, REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::{PCWSTR, PWSTR, w};

    let mut out = HashSet::new();
    let mut root = HKEY::default();
    let ok = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("System\\GameConfigStore\\Children"),
            Some(0),
            KEY_READ | KEY_ENUMERATE_SUB_KEYS,
            &mut root,
        )
        .is_ok()
    };
    if !ok {
        return out;
    }

    let mut idx = 0u32;
    let mut name_buf = [0u16; 256];
    let mut val_buf = [0u16; 520];
    while idx < 1024 {
        let mut name_len = name_buf.len() as u32;
        let enum_res = unsafe {
            RegEnumKeyExW(
                root,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if enum_res.is_err() {
            break;
        }
        idx += 1;
        let mut child = HKEY::default();
        let child_ok = unsafe {
            RegOpenKeyExW(
                root,
                PCWSTR(name_buf.as_ptr()),
                Some(0),
                KEY_READ,
                &mut child,
            )
            .is_ok()
        };
        if !child_ok {
            continue;
        }
        let mut reg_type = REG_SZ;
        let mut bytes = (val_buf.len() * 2) as u32;
        let qok = unsafe {
            RegQueryValueExW(
                child,
                w!("MatchedExeFullPath"),
                None,
                Some(&mut reg_type),
                Some(val_buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
            .is_ok()
        };
        unsafe {
            let _ = RegCloseKey(child);
        }
        if qok && bytes >= 2 {
            let chars = (bytes as usize / 2).min(val_buf.len());
            let raw = String::from_utf16_lossy(&val_buf[..chars]);
            let cleaned = raw.trim_matches('\0').trim();
            if let Some(exe) = normalize_single_exe(cleaned) {
                out.insert(exe);
            }
        }
    }
    unsafe {
        let _ = RegCloseKey(root);
    }
    out
}

/// Core pure decision logic (easy to unit test without Win32 state).
pub fn classify_app(
    exe_name: &str,
    full_path: &str,
    is_fullscreen_or_borderless: bool,
    window_width: i32,
    window_height: i32,
    in_game_store: bool,
    is_electron_or_cef: bool,
    whitelist: &HashSet<String>,
    blacklist: &HashSet<String>,
    mode: FpsDetectMode,
    strict_game_only: bool,
) -> bool {
    let lower = exe_name.trim().to_ascii_lowercase();
    if lower.is_empty() || is_core_shell_or_self(&lower) {
        return false;
    }
    // 1. User whitelist always wins (works for windowed, non-standard, or indie games).
    if whitelist.contains(&lower) {
        return true;
    }
    // 2. User blacklist always blocks.
    if blacklist.contains(&lower) {
        return false;
    }
    // 3. Minimum sane window size avoids tiny notification popups or tooltip windows.
    if window_width < 320 || window_height < 240 {
        return false;
    }
    // 4. All-3D mode (for FPS only when user explicitly selects "All 3D apps").
    if !strict_game_only && mode == FpsDetectMode::All3d {
        return true;
    }
    // 5. Built-in non-game desktop/utility/wallpaper/browser/launcher filter.
    if is_builtin_non_game(&lower, full_path) {
        return false;
    }
    // 6. Positive game signals: Windows GameConfigStore (handles windowed games too!)
    //    or fullscreen / borderless-fullscreen monitor coverage (>= 90%), excluding Electron/CEF.
    if in_game_store {
        return true;
    }
    if is_electron_or_cef {
        return false;
    }
    is_fullscreen_or_borderless
}

#[cfg(windows)]
struct CachedForeground {
    hwnd: isize,
    rect: [i32; 4],
    at: Instant,
    app: Option<ForegroundApp>,
}

#[cfg(windows)]
static FG_CACHE: OnceLock<Mutex<Option<CachedForeground>>> = OnceLock::new();

fn invalidate_foreground_cache() {
    #[cfg(windows)]
    if let Some(m) = FG_CACHE.get()
        && let Ok(mut g) = m.lock()
    {
        *g = None;
    }
}

/// Resolves the foreground window's real PID (unwrapping UWP `ApplicationFrameHost.exe`
/// `CoreWindow` child windows), executable name, full path, and fullscreen coverage.
/// Uses an `HWND` + window-rect fast cache (2 s TTL) to avoid per-second `OpenProcess`
/// and image-path kernel calls while the same window stays focused.
#[cfg(windows)]
pub fn query_foreground_app() -> Option<ForegroundApp> {
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    };
    use windows::core::{BOOL, PWSTR};

    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut rect = RECT::default();
        let (win_w, win_h) = if GetWindowRect(fg, &mut rect).is_ok() {
            (rect.right - rect.left, rect.bottom - rect.top)
        } else {
            (0, 0)
        };
        let hwnd_raw = fg.0 as isize;
        let rect_arr = [rect.left, rect.top, rect.right, rect.bottom];
        let cache = FG_CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(g) = cache.lock()
            && let Some(c) = g.as_ref()
            && c.hwnd == hwnd_raw
            && c.rect == rect_arr
            && c.at.elapsed() < Duration::from_secs(2)
        {
            return c.app.clone();
        }

        let mut fg_pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid == 0 {
            return None;
        }

        // Unwrap UWP ApplicationFrameHost child CoreWindow PID when present.
        let mut real_pid = fg_pid;
        let (fg_exe, _) = query_process_image_path(fg_pid);
        if fg_exe.eq_ignore_ascii_case("applicationframehost.exe") {
            struct ChildProbe {
                host_pid: u32,
                child_pid: u32,
            }
            let mut probe = ChildProbe {
                host_pid: fg_pid,
                child_pid: 0,
            };
            unsafe extern "system" fn find_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
                let p = unsafe { &mut *(lparam.0 as *mut ChildProbe) };
                let mut pid = 0u32;
                unsafe {
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                }
                if pid != 0 && pid != p.host_pid {
                    p.child_pid = pid;
                    return BOOL(0);
                }
                BOOL(1)
            }
            let _ = EnumChildWindows(
                Some(fg),
                Some(find_child),
                LPARAM((&mut probe as *mut ChildProbe) as isize),
            );
            if probe.child_pid != 0 {
                real_pid = probe.child_pid;
            }
        }

        let (exe_name, full_path) = if real_pid == fg_pid {
            let mut buf = [0u16; 520];
            let mut len = buf.len() as u32;
            let mut full = String::new();
            if let Ok(proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, real_pid) {
                let ok = QueryFullProcessImageNameW(
                    proc,
                    PROCESS_NAME_WIN32,
                    PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok();
                let _ = CloseHandle(proc);
                if ok && len > 0 {
                    full = String::from_utf16_lossy(&buf[..len as usize]);
                }
            }
            let exe = full.rsplit('\\').next().unwrap_or(&full).to_string();
            (exe, full)
        } else {
            query_process_image_path(real_pid)
        };

        // Fullscreen or borderless fullscreen check (>= 90% width & height of its monitor).
        let mut is_fs = false;
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if !mon.is_invalid() {
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let mw = (mi.rcMonitor.right - mi.rcMonitor.left).max(1);
                let mh = (mi.rcMonitor.bottom - mi.rcMonitor.top).max(1);
                if win_w * 100 >= mw * 90 && win_h * 100 >= mh * 90 {
                    is_fs = true;
                }
            }
        }

        let result = Some(ForegroundApp {
            pid: real_pid,
            exe_name,
            full_path,
            is_fullscreen_or_borderless: is_fs,
            window_width: win_w,
            window_height: win_h,
        });
        if let Ok(mut g) = cache.lock() {
            *g = Some(CachedForeground {
                hwnd: hwnd_raw,
                rect: rect_arr,
                at: Instant::now(),
                app: result.clone(),
            });
        }
        result
    }
}

#[cfg(not(windows))]
pub fn query_foreground_app() -> Option<ForegroundApp> {
    None
}

/// Queries `(exe_name, full_path)` for a process ID via `PROCESS_QUERY_LIMITED_INFORMATION`
/// (works on anti-cheat protected games and elevated processes).
#[cfg(windows)]
pub fn query_process_image_path(pid: u32) -> (String, String) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::PWSTR;

    if pid == 0 {
        return (String::new(), String::new());
    }
    unsafe {
        if let Ok(proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = [0u16; 520];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                proc,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(proc);
            if ok && len > 0 {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                let exe = full.rsplit('\\').next().unwrap_or(&full).to_string();
                return (exe, full);
            }
        }
    }
    (String::new(), String::new())
}

#[cfg(not(windows))]
pub fn query_process_image_path(_pid: u32) -> (String, String) {
    (String::new(), String::new())
}

/// Returns the foreground game `(pid, exe_name)` if the active foreground window is a recognized
/// game (strictly honoring whitelist, blacklist, GameConfigStore, and fullscreen signals).
/// Used by Auto-Switch Desktop Preset, Auto-Start/Stop Instant Replay, and FPS (`GamesOnly`).
pub fn active_foreground_game() -> Option<(u32, String)> {
    let app = query_foreground_app()?;
    let lower = app.exe_name.to_ascii_lowercase();
    let in_store = is_in_windows_game_store(&lower);
    let is_electron = is_packaged_electron_or_cef(&app.full_path);
    let g = rules_lock().lock().unwrap_or_else(|e| e.into_inner());
    let matched = classify_app(
        &app.exe_name,
        &app.full_path,
        app.is_fullscreen_or_borderless,
        app.window_width,
        app.window_height,
        in_store,
        is_electron,
        &g.whitelist,
        &g.blacklist,
        g.mode,
        true,
    );
    matched.then_some((app.pid, app.exe_name))
}

/// Resolves the foreground PID eligible for FPS measurement according to the current `GameRules`:
/// - `GamesOnly` (default): only recognized games (4-signal detection + whitelist/blacklist).
/// - `All3d`: any foreground non-shell app (`>= 320x240`) not on user blacklist.
pub fn resolve_fps_target_pid() -> u32 {
    let Some(app) = query_foreground_app() else {
        return 0;
    };
    let lower = app.exe_name.to_ascii_lowercase();
    let in_store = is_in_windows_game_store(&lower);
    let is_electron = is_packaged_electron_or_cef(&app.full_path);
    let g = rules_lock().lock().unwrap_or_else(|e| e.into_inner());
    if classify_app(
        &app.exe_name,
        &app.full_path,
        app.is_fullscreen_or_borderless,
        app.window_width,
        app.window_height,
        in_store,
        is_electron,
        &g.whitelist,
        &g.blacklist,
        g.mode,
        false,
    ) {
        app.pid
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_ascii_lowercase()).collect()
    }

    #[test]
    fn whitelist_overrides_blacklist_and_non_game_filter() {
        let wl = set(&["chrome.exe"]);
        let bl = set(&["chrome.exe"]);
        assert!(classify_app(
            "chrome.exe",
            r"C:\Program Files\Google\Chrome\chrome.exe",
            false,
            1280,
            720,
            false,
            false,
            &wl,
            &bl,
            FpsDetectMode::GamesOnly,
            true,
        ));
    }

    #[test]
    fn blacklist_blocks_even_fullscreen_and_all3d() {
        let wl = HashSet::new();
        let bl = set(&["mygame.exe"]);
        assert!(!classify_app(
            "mygame.exe",
            r"D:\Games\mygame.exe",
            true,
            2560,
            1440,
            true,
            false,
            &wl,
            &bl,
            FpsDetectMode::All3d,
            false,
        ));
    }

    #[test]
    fn wallpaper_and_electron_blocked_in_games_only() {
        let empty = HashSet::new();
        assert!(!classify_app(
            "wallpaper64.exe",
            r"D:\Steam\wallpaper_engine\wallpaper64.exe",
            true,
            2560,
            1440,
            false,
            false,
            &empty,
            &empty,
            FpsDetectMode::GamesOnly,
            true,
        ));
        assert!(!classify_app(
            "randomapp.exe",
            r"C:\Apps\RandomApp\randomapp.exe",
            true,
            1920,
            1080,
            false,
            true,
            &empty,
            &empty,
            FpsDetectMode::GamesOnly,
            true,
        ));
    }

    #[test]
    fn windowed_game_in_game_store_is_recognized() {
        let empty = HashSet::new();
        assert!(classify_app(
            "GenshinImpact.exe",
            r"D:\Games\GenshinImpact.exe",
            false,
            1280,
            720,
            true,
            false,
            &empty,
            &empty,
            FpsDetectMode::GamesOnly,
            true,
        ));
    }

    #[test]
    fn merge_exe_input_deduplicates_case_insensitively() {
        let merged = merge_exe_input(
            "Steam.exe, gameA.exe",
            &[
                std::path::PathBuf::from(r"D:\Games\GAMEA.EXE"),
                std::path::PathBuf::from(r"D:\Games\Sub\GameB.exe"),
            ],
        );
        assert_eq!(merged, "steam.exe, gamea.exe, gameb.exe");
    }
}
