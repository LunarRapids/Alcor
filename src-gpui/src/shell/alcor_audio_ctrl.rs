//! On-demand Windows Core Audio per-app media volume & per-app playback output device router
//! for the Taskbar Media Player hover flyout.
//!
//! Power & battery discipline:
//! - Zero background polling: Core Audio sessions and endpoints are queried strictly when the
//!   flyout opens, when the active SMTC player changes while the flyout is open, or on user input.
//! - Per-app output routing uses Windows 10/11's native `Windows.Media.Internal.AudioPolicyConfig`
//!   (`IAudioPolicyConfigFactory`) — NEVER modifying the system-wide default audio device.
//! - Auto-reset on app exit uses a single lazily spawned thread blocked on kernel
//!   `WaitForMultipleObjects(..., INFINITE)` (0% CPU, 0 timers, exits itself when no routes remain),
//!   backed by crash-safe recovery state inside Alcor's portable `data/` directory.

#![cfg(windows)]

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HMODULE, PROPERTYKEY, S_OK, WAIT_FAILED, WAIT_OBJECT_0,
};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE,
    IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegDeleteTreeW, RegEnumKeyExW, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, SetEvent,
    WaitForMultipleObjects,
};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCSTR, PCWSTR, PWSTR, w};

/// `PKEY_Device_FriendlyName` `{a45c254e-df1c-4efd-8020-67d146a850e0}`, pid `14`.
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// `DEVINTERFACE_AUDIO_RENDER` `{e6327cad-dcec-4949-ae8a-991e976a79d2}`.
const RENDER_INTERFACE_GUID: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";
const REG_DEFAULT_ENDPOINT_PATH: PCWSTR =
    w!(r"Software\Microsoft\Multimedia\Audio\DefaultEndpoint");
const STILL_ACTIVE_CODE: u32 = 259;

#[derive(Debug, Clone, Default)]
pub(crate) struct AudioOutputDevice {
    pub id: String,
    pub name: String,
    /// Whether this device is the Windows system default playback endpoint.
    pub is_default: bool,
    /// Whether this device is the active playback endpoint for the currently shown media app
    /// (its per-app routed endpoint if overridden, otherwise the Windows system default).
    pub is_selected: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct AudioFlyoutState {
    /// Whether a controllable per-app WASAPI audio session exists for the active SMTC player.
    /// When `false`, volume controls MUST stay dimmed & disabled — never touching system volume.
    pub media_vol_available: bool,
    pub media_vol_pct: u8,
    pub media_muted: bool,
    /// Whether per-app output device routing is available for the active SMTC player.
    /// When `false` (idle, unmatched, or unsupported OS build), output switcher stays dimmed & disabled.
    pub media_output_available: bool,
    pub devices: Vec<AudioOutputDevice>,
}

struct MatchedSession {
    score: u32,
    pid: u32,
    device_id: String,
    vol: ISimpleAudioVolume,
}

fn ensure_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// Queries the executable path and lowercase stem (without `.exe`) for a PID.
fn process_exe_info(pid: u32) -> (String, String) {
    if pid == 0 {
        return (String::new(), String::new());
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), String::new());
        };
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
            return (String::new(), String::new());
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase();
        let file = path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .trim_end_matches(".exe")
            .to_string();
        (path, file)
    }
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE_CODE;
        let _ = CloseHandle(h);
        ok
    }
}

/// Normalizes an SMTC `(app_id, app_display_name)` pair into candidate lowercase tokens for
/// matching against WASAPI `IAudioSessionControl2` process stems, session identifiers, and
/// UWP package family names.
fn smtc_match_tokens(app_id: &str, app_display_name: &str) -> (Vec<String>, Vec<String>) {
    let mut strong = Vec::<String>::new();
    let mut soft = Vec::<String>::new();

    let push_uniq = |dst: &mut Vec<String>, raw: &str| {
        let t = raw.trim().to_ascii_lowercase();
        if t.len() >= 2 && !dst.iter().any(|x| x == &t) {
            dst.push(t);
        }
    };

    let raw_id = app_id.trim();
    if !raw_id.is_empty() {
        let lower = raw_id.to_ascii_lowercase();
        push_uniq(&mut strong, &lower);

        if let Some((pkg_family, _)) = lower.split_once('!') {
            push_uniq(&mut strong, pkg_family);
            if let Some((pkg_name, _)) = pkg_family.split_once('_') {
                push_uniq(&mut strong, pkg_name);
                if let Some(last_dot) = pkg_name.rsplit('.').next() {
                    push_uniq(&mut soft, last_dot);
                }
            }
        }

        let base = lower
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&lower)
            .split('!')
            .next()
            .unwrap_or(&lower);
        let stem = base.strip_suffix(".exe").unwrap_or(base);
        push_uniq(&mut strong, stem);
        if let Some(last_dot) = stem.rsplit('.').next() {
            if last_dot.len() >= 3 && last_dot != "app" && last_dot != "exe" {
                push_uniq(&mut soft, last_dot);
            }
        }

        const KNOWN_ALIASES: &[(&str, &[&str])] = &[
            ("308046b0af4a39cb", &["firefox"]),
            ("msedge", &["msedge"]),
            ("microsoft.microsoftedge", &["msedge"]),
            ("chrome", &["chrome"]),
            ("brave", &["brave"]),
            ("opera", &["opera"]),
            ("vivaldi", &["vivaldi"]),
            ("spotify", &["spotify"]),
            ("cloudmusic", &["cloudmusic"]),
            ("qqmusic", &["qqmusic"]),
            ("kugou", &["kugou"]),
            ("kwmusic", &["kwmusic"]),
            ("applemusic", &["applemusic"]),
            ("potplayer", &["potplayermini64", "potplayermini", "potplayer"]),
            ("bilibili", &["bilibili"]),
            ("foobar2000", &["foobar2000"]),
            ("vlc", &["vlc"]),
            ("musicbee", &["musicbee"]),
            ("lx-music", &["lx-music-desktop"]),
            ("yesplaymusic", &["yesplaymusic"]),
            ("soda", &["soda", "qishui"]),
            ("qishui", &["soda", "qishui"]),
        ];
        for &(needle, stems) in KNOWN_ALIASES {
            if lower.contains(needle) {
                for &s in stems {
                    push_uniq(&mut strong, s);
                }
            }
        }
    }

    let disp = app_display_name.trim().to_lowercase();
    if !disp.is_empty() {
        push_uniq(&mut soft, &disp);
        let compact: String = disp
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if compact.len() >= 3 {
            push_uniq(&mut soft, &compact);
        }
        // Localized / English player display names -> exe stem (Unicode escapes keep source ASCII)
        const DISPLAY_ALIASES: &[(&str, &[&str])] = &[
            ("\u{7f51}\u{6613}\u{4e91}\u{97f3}\u{4e50}", &["cloudmusic"]),
            ("netease", &["cloudmusic"]),
            ("qq\u{97f3}\u{4e50}", &["qqmusic"]),
            ("qq music", &["qqmusic"]),
            ("\u{9177}\u{72d7}", &["kugou"]),
            ("\u{9177}\u{6211}", &["kwmusic"]),
            ("\u{6c7d}\u{6c34}\u{97f3}\u{4e50}", &["soda", "qishui"]),
            ("\u{54d4}\u{54e9}\u{54d4}\u{54e9}", &["bilibili"]),
            ("microsoft edge", &["msedge"]),
            ("google chrome", &["chrome"]),
            ("firefox", &["firefox"]),
            ("apple music", &["applemusic"]),
            ("spotify", &["spotify"]),
            ("potplayer", &["potplayermini64", "potplayermini", "potplayer"]),
        ];
        for &(needle, stems) in DISPLAY_ALIASES {
            if disp.contains(needle) {
                for &s in stems {
                    push_uniq(&mut strong, s);
                }
            }
        }
    }

    (strong, soft)
}

fn score_session_match(
    proc_stem: &str,
    proc_path: &str,
    session_id: &str,
    sess_display: &str,
    strong: &[String],
    soft: &[String],
) -> u32 {
    let mut score = 0u32;
    for tok in strong {
        if !proc_stem.is_empty() && proc_stem == tok {
            score = score.max(100);
        } else if !session_id.is_empty() && tok.len() >= 4 && session_id.contains(tok.as_str()) {
            score = score.max(92);
        } else if !proc_path.is_empty()
            && tok.len() >= 4
            && (proc_path.ends_with(&format!("\\{tok}.exe"))
                || proc_path.contains(&format!("\\{tok}\\")))
        {
            score = score.max(88);
        }
    }
    if score == 0 {
        for tok in soft {
            if tok.len() < 3 {
                continue;
            }
            if !proc_stem.is_empty() && proc_stem == tok {
                score = score.max(80);
            } else if !sess_display.is_empty() && sess_display.contains(tok.as_str()) {
                score = score.max(70);
            } else if !proc_stem.is_empty()
                && proc_stem.len() >= 4
                && (proc_stem.contains(tok.as_str()) || tok.contains(proc_stem))
            {
                score = score.max(64);
            }
        }
    }
    score
}

/// Scans ALL active render endpoints (not just system default, so apps already routed to a
/// non-default output device remain controllable!) and returns matching WASAPI sessions.
unsafe fn find_matching_media_sessions(
    enumerator: &IMMDeviceEnumerator,
    app_id: &str,
    app_display_name: &str,
) -> Vec<MatchedSession> {
    let (strong, soft) = smtc_match_tokens(app_id, app_display_name);
    if strong.is_empty() && soft.is_empty() {
        return Vec::new();
    }

    let Ok(coll) = (unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }) else {
        return Vec::new();
    };
    let Ok(dev_count) = (unsafe { coll.GetCount() }) else {
        return Vec::new();
    };

    let mut matches = Vec::<MatchedSession>::new();
    for d_idx in 0..dev_count {
        let Ok(dev) = (unsafe { coll.Item(d_idx) }) else {
            continue;
        };
        let device_id = unsafe {
            dev.GetId()
                .ok()
                .map(|pw| {
                    let s = pw.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pw.0.cast()));
                    s
                })
                .unwrap_or_default()
        };
        let Ok(mgr) = (unsafe { dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else {
            continue;
        };
        let Ok(sess_enum) = (unsafe { mgr.GetSessionEnumerator() }) else {
            continue;
        };
        let Ok(count) = (unsafe { sess_enum.GetCount() }) else {
            continue;
        };
        for i in 0..count {
            let Ok(ctrl) = (unsafe { sess_enum.GetSession(i) }) else {
                continue;
            };
            let Ok(state) = (unsafe { ctrl.GetState() }) else {
                continue;
            };
            if state == AudioSessionStateExpired {
                continue;
            }
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            if unsafe { ctrl2.IsSystemSoundsSession() } == S_OK {
                continue;
            }
            let pid = unsafe { ctrl2.GetProcessId() }.unwrap_or(0);
            let (proc_path, proc_stem) = process_exe_info(pid);
            let session_id = unsafe {
                ctrl2
                    .GetSessionIdentifier()
                    .ok()
                    .map(|pw| {
                        let s = pw.to_string().unwrap_or_default().to_ascii_lowercase();
                        CoTaskMemFree(Some(pw.0.cast()));
                        s
                    })
                    .unwrap_or_default()
            };
            let sess_display = unsafe {
                ctrl.GetDisplayName()
                    .ok()
                    .map(|pw| {
                        let s = pw.to_string().unwrap_or_default().to_lowercase();
                        CoTaskMemFree(Some(pw.0.cast()));
                        s
                    })
                    .unwrap_or_default()
            };

            let base_score = score_session_match(
                &proc_stem,
                &proc_path,
                &session_id,
                &sess_display,
                &strong,
                &soft,
            );
            if base_score == 0 {
                continue;
            }
            let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            let active_bonus = if state == AudioSessionStateActive {
                20
            } else {
                0
            };
            matches.push(MatchedSession {
                score: base_score + active_bonus,
                pid,
                device_id: device_id.clone(),
                vol,
            });
        }
    }

    matches.sort_by(|a, b| b.score.cmp(&a.score));
    matches
}

// -----------------------------------------------------------------------------
// WinRT `Windows.Media.Internal.AudioPolicyConfig` per-app audio routing
// -----------------------------------------------------------------------------

/// `IAudioPolicyConfigFactory` vtable layout (verified `S_OK` on Win11 26H2):
/// - `0..2`: `IUnknown`
/// - `3..5`: `IInspectable`
/// - `6..24`: 19 internal methods
/// - `25`: `SetPersistedDefaultAudioEndpoint(pid, flow, role, HSTRING)`
/// - `26`: `GetPersistedDefaultAudioEndpoint(pid, flow, role, *mut HSTRING)`
#[repr(C)]
struct IAudioPolicyConfigVtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32,
    _inspectable: [usize; 3],
    _pad: [usize; 19],
    set_persisted: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        u32,
        i32,
        i32,
        *mut std::ffi::c_void,
    ) -> HRESULT,
    get_persisted: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        u32,
        i32,
        i32,
        *mut *mut std::ffi::c_void,
    ) -> HRESULT,
}

struct CombaseWinRt {
    ro_get_activation_factory: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *const GUID,
        *mut *mut std::ffi::c_void,
    ) -> HRESULT,
    windows_delete_string: unsafe extern "system" fn(*mut std::ffi::c_void) -> HRESULT,
    windows_get_string_raw_buffer:
        unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> *const u16,
}

fn combase_winrt() -> Option<&'static CombaseWinRt> {
    static API: OnceLock<Option<CombaseWinRt>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let hmod: HMODULE = LoadLibraryW(w!("combase.dll")).ok()?;
        let p_ro = GetProcAddress(hmod, PCSTR(c"RoGetActivationFactory".as_ptr().cast()))?;
        let p_del = GetProcAddress(hmod, PCSTR(c"WindowsDeleteString".as_ptr().cast()))?;
        let p_buf = GetProcAddress(hmod, PCSTR(c"WindowsGetStringRawBuffer".as_ptr().cast()))?;
        Some(CombaseWinRt {
            ro_get_activation_factory: std::mem::transmute(p_ro),
            windows_delete_string: std::mem::transmute(p_del),
            windows_get_string_raw_buffer: std::mem::transmute(p_buf),
        })
    })
    .as_ref()
}

struct AudioPolicyFactory {
    raw: *mut std::ffi::c_void,
}

impl Drop for AudioPolicyFactory {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                let vtbl = *(self.raw as *const *const IAudioPolicyConfigVtbl);
                ((*vtbl).release)(self.raw);
            }
        }
    }
}

impl AudioPolicyFactory {
    fn open() -> Option<Self> {
        // Win10 20H1+ & Win11 21H2-26H2 IID, followed by Win10 1809-1909 fallback IID.
        const IID_21H2: GUID = GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324);
        const IID_DOWNLEVEL: GUID = GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258);

        let api = combase_winrt()?;
        let class_hs = HSTRING::from("Windows.Media.Internal.AudioPolicyConfig");
        let class_raw = unsafe { std::mem::transmute_copy::<HSTRING, *mut std::ffi::c_void>(&class_hs) };

        for iid in [IID_21H2, IID_DOWNLEVEL] {
            let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            let hr = unsafe { (api.ro_get_activation_factory)(class_raw, &iid, &mut ptr) };
            if hr.is_ok() && !ptr.is_null() {
                return Some(Self { raw: ptr });
            }
        }
        None
    }

    fn get_persisted_render(&self, pid: u32) -> Option<String> {
        let api = combase_winrt()?;
        unsafe {
            let vtbl = *(self.raw as *const *const IAudioPolicyConfigVtbl);
            for role in [0i32, 1i32] {
                let mut out_hs: *mut std::ffi::c_void = std::ptr::null_mut();
                let hr = ((*vtbl).get_persisted)(self.raw, pid, 0 /* eRender */, role, &mut out_hs);
                if hr.is_ok() {
                    if out_hs.is_null() {
                        continue;
                    }
                    let mut len = 0u32;
                    let buf = (api.windows_get_string_raw_buffer)(out_hs, &mut len);
                    let text = if !buf.is_null() && len > 0 {
                        String::from_utf16_lossy(std::slice::from_raw_parts(buf, len as usize))
                    } else {
                        String::new()
                    };
                    let _ = (api.windows_delete_string)(out_hs);
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
            // Distinguish "API succeeded with no override" vs unsupported error.
            let mut probe_hs: *mut std::ffi::c_void = std::ptr::null_mut();
            let hr = ((*vtbl).get_persisted)(self.raw, pid, 0, 0, &mut probe_hs);
            if !probe_hs.is_null() {
                let _ = (api.windows_delete_string)(probe_hs);
            }
            hr.is_ok().then(String::new)
        }
    }

    fn set_persisted_render(&self, pid: u32, winrt_device_id: Option<&str>) -> bool {
        let hs_holder = winrt_device_id.map(HSTRING::from);
        let raw_hs = hs_holder
            .as_ref()
            .map(|h| unsafe { std::mem::transmute_copy::<HSTRING, *mut std::ffi::c_void>(h) })
            .unwrap_or(std::ptr::null_mut());
        unsafe {
            let vtbl = *(self.raw as *const *const IAudioPolicyConfigVtbl);
            let r0 = ((*vtbl).set_persisted)(self.raw, pid, 0 /* eRender */, 0 /* eConsole */, raw_hs);
            let r1 =
                ((*vtbl).set_persisted)(self.raw, pid, 0 /* eRender */, 1 /* eMultimedia */, raw_hs);
            let r2 = ((*vtbl).set_persisted)(
                self.raw,
                pid,
                0, /* eRender */
                2, /* eCommunications */
                raw_hs,
            );
            r0.is_ok() || r1.is_ok() || r2.is_ok()
        }
    }
}

fn imm_to_winrt_render_id(imm_id: &str) -> String {
    format!(r"\\?\SWD#MMDEVAPI#{imm_id}#{RENDER_INTERFACE_GUID}")
}

fn extract_imm_id_from_winrt(winrt: &str) -> Option<String> {
    let lower = winrt.to_ascii_lowercase();
    let marker = "swd#mmdevapi#";
    let start = lower.find(marker)? + marker.len();
    let rest = &winrt[start..];
    let end = rest.find("#{")?;
    let id = rest[..end].trim();
    (!id.is_empty()).then(|| id.to_string())
}

// -----------------------------------------------------------------------------
// Zero-polling auto-reset on app exit + crash-safe `data/` persistence
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAppRoute {
    pid: u32,
    app_key: String,
    subkeys: Vec<String>,
}

struct TrackedRoute {
    pid: u32,
    app_key: String,
    subkeys: Vec<String>,
    /// Open `SYNCHRONIZE` process handle so kernel `WaitForMultipleObjects` wakes instantaneously
    /// on exit with 0% idle CPU and zero polling.
    proc_handle: usize,
}

struct RouteTracker {
    routes: HashMap<u32, TrackedRoute>,
    /// Process handles deferred for closing strictly by the watcher thread after
    /// `WaitForMultipleObjects` returns, eliminating concurrent CloseHandle-while-waiting UB.
    pending_close: Vec<usize>,
    wake_event: usize,
    watcher_running: bool,
    shutting_down: bool,
}

static ROUTE_TRACKER: OnceLock<(Mutex<RouteTracker>, Condvar)> = OnceLock::new();

fn tracker_pair() -> &'static (Mutex<RouteTracker>, Condvar) {
    ROUTE_TRACKER.get_or_init(|| {
        let ev = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map(|h| h.0 as usize)
            .unwrap_or(0);
        (
            Mutex::new(RouteTracker {
                routes: HashMap::new(),
                pending_close: Vec::new(),
                wake_event: ev,
                watcher_running: false,
                shutting_down: false,
            }),
            Condvar::new(),
        )
    })
}

fn tracker() -> &'static Mutex<RouteTracker> {
    &tracker_pair().0
}

fn routes_state_path() -> PathBuf {
    alcor_app::settings::portable_data_root().join("alcor_audio_routes.json")
}

fn save_routes_snapshot(routes: &HashMap<u32, TrackedRoute>) {
    let path = routes_state_path();
    if routes.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let list: Vec<PersistedAppRoute> = routes
        .values()
        .map(|r| PersistedAppRoute {
            pid: r.pid,
            app_key: r.app_key.clone(),
            subkeys: r.subkeys.clone(),
        })
        .collect();
    if let Ok(json) = serde_json::to_vec(&list) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &json).is_ok() {
            if std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::write(&path, &json);
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

fn snapshot_default_endpoint_subkeys() -> HashSet<String> {
    let mut out = HashSet::new();
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            REG_DEFAULT_ENDPOINT_PATH,
            None,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return out;
        }
        let mut index = 0u32;
        let mut name_buf = [0u16; 260];
        loop {
            let mut name_len = name_buf.len() as u32;
            let status = RegEnumKeyExW(
                hkey,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            );
            if status.is_err() {
                break;
            }
            if name_len > 0 {
                out.insert(String::from_utf16_lossy(&name_buf[..name_len as usize]));
            }
            index += 1;
            if index > 512 {
                break;
            }
        }
        let _ = RegCloseKey(hkey);
    }
    out
}

fn delete_default_endpoint_subkeys(subkeys: &[String]) {
    for sub in subkeys {
        let clean = sub.trim();
        if clean.is_empty() || clean.contains('\\') || clean.contains('/') {
            continue;
        }
        let full = HSTRING::from(format!(
            r"Software\Microsoft\Multimedia\Audio\DefaultEndpoint\{clean}"
        ));
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &full);
        }
    }
}

fn clear_route_in_windows(pid: u32, subkeys: &[String]) {
    ensure_com();
    if let Some(factory) = AudioPolicyFactory::open() {
        let _ = factory.set_persisted_render(pid, None);
    }
    delete_default_endpoint_subkeys(subkeys);
}

fn close_raw_handles(handles: Vec<usize>) {
    for h in handles {
        if h != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(h as *mut _));
            }
        }
    }
}

struct WatcherComGuard(bool);
impl Drop for WatcherComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn spawn_exit_watcher_if_needed() {
    let (lock, _) = tracker_pair();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    if g.watcher_running || g.shutting_down || g.routes.is_empty() || g.wake_event == 0 {
        return;
    }
    g.watcher_running = true;
    drop(g);

    let _ = std::thread::Builder::new()
        .name("alcor-audio-route-wait".into())
        .spawn(|| {
            alcor_core::qos::apply_background_eco_qos();
            let _com = WatcherComGuard(
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok(),
            );
            let finish_watcher = || {
                let (lock, cvar) = tracker_pair();
                let to_close = {
                    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                    g.watcher_running = false;
                    cvar.notify_all();
                    std::mem::take(&mut g.pending_close)
                };
                close_raw_handles(to_close);
            };

            loop {
                let (wake_h, waits, has_poll_only, deferred_close): (
                    HANDLE,
                    Vec<(u32, HANDLE)>,
                    bool,
                    Vec<usize>,
                ) = {
                    let mut g = tracker().lock().unwrap_or_else(|e| e.into_inner());
                    let deferred = std::mem::take(&mut g.pending_close);
                    if g.shutting_down || g.routes.is_empty() {
                        drop(g);
                        close_raw_handles(deferred);
                        finish_watcher();
                        return;
                    }
                    let wake = HANDLE(g.wake_event as *mut _);
                    let has_poll_only = g.routes.values().any(|r| r.proc_handle == 0);
                    // WaitForMultipleObjects cap is 64; reserve slot 0 for wake_event.
                    let list: Vec<(u32, HANDLE)> = g
                        .routes
                        .values()
                        .filter(|r| r.proc_handle != 0)
                        .take(63)
                        .map(|r| (r.pid, HANDLE(r.proc_handle as *mut _)))
                        .collect();
                    if list.is_empty() && !has_poll_only {
                        drop(g);
                        close_raw_handles(deferred);
                        finish_watcher();
                        return;
                    }
                    (wake, list, has_poll_only, deferred)
                };
                // Safe: we are NOT inside `WaitForMultipleObjects`, so deferred handles can be closed.
                close_raw_handles(deferred_close);

                let mut handles = Vec::with_capacity(1 + waits.len());
                handles.push(wake_h);
                for &(_, h) in &waits {
                    handles.push(h);
                }

                // Pure kernel sleep (`INFINITE`, 0% CPU) when all routes have kernel wait handles;
                // bounded 3s poll ONLY when an elevated player blocked PROCESS_SYNCHRONIZE.
                let wait_ms = if has_poll_only { 3_000 } else { INFINITE };
                let res = unsafe { WaitForMultipleObjects(&handles, false, wait_ms) };
                if res == windows::Win32::Foundation::WAIT_TIMEOUT {
                    let mut exited = Vec::<(TrackedRoute, bool)>::new();
                    {
                        let mut g = tracker().lock().unwrap_or_else(|e| e.into_inner());
                        let dead_pids: Vec<u32> = g
                            .routes
                            .values()
                            .filter(|r| r.proc_handle == 0 && !is_pid_alive(r.pid))
                            .map(|r| r.pid)
                            .collect();
                        for pid in dead_pids {
                            if let Some(r) = g.routes.remove(&pid) {
                                let still_has_sibling = !r.app_key.is_empty()
                                    && g.routes
                                        .values()
                                        .any(|o| o.app_key.eq_ignore_ascii_case(&r.app_key));
                                exited.push((r, !still_has_sibling));
                            }
                        }
                        if !exited.is_empty() {
                            save_routes_snapshot(&g.routes);
                        }
                    }
                    for (route, clear_subkeys) in exited {
                        clear_route_in_windows(
                            route.pid,
                            if clear_subkeys { &route.subkeys } else { &[] },
                        );
                    }
                    continue;
                }
                if res == WAIT_FAILED {
                    // Never spin at 100% CPU on an invalid wait handle: prune any dead PIDs
                    // and exit cleanly if none remain, or sleep briefly before retrying.
                    let mut exited = Vec::<TrackedRoute>::new();
                    {
                        let mut g = tracker().lock().unwrap_or_else(|e| e.into_inner());
                        let dead_pids: Vec<u32> = g
                            .routes
                            .keys()
                            .copied()
                            .filter(|&pid| !is_pid_alive(pid))
                            .collect();
                        for pid in dead_pids {
                            if let Some(r) = g.routes.remove(&pid) {
                                exited.push(r);
                            }
                        }
                        if !exited.is_empty() {
                            save_routes_snapshot(&g.routes);
                        }
                    }
                    let progressed = !exited.is_empty();
                    for route in exited {
                        clear_route_in_windows(route.pid, &route.subkeys);
                        if route.proc_handle != 0 {
                            unsafe {
                                let _ = CloseHandle(HANDLE(route.proc_handle as *mut _));
                            }
                        }
                    }
                    if !progressed {
                        log::warn!("alcor-audio-route-wait: WaitForMultipleObjects failed; backing off");
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    continue;
                }
                let idx = res.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                if idx == 0 {
                    // Woken up because route set changed or Alcor is shutting down.
                    continue;
                }
                if idx >= 1 && idx <= waits.len() {
                    let (exited_pid, _) = waits[idx - 1];
                    let removed = {
                        let mut g = tracker().lock().unwrap_or_else(|e| e.into_inner());
                        let r = g.routes.remove(&exited_pid);
                        let clear_subkeys = r.as_ref().is_some_and(|removed| {
                            removed.app_key.is_empty()
                                || !g.routes.values().any(|other| {
                                    other.app_key.eq_ignore_ascii_case(&removed.app_key)
                                })
                        });
                        if r.is_some() {
                            save_routes_snapshot(&g.routes);
                        }
                        r.map(|route| (route, clear_subkeys))
                    };
                    if let Some((route, clear_subkeys)) = removed {
                        // Only delete the shared registry subkey once the LAST PID of a multi-process
                        // app (e.g. Chrome/Edge/Spotify) has exited so an idling AudioService child
                        // never resets the app's output mid-session.
                        clear_route_in_windows(
                            route.pid,
                            if clear_subkeys { &route.subkeys } else { &[] },
                        );
                        if route.proc_handle != 0 {
                            unsafe {
                                let _ = CloseHandle(HANDLE(route.proc_handle as *mut _));
                            }
                        }
                    }
                }
            }
        });
}

fn signal_watcher() {
    let ev = {
        let g = tracker().lock().unwrap_or_else(|e| e.into_inner());
        g.wake_event
    };
    if ev != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(ev as *mut _));
        }
    }
}

fn track_app_route(pid: u32, app_key: &str, new_subkeys: Vec<String>) {
    if pid == 0 {
        return;
    }
    let handle_raw = unsafe {
        OpenProcess(PROCESS_SYNCHRONIZE, false, pid)
            .map(|h| h.0 as usize)
            .unwrap_or(0)
    };
    {
        let mut g = tracker().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = g.routes.get_mut(&pid) {
            for s in new_subkeys {
                if !existing.subkeys.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
                    existing.subkeys.push(s);
                }
            }
            if existing.proc_handle == 0 {
                existing.proc_handle = handle_raw;
            } else if handle_raw != 0 {
                unsafe {
                    let _ = CloseHandle(HANDLE(handle_raw as *mut _));
                }
            }
        } else {
            g.routes.insert(
                pid,
                TrackedRoute {
                    pid,
                    app_key: app_key.to_string(),
                    subkeys: new_subkeys,
                    proc_handle: handle_raw,
                },
            );
        }
        save_routes_snapshot(&g.routes);
    }
    signal_watcher();
    spawn_exit_watcher_if_needed();
}

fn untrack_and_clear_pids(pids: &[u32], app_key: &str) {
    let mut immediate_close = Vec::<usize>::new();
    let mut subkeys = Vec::<String>::new();
    {
        let mut g = tracker().lock().unwrap_or_else(|e| e.into_inner());
        let remove_pids: Vec<u32> = g
            .routes
            .iter()
            .filter(|(pid, r)| {
                pids.contains(pid)
                    || (!app_key.is_empty() && r.app_key.eq_ignore_ascii_case(app_key))
            })
            .map(|(pid, _)| *pid)
            .collect();
        for pid in remove_pids {
            if let Some(r) = g.routes.remove(&pid) {
                subkeys.extend(r.subkeys);
                if r.proc_handle != 0 {
                    if g.watcher_running {
                        // Defer CloseHandle to watcher thread after WaitForMultipleObjects wakes.
                        g.pending_close.push(r.proc_handle);
                    } else {
                        immediate_close.push(r.proc_handle);
                    }
                }
            }
        }
        save_routes_snapshot(&g.routes);
    }
    delete_default_endpoint_subkeys(&subkeys);
    close_raw_handles(immediate_close);
    signal_watcher();
}

/// Startup crash-recovery: cleans any leftover per-app audio routes recorded before an
/// unexpected reboot/crash whose processes have already exited, and re-arms kernel exit
/// waits for any still-running processes.
pub(crate) fn cleanup_stale_app_routes() {
    let path = routes_state_path();
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    let Ok(saved) = serde_json::from_slice::<Vec<PersistedAppRoute>>(&bytes) else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    let mut any_rearmed = false;
    for entry in saved {
        if is_pid_alive(entry.pid) {
            track_app_route(entry.pid, &entry.app_key, entry.subkeys);
            any_rearmed = true;
        } else {
            delete_default_endpoint_subkeys(&entry.subkeys);
        }
    }
    if !any_rearmed {
        let _ = std::fs::remove_file(&path);
    }
}

/// Clean shutdown hook: resets every Alcor-created per-app output route back to Windows default
/// and shuts down the kernel wait thread cleanly.
pub(crate) fn reset_all_tracked_app_routes() {
    let (lock, cvar) = tracker_pair();
    let (drained, had_watcher): (Vec<TrackedRoute>, bool) = {
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.shutting_down = true;
        let items: Vec<TrackedRoute> = g.routes.drain().map(|(_, v)| v).collect();
        save_routes_snapshot(&g.routes);
        (items, g.watcher_running)
    };
    signal_watcher();
    if had_watcher {
        // Wait briefly for the watcher thread to exit WaitForMultipleObjects before closing handles.
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = cvar.wait_timeout_while(g, Duration::from_millis(500), |st| st.watcher_running);
    }
    let leftover_pending = {
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut g.pending_close)
    };
    close_raw_handles(leftover_pending);
    for route in drained {
        clear_route_in_windows(route.pid, &route.subkeys);
        if route.proc_handle != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(route.proc_handle as *mut _));
            }
        }
    }
}

// -----------------------------------------------------------------------------
// Public on-demand query & control API for Taskbar Media Player hover flyout
// -----------------------------------------------------------------------------

/// Queries active playback devices and, when `media_active` is true, the per-app WASAPI
/// volume/mute state and per-app audio output routing state of the active SMTC player.
pub(crate) fn query_audio_state(
    media_active: bool,
    app_id: &str,
    app_display_name: &str,
) -> AudioFlyoutState {
    ensure_com();
    let mut out = AudioFlyoutState::default();
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };

        // 1. Enumerate active playback output devices.
        let default_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
            .ok()
            .and_then(|dev| {
                let id_pw = dev.GetId().ok()?;
                let id_str = id_pw.to_string().ok();
                CoTaskMemFree(Some(id_pw.0.cast()));
                id_str
            })
            .unwrap_or_default();

        if let Ok(coll) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            && let Ok(count) = coll.GetCount()
        {
            for i in 0..count {
                let Ok(dev) = coll.Item(i) else { continue };
                let Ok(id_pw) = dev.GetId() else { continue };
                let id = id_pw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(id_pw.0.cast()));
                if id.is_empty() {
                    continue;
                }
                let name = dev
                    .OpenPropertyStore(STGM_READ)
                    .ok()
                    .and_then(|store| store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok())
                    .map(|pv| pv.to_string())
                    .unwrap_or_else(|| id.clone());
                let is_default = !default_id.is_empty() && id.eq_ignore_ascii_case(&default_id);
                out.devices.push(AudioOutputDevice {
                    id,
                    name,
                    is_default,
                    is_selected: is_default,
                });
            }
        }

        // 2. Query per-app volume & per-app output route strictly when a media session is active.
        if media_active {
            let matches = find_matching_media_sessions(&enumerator, app_id, app_display_name);
            if let Some(primary) = matches.first() {
                if let Ok(scalar) = primary.vol.GetMasterVolume() {
                    out.media_vol_available = true;
                    out.media_vol_pct = (scalar.clamp(0.0, 1.0) * 100.0).round() as u8;
                    out.media_muted = primary.vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                }

                // Check per-app output routing availability via AudioPolicyConfig.
                if primary.pid != 0
                    && let Some(factory) = AudioPolicyFactory::open()
                    && let Some(persisted_winrt) = factory.get_persisted_render(primary.pid)
                {
                    out.media_output_available = true;
                    let selected_id = extract_imm_id_from_winrt(&persisted_winrt)
                        .filter(|id| out.devices.iter().any(|d| d.id.eq_ignore_ascii_case(id)))
                        .or_else(|| {
                            (!primary.device_id.is_empty()
                                && out
                                    .devices
                                    .iter()
                                    .any(|d| d.id.eq_ignore_ascii_case(&primary.device_id)))
                            .then(|| primary.device_id.clone())
                        })
                        .unwrap_or_else(|| default_id.clone());

                    for dev in &mut out.devices {
                        dev.is_selected =
                            !selected_id.is_empty() && dev.id.eq_ignore_ascii_case(&selected_id);
                    }
                }
            }
        }
    }
    out
}

/// Sets the per-app volume (`0..=100`) on all matching WASAPI audio sessions for the active
/// SMTC player. Never modifies global Windows master volume.
pub(crate) fn set_media_volume(app_id: &str, app_display_name: &str, pct: u8) -> bool {
    ensure_com();
    let scalar = f32::from(pct.min(100)) / 100.0;
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let matches = find_matching_media_sessions(&enumerator, app_id, app_display_name);
        let mut any_ok = false;
        for m in matches {
            if pct > 0 {
                let _ = m.vol.SetMute(false, std::ptr::null());
            }
            if m.vol.SetMasterVolume(scalar, std::ptr::null()).is_ok() {
                any_ok = true;
            }
        }
        any_ok
    }
}

/// Routes ONLY the active SMTC media app's audio output to `target_device_id`, and arms a
/// zero-polling kernel process-exit watcher so the app automatically resets to the Windows
/// default output device as soon as it exits.
///
/// Never changes the system-wide default playback device.
pub(crate) fn set_media_output_device(
    app_id: &str,
    app_display_name: &str,
    target_device_id: &str,
    is_system_default: bool,
) -> bool {
    if target_device_id.trim().is_empty() {
        return false;
    }
    ensure_com();
    let mut pids = Vec::<u32>::new();
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let matches = find_matching_media_sessions(&enumerator, app_id, app_display_name);
        for m in matches {
            if m.pid != 0 && !pids.contains(&m.pid) {
                pids.push(m.pid);
            }
        }
    }
    if pids.is_empty() {
        return false;
    }
    let Some(factory) = AudioPolicyFactory::open() else {
        return false;
    };
    let app_key = if !app_id.trim().is_empty() {
        app_id.trim()
    } else {
        app_display_name.trim()
    };

    if is_system_default {
        // Switching back onto Windows' system default: clear persisted override cleanly.
        let mut any_ok = false;
        for &pid in &pids {
            if factory.set_persisted_render(pid, None) {
                any_ok = true;
            }
        }
        untrack_and_clear_pids(&pids, app_key);
        return any_ok;
    }

    let before_subkeys = snapshot_default_endpoint_subkeys();
    let winrt_id = imm_to_winrt_render_id(target_device_id);
    let mut succeeded_pids = Vec::<u32>::new();
    for &pid in &pids {
        if factory.set_persisted_render(pid, Some(&winrt_id)) {
            succeeded_pids.push(pid);
        }
    }
    if succeeded_pids.is_empty() {
        return false;
    }
    let after_subkeys = snapshot_default_endpoint_subkeys();
    let mut tracked_subkeys: Vec<String> = after_subkeys
        .difference(&before_subkeys)
        .cloned()
        .collect();
    // Preserve previously recorded subkeys for this app_key when re-switching Device A -> Device B
    // (where Windows reuses the existing registry subkey so `after.difference(&before)` is empty).
    if tracked_subkeys.is_empty() && !app_key.is_empty() {
        let g = tracker().lock().unwrap_or_else(|e| e.into_inner());
        for existing in g.routes.values() {
            if existing.app_key.eq_ignore_ascii_case(app_key) {
                for s in &existing.subkeys {
                    if !tracked_subkeys.iter().any(|x| x.eq_ignore_ascii_case(s)) {
                        tracked_subkeys.push(s.clone());
                    }
                }
            }
        }
    }
    for pid in succeeded_pids {
        track_app_route(pid, app_key, tracked_subkeys.clone());
    }
    true
}
