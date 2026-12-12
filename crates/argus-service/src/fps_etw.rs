//! On-demand, batched DXGI/DxgKrnl Present ETW FPS tracer for Alcor Desktop Monitor.
//! - Completely stopped (zero ETW session, zero CPU) when FPS monitoring is disabled.
//! - Filters strictly by foreground 3D/game PID, computing real-time FPS, 1% Low FPS, and frametime (ms).

use std::collections::{HashMap, VecDeque};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, RECT};
use windows::Win32::System::Diagnostics::Etw::{
    CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, ENABLE_TRACE_PARAMETERS,
    EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_RECORD, EVENT_TRACE_CONTROL_STOP,
    EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2,
    OpenTraceW, PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME, ProcessTrace,
    StartTraceW, TRACE_LEVEL_INFORMATION, WNODE_FLAG_TRACED_GUID,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
};
use windows::core::{GUID, PCWSTR, PWSTR};

const SESSION_NAME: &str = if cfg!(debug_assertions) {
    "AlcorPresentFps (dev)"
} else {
    "AlcorPresentFps"
};

// Microsoft-Windows-DXGI {CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}
// Verified via wevtutil: Present_Start=42, Present_Stop=43, MPO_Start=55, MPO_Stop=56 (keyword 0x2)
const DXGI_PROVIDER_GUID: GUID = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
const DXGI_KEYWORD_PRESENT: u64 = 0x2;
// Microsoft-Windows-DxgKrnl {802EC45A-1E99-4B83-9920-87C98277BA9D}
// Verified via wevtutil: Present=184 (keyword Present = 0x8000000)
const DXGKRNL_PROVIDER_GUID: GUID = GUID::from_u128(0x802ec45a_1e99_4b83_9920_87c98277ba9d);
const DXGKRNL_KEYWORD_PRESENT: u64 = 0x8000000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FpsSnapshot {
    pub active: bool,
    pub target_pid: u32,
    pub process_name: String,
    pub fps: f32,
    pub fps_1_percent_low: f32,
    pub frametime_ms: f32,
}

struct SwapchainActivity {
    count: u32,
    last_ts: i64,
}

struct PresentBuffer {
    pid: u32,
    process_name: String,
    /// Primary swapchain address (filters out helper/overlay/UI swapchains in the same PID)
    primary_swapchain: u64,
    swapchains: HashMap<u64, SwapchainActivity>,
    swapchain_epoch_ts: i64,
    last_dxgi_present_ts: i64,
    last_mpo_ts: i64,
    last_present_ts: i64,
    /// Start timestamp of the current uninterrupted 3D presentation streak.
    sustained_start_ts: i64,
    /// Rolling (qpc_timestamp, frametime_ms) over 2s for PresentMon / RTSS 1% Low + 1s Avg FPS
    samples: VecDeque<(i64, f32)>,
}

struct EtwShared {
    target_pid: AtomicU32,
    buf: Mutex<PresentBuffer>,
}

static SHARED: OnceLock<Arc<EtwShared>> = OnceLock::new();
static LOCAL_FPS: OnceLock<FpsMonitor> = OnceLock::new();
static QPC_FREQ: OnceLock<f64> = OnceLock::new();

fn qpc_freq_hz() -> f64 {
    *QPC_FREQ.get_or_init(|| unsafe {
        let mut f = 0i64;
        let _ = QueryPerformanceFrequency(&mut f);
        if f > 0 { f as f64 } else { 10_000_000.0 }
    })
}

fn qpc_now() -> i64 {
    unsafe {
        let mut c = 0i64;
        let _ = QueryPerformanceCounter(&mut c);
        c
    }
}

fn shared() -> &'static Arc<EtwShared> {
    SHARED.get_or_init(|| {
        Arc::new(EtwShared {
            target_pid: AtomicU32::new(0),
            buf: Mutex::new(PresentBuffer {
                pid: 0,
                process_name: String::new(),
                primary_swapchain: 0,
                swapchains: HashMap::new(),
                swapchain_epoch_ts: 0,
                last_dxgi_present_ts: 0,
                last_mpo_ts: 0,
                last_present_ts: 0,
                sustained_start_ts: 0,
                samples: VecDeque::with_capacity(1536),
            }),
        })
    })
}

pub(crate) struct FpsMonitor {
    inner: Mutex<FpsMonitorInner>,
}

struct FpsMonitorInner {
    active: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl FpsMonitor {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(FpsMonitorInner {
                active: Arc::new(AtomicBool::new(false)),
                worker: None,
            }),
        }
    }

    pub fn set_enabled(&self, enabled: bool, target_pid: Option<u32>) -> bool {
        let mut g = self.inner.lock().unwrap();
        if enabled {
            if let Some(pid) = target_pid {
                shared().target_pid.store(pid, Ordering::Release);
            }
            if !g.active.load(Ordering::Acquire) {
                g.start_session();
            }
        } else if g.active.load(Ordering::Acquire) {
            g.stop_session();
        }
        g.active.load(Ordering::Acquire)
    }

    pub fn snapshot(&self, target_pid: Option<u32>) -> FpsSnapshot {
        let active = self.inner.lock().unwrap().active.load(Ordering::Acquire);
        if !active {
            return FpsSnapshot::default();
        }
        let pid = target_pid.unwrap_or_else(resolve_foreground_game_pid);
        shared().target_pid.store(pid, Ordering::Release);

        let mut buf = shared().buf.lock().unwrap();
        if buf.pid != pid {
            buf.pid = pid;
            buf.process_name = query_process_image_path(pid).0;
            buf.primary_swapchain = 0;
            buf.swapchains.clear();
            buf.swapchain_epoch_ts = 0;
            buf.last_dxgi_present_ts = 0;
            buf.last_mpo_ts = 0;
            buf.last_present_ts = 0;
            buf.sustained_start_ts = 0;
            buf.samples.clear();
            return FpsSnapshot {
                active: true,
                target_pid: pid,
                process_name: buf.process_name.clone(),
                ..Default::default()
            };
        }

        if pid == 0 {
            return FpsSnapshot {
                active: true,
                ..Default::default()
            };
        }

        let now = qpc_now();
        let freq = qpc_freq_hz();

        // If no fresh frames arrived within the last 0.6s, presentation has paused/stopped
        // (e.g. a desktop app finished scrolling or animating): clear streak immediately.
        if buf.last_present_ts == 0 || ((now - buf.last_present_ts) as f64) > freq * 0.6 {
            buf.sustained_start_ts = 0;
            buf.samples.clear();
            return FpsSnapshot {
                active: true,
                target_pid: pid,
                process_name: buf.process_name.clone(),
                ..Default::default()
            };
        }

        // Keep a 2.0-second rolling window for responsive, PresentMon/RTSS-aligned FPS & 1% Low.
        let cutoff_2s = now - (freq * 2.0) as i64;
        while let Some(&(ts, _)) = buf.samples.front() {
            if ts < cutoff_2s {
                buf.samples.pop_front();
            } else {
                break;
            }
        }

        let cutoff_1s = now - freq as i64;
        let samples_1s: Vec<f32> = buf
            .samples
            .iter()
            .filter(|&&(ts, _)| ts >= cutoff_1s)
            .map(|&(_, ft)| ft)
            .collect();

        // Sustained 3D presentation gate: require >= 0.8s of continuous presents and >= 10 frames
        // in the past second so transient desktop UI animations never flicker an FPS reading.
        let sustained_sec = if buf.sustained_start_ts > 0 {
            (buf.last_present_ts - buf.sustained_start_ts) as f64 / freq
        } else {
            0.0
        };
        if sustained_sec < 0.8 || samples_1s.len() < 10 {
            return FpsSnapshot {
                active: true,
                target_pid: pid,
                process_name: buf.process_name.clone(),
                ..Default::default()
            };
        }

        let samples_2s: Vec<f32> = buf.samples.iter().map(|&(_, ft)| ft).collect();
        let (fps, fps_1_low, avg_ft_1s) = compute_fps_metrics(&samples_1s, &samples_2s);
        if fps <= 0.0 {
            return FpsSnapshot {
                active: true,
                target_pid: pid,
                process_name: buf.process_name.clone(),
                ..Default::default()
            };
        }

        FpsSnapshot {
            active: true,
            target_pid: pid,
            process_name: buf.process_name.clone(),
            fps,
            fps_1_percent_low: fps_1_low,
            frametime_ms: avg_ft_1s,
        }
    }
}

/// Computes industry-standard PresentMon / RTSS FPS (`1000 / mean(ft)`) over the 1s window
/// and true frame-count 1% Low FPS (average of the slowest 1% of rendered frames by count,
/// linearly interpolated so single transition/loading stutters do not distort 5s of telemetry).
fn compute_fps_metrics(samples_1s: &[f32], samples_2s: &[f32]) -> (f32, f32, f32) {
    if samples_1s.len() < 2 {
        return (0.0, 0.0, 0.0);
    }
    let sum_1s: f64 = samples_1s.iter().map(|&ft| ft as f64).sum();
    let avg_ft_1s = (sum_1s / samples_1s.len() as f64) as f32;
    let fps = if avg_ft_1s > 0.1 {
        1000.0 / avg_ft_1s
    } else {
        0.0
    };
    if fps <= 0.0 {
        return (0.0, 0.0, 0.0);
    }

    let pool = if samples_2s.len() >= 10 {
        samples_2s
    } else {
        samples_1s
    };
    let mut sorted: Vec<f32> = pool.to_vec();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));

    // Frame-count 1% slowest frames (PresentMon / CapFrameX / RTSS 1% Low Avg)
    let count_target = (sorted.len() as f64 * 0.01).clamp(1.0, sorted.len() as f64);
    let full = count_target.floor() as usize;
    let frac = count_target - full as f64;
    let mut sum_slow = 0.0f64;
    for &ft in sorted.iter().take(full) {
        sum_slow += ft as f64;
    }
    if frac > 0.0 {
        if let Some(&next_ft) = sorted.get(full) {
            sum_slow += (next_ft as f64) * frac;
        }
    }
    let slow_avg_ft = (sum_slow / count_target) as f32;
    let fps_1_low = if slow_avg_ft > 0.1 {
        (1000.0 / slow_avg_ft).min(fps)
    } else {
        fps
    };
    (fps, fps_1_low, avg_ft_1s)
}

impl Drop for FpsMonitorInner {
    fn drop(&mut self) {
        self.stop_session();
    }
}

impl FpsMonitorInner {
    fn start_session(&mut self) {
        stop_existing_session();
        let session_wide: Vec<u16> = SESSION_NAME.encode_utf16().chain(Some(0)).collect();
        let prop_sz = size_of::<EVENT_TRACE_PROPERTIES>() + session_wide.len() * 2 + 64;
        let mut buf = vec![0u8; prop_sz];

        unsafe {
            let props = &mut *(buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>());
            props.Wnode.BufferSize = prop_sz as u32;
            props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
            props.Wnode.ClientContext = 1; // QPC
            props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
            props.BufferSize = 64;
            props.MinimumBuffers = 2;
            props.MaximumBuffers = 8;
            props.FlushTimer = 1;
            props.LoggerNameOffset = size_of::<EVENT_TRACE_PROPERTIES>() as u32;

            let mut session_handle = CONTROLTRACE_HANDLE::default();
            if StartTraceW(&mut session_handle, PCWSTR(session_wide.as_ptr()), props)
                != ERROR_SUCCESS
            {
                return;
            }

            let params = ENABLE_TRACE_PARAMETERS {
                Version: 2,
                ..Default::default()
            };
            // Exact Present keywords verified via `wevtutil`: zero unrelated ETW noise!
            let _ = EnableTraceEx2(
                session_handle,
                &DXGI_PROVIDER_GUID,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                DXGI_KEYWORD_PRESENT,
                0,
                0,
                Some(&params),
            );
            // MatchAllKeyword = DXGKRNL_KEYWORD_PRESENT (0x8000000): ONLY Present events (covers Vulkan/OpenGL/DX9)
            let _ = EnableTraceEx2(
                session_handle,
                &DXGKRNL_PROVIDER_GUID,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                DXGKRNL_KEYWORD_PRESENT,
                DXGKRNL_KEYWORD_PRESENT,
                0,
                Some(&params),
            );

            self.active.store(true, Ordering::Release);
            let active_c = self.active.clone();
            self.worker = std::thread::Builder::new()
                .name("alcor-etw-fps".into())
                .spawn(move || {
                    argus_core::qos::apply_background_eco_qos();
                    run_etw_consumer(active_c);
                })
                .ok();
        }
    }

    fn stop_session(&mut self) {
        self.active.store(false, Ordering::Release);
        stop_existing_session();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        let mut g = shared().buf.lock().unwrap();
        g.primary_swapchain = 0;
        g.swapchains.clear();
        g.swapchain_epoch_ts = 0;
        g.last_dxgi_present_ts = 0;
        g.last_mpo_ts = 0;
        g.last_present_ts = 0;
        g.sustained_start_ts = 0;
        g.samples.clear();
    }
}

fn stop_existing_session() {
    let session_wide: Vec<u16> = SESSION_NAME.encode_utf16().chain(Some(0)).collect();
    let prop_sz = size_of::<EVENT_TRACE_PROPERTIES>() + session_wide.len() * 2 + 64;
    let mut buf = vec![0u8; prop_sz];
    unsafe {
        let props = &mut *(buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>());
        props.Wnode.BufferSize = prop_sz as u32;
        props.LoggerNameOffset = size_of::<EVENT_TRACE_PROPERTIES>() as u32;
        let _ = ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(session_wide.as_ptr()),
            props,
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

fn run_etw_consumer(active: Arc<AtomicBool>) {
    let mut session_wide: Vec<u16> = SESSION_NAME.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut logfile = EVENT_TRACE_LOGFILEW::default();
        logfile.LoggerName = PWSTR(session_wide.as_mut_ptr());
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(etw_event_record_cb);

        let handle = OpenTraceW(&mut logfile);
        if handle.Value == u64::MAX {
            active.store(false, Ordering::Release);
            return;
        }
        let handles = [handle];
        let _ = ProcessTrace(&handles, None, None);
        let _ = CloseTrace(handle);
        active.store(false, Ordering::Release);
    }
}

unsafe extern "system" fn etw_event_record_cb(record: *mut EVENT_RECORD) {
    if record.is_null() {
        return;
    }
    let rec = unsafe { &*record };
    let header = &rec.EventHeader;
    let pid = header.ProcessId;
    let sh = shared();
    let target = sh.target_pid.load(Ordering::Acquire);
    if target == 0 || pid != target {
        return;
    }

    let eid = header.EventDescriptor.Id;
    let is_dxgi_present = header.ProviderId == DXGI_PROVIDER_GUID && eid == 42;
    let is_dxgi_mpo = header.ProviderId == DXGI_PROVIDER_GUID && eid == 55;
    let is_dxgkrnl_present = header.ProviderId == DXGKRNL_PROVIDER_GUID && eid == 184;
    if !is_dxgi_present && !is_dxgi_mpo && !is_dxgkrnl_present {
        return;
    }

    let ts = header.TimeStamp;
    let freq = qpc_freq_hz();
    if let Ok(mut g) = sh.buf.lock() {
        if g.pid != pid {
            return;
        }

        if is_dxgi_present || is_dxgi_mpo {
            // DXGI Present_Start (42) / MPO_Start (55) x64 UserData layout:
            // offset 0: pIDXGISwapChain (u64), offset 8: Flags (u32), offset 12: SyncInterval (u32)
            let mut swapchain = 0u64;
            let mut flags = 0u32;
            if !rec.UserData.is_null() && rec.UserDataLength >= 12 {
                let raw = unsafe {
                    std::slice::from_raw_parts(
                        rec.UserData as *const u8,
                        rec.UserDataLength as usize,
                    )
                };
                swapchain = u64::from_le_bytes(raw[0..8].try_into().unwrap_or([0; 8]));
                flags = u32::from_le_bytes(raw[8..12].try_into().unwrap_or([0; 4]));
            }
            // Skip DXGI_PRESENT_TEST (0x1): occlusion probe only, renders 0 frames.
            if (flags & 0x1) != 0 {
                return;
            }
            if is_dxgi_present {
                g.last_dxgi_present_ts = ts;
            } else {
                // Only use MPO_Start as fallback when DXGI Present_Start is absent
                if g.last_dxgi_present_ts > 0 && ((ts - g.last_dxgi_present_ts) as f64) < freq * 0.5
                {
                    return;
                }
                g.last_mpo_ts = ts;
            }

            // Rolling swapchain selector: automatically tracks whichever swapchain actively
            // drives frames right now so menu->game transitions or alt-tab never stall FPS.
            if swapchain != 0 {
                if g.swapchain_epoch_ts == 0
                    || ((ts - g.swapchain_epoch_ts) as f64) > freq * 1.5
                {
                    g.swapchains.clear();
                    g.swapchain_epoch_ts = ts;
                }
                let entry = g.swapchains.entry(swapchain).or_insert(SwapchainActivity {
                    count: 0,
                    last_ts: ts,
                });
                entry.count = entry.count.saturating_add(1);
                entry.last_ts = ts;
                let new_count = entry.count;

                let prim = g.primary_swapchain;
                let (prim_count, prim_stale) = match g.swapchains.get(&prim) {
                    Some(a) => (a.count, ((ts - a.last_ts) as f64) > freq * 0.35),
                    None => (0, true),
                };
                if prim == 0 || prim_stale || new_count > prim_count.saturating_add(4) {
                    if prim != swapchain {
                        g.primary_swapchain = swapchain;
                        g.last_present_ts = 0;
                        g.sustained_start_ts = 0;
                        g.samples.clear();
                    }
                } else if swapchain != g.primary_swapchain {
                    return;
                }
            }
        } else {
            // DxgKrnl Present (184): fallback ONLY for Vulkan / OpenGL / D3D9 apps without DXGI
            if (g.last_dxgi_present_ts > 0
                && ((ts - g.last_dxgi_present_ts) as f64) < freq * 0.5)
                || (g.last_mpo_ts > 0 && ((ts - g.last_mpo_ts) as f64) < freq * 0.5)
            {
                return;
            }
        }

        if g.last_present_ts > 0 {
            let dt_ms = ((ts - g.last_present_ts) as f64) * 1000.0 / freq;
            // Idle gap (>350ms between presents) breaks the sustained 3D streak, preventing
            // sporadic UI repaints from accumulating into false FPS bursts.
            if dt_ms > 350.0 {
                g.sustained_start_ts = ts;
                g.samples.clear();
            } else if dt_ms > 0.25 {
                if g.sustained_start_ts == 0 {
                    g.sustained_start_ts = g.last_present_ts;
                }
                if g.samples.len() >= 3000 {
                    g.samples.pop_front();
                }
                g.samples.push_back((ts, dt_ms as f32));
            }
        } else {
            g.sustained_start_ts = ts;
        }
        g.last_present_ts = ts;
    }
}

fn is_non_game_process(exe_name: &str, full_path: &str) -> bool {
    let name = exe_name.to_ascii_lowercase();
    if name.is_empty() {
        return true;
    }
    if matches!(
        name.as_str(),
        // Windows shell, overlays & system UI
        "explorer.exe"
            | "dwm.exe"
            | "alcor.exe"
            | "argus.exe"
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
            | "nvidia overlay.exe"
            | "nvidia app.exe"
            | "nvcontainer.exe"
            | "gamebar.exe"
            | "gamebarpresencewriter.exe"
            | "rtss.exe"
            | "msiafterburner.exe"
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
            | "mspaint.exe"
            | "photos.exe"
            | "microsoft.photos.exe"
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
            // Game launchers & hardware monitors
            | "steam.exe"
            | "steamwebhelper.exe"
            | "epicgameslauncher.exe"
            | "epicwebhelper.exe"
            | "battle.net.exe"
            | "wegame.exe"
            | "tgp_daemon.exe"
            | "riotclientux.exe"
            | "eadesktop.exe"
            | "ubisoftconnect.exe"
            | "xboxpcapp.exe"
            | "aida64.exe"
            | "hwinfo64.exe"
            | "cpuz.exe"
            | "gpuz.exe"
    ) {
        return true;
    }

    let path = full_path.to_ascii_lowercase();
    if path.contains("\\windows\\system32\\")
        || path.contains("\\windows\\syswow64\\")
        || path.contains("\\windows\\systemapps\\")
        || path.contains("\\windows\\immersivecontrolpanel\\")
    {
        return true;
    }
    false
}

pub fn resolve_foreground_game_pid() -> u32 {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return 0;
        }
        let mut rect = RECT::default();
        if GetWindowRect(fg, &mut rect).is_ok() {
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 320 || h < 240 {
                return 0;
            }
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == 0 {
            return 0;
        }
        let (exe, full) = query_process_image_path(pid);
        if is_non_game_process(&exe, &full) {
            return 0;
        }
        pid
    }
}

fn query_process_image_path(pid: u32) -> (String, String) {
    if pid == 0 {
        return (String::new(), String::new());
    }
    unsafe {
        // PROCESS_QUERY_LIMITED_INFORMATION + QueryFullProcessImageNameW works on anti-cheat
        // protected games (Vanguard/EAC/BattlEye/ACE) and elevated processes where VM_READ fails!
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

/// Client helper used by Alcor Desktop Monitor to toggle and poll ETW FPS.
/// Runs directly in-process when elevated (zero IPC, always active), and routes
/// through `AlcorPrivileged` service when running as standard user.
pub fn request_fps_control(enabled: bool, target_pid: Option<u32>) -> bool {
    if argus_core::privilege::is_elevated() {
        return LOCAL_FPS
            .get_or_init(FpsMonitor::new)
            .set_enabled(enabled, target_pid);
    }
    matches!(
        crate::request(crate::protocol::Operation::FpsControl {
            enabled,
            target_pid,
        }),
        Ok(Some(crate::protocol::Reply::Done))
    )
}

pub fn poll_fps_snapshot(target_pid: Option<u32>) -> FpsSnapshot {
    if argus_core::privilege::is_elevated() {
        return LOCAL_FPS
            .get_or_init(FpsMonitor::new)
            .snapshot(target_pid);
    }
    match crate::request(crate::protocol::Operation::FpsSnapshot { target_pid }) {
        Ok(Some(crate::protocol::Reply::Fps(snap))) => snap,
        _ => FpsSnapshot::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_fps_metrics, is_non_game_process};

    #[test]
    fn non_game_processes_are_filtered_out() {
        assert!(is_non_game_process(
            "chrome.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe"
        ));
        assert!(is_non_game_process(
            "Code.exe",
            r"C:\Users\dev\AppData\Local\Programs\Microsoft VS Code\Code.exe"
        ));
        assert!(is_non_game_process(
            "WeChat.exe",
            r"C:\Program Files\Tencent\WeChat\WeChat.exe"
        ));
        assert!(is_non_game_process(
            "customtool.exe",
            r"C:\Windows\System32\customtool.exe"
        ));
        assert!(!is_non_game_process(
            "Cyberpunk2077.exe",
            r"D:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe"
        ));
        assert!(!is_non_game_process(
            "GenshinImpact.exe",
            r"E:\Games\Genshin Impact\GenshinImpact.exe"
        ));
    }

    #[test]
    fn steady_frametimes_match_true_fps_and_1pct_low() {
        let s1 = vec![10.0f32; 100];
        let s2 = vec![10.0f32; 200];
        let (fps, low, avg_ft) = compute_fps_metrics(&s1, &s2);
        assert!((fps - 100.0).abs() < 0.01);
        assert!((low - 100.0).abs() < 0.01);
        assert!((avg_ft - 10.0).abs() < 0.01);
    }

    #[test]
    fn single_transition_spike_uses_frame_count_1pct_not_duration_collapse() {
        let mut s2 = vec![10.0f32; 198];
        s2.push(50.0);
        s2.push(20.0);
        let s1 = s2[100..].to_vec();
        let (fps, low, _) = compute_fps_metrics(&s1, &s2);
        // 200 frames -> slowest 1% = 2 frames (50ms + 20ms) -> mean 35ms -> ~28.57 FPS
        assert!(fps > 90.0 && fps < 100.0, "fps={fps}");
        assert!((low - (1000.0 / 35.0)).abs() < 0.1, "low={low}");
    }
}
