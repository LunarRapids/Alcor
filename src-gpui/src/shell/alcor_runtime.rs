//! Central runtime coordinator for Alcor's enhanced features:
//! - FluentFlyout Taskbar Media Player + Above-Taskbar Media Flyout (`MediaWidgetHandle` + `SmtcController`)
//! - Lock Keys Flyout (`LockKeysHook` + `AlcorPopupsHandle`)
//! - Always-Topmost System Status Flyout (never suppressed in fullscreen)
//! - Three-vendor Hardware Instant Replay (`ReplayController` + AC->DC interactive Toast + tray badge)
//! - Global hotkeys for Instant Replay Toggle / Save and Xbox Game Bar Toggle (skipped when blank)

use super::alcor_media_widget::MediaWidgetHandle;
use super::alcor_popups::{AlcorPopupsHandle, PopupAction, StatusTone};
use super::alcor_rtss;
use super::alcor_screenshot;
use crate::hotkey::parse as parse_hotkey;
use crate::native_runtime::Host;
use alcor_app::settings::{AlcorSettings, ReplayBatteryPolicy, ToastClickMode};
use alcor_media::lock_keys::{LlHotkey, LockKeysHook};
use alcor_media::smtc::{MediaCommand, SmtcController};
use alcor_replay::capability::{
    AdmissionResult, current_primary_device_name, probe_hardware_encoder_admission,
    probe_hardware_encoder_admission_for_device,
};
use alcor_replay::controller::{RecordStopReason, ReplayController, ReplayNotice};
use alcor_replay::{ReplayConfig, resolve_replay_tmp_dir};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    UnregisterPowerSettingNotification,
};
use windows::Win32::System::SystemServices::{
    GUID_ACDC_POWER_SOURCE, GUID_CONSOLE_DISPLAY_STATE, GUID_LIDSWITCH_STATE_CHANGE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    PBT_POWERSETTINGCHANGE, PostMessageW, WM_APP, WM_HOTKEY,
};

pub(super) const HOTKEY_REPLAY_TOGGLE: i32 = 0x4101;
pub(super) const HOTKEY_REPLAY_SAVE: i32 = 0x4102;
pub(super) const HOTKEY_GAMEBAR_TOGGLE: i32 = 0x4103;
pub(super) const HOTKEY_SCREENSHOT: i32 = 0x4104;
pub(super) const HOTKEY_DESK_PRESET_CYCLE: i32 = 0x4105;
pub(super) const HOTKEY_RECORD_TOGGLE: i32 = 0x4106;
pub(super) const HOTKEY_RECORD_PAUSE: i32 = 0x4107;
pub(super) const HOTKEY_STUTTER_MARK: i32 = 0x4108;
pub(super) const HOTKEY_GAME_ENTERED: i32 = 0x4109;
pub(super) const HOTKEY_DESK_STYLE_CYCLE: i32 = 0x410A;
pub(super) const HOTKEY_MIC_MUTE: i32 = 0x410B;
pub(super) const WM_APP_SYNC_ALCOR_HOTKEYS: u32 = WM_APP + 0x41;

const ALL_HOTKEY_IDS: [i32; 11] = [
    HOTKEY_RECORD_TOGGLE,
    HOTKEY_RECORD_PAUSE,
    HOTKEY_REPLAY_TOGGLE,
    HOTKEY_REPLAY_SAVE,
    HOTKEY_GAMEBAR_TOGGLE,
    HOTKEY_SCREENSHOT,
    HOTKEY_DESK_PRESET_CYCLE,
    HOTKEY_DESK_STYLE_CYCLE,
    HOTKEY_STUTTER_MARK,
    HOTKEY_GAME_ENTERED,
    HOTKEY_MIC_MUTE,
];

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

static REPLAY_ACTIVE: AtomicBool = AtomicBool::new(false);
static REPLAY_SAVING: AtomicBool = AtomicBool::new(false);
static RECORD_ACTIVE: AtomicBool = AtomicBool::new(false);
static RECORD_PAUSED: AtomicBool = AtomicBool::new(false);
static RECORD_SAVING: AtomicBool = AtomicBool::new(false);
static RECORD_COUNTDOWN_SECS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static RECORD_COUNTDOWN_GEN: AtomicU64 = AtomicU64::new(0);
static RECORD_COUNTDOWN_WAKE: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();
static SUPPRESS_RECORD_STARTED_TOAST: AtomicBool = AtomicBool::new(false);
static REPLAY_SUSPENDED_BY_POWER: AtomicBool = AtomicBool::new(false);
static REPLAY_SUSPENDED_BY_DC_POLICY: AtomicBool = AtomicBool::new(false);
static RECORD_TICK_STOP: AtomicBool = AtomicBool::new(false);
static RECORD_TICK_WAKE: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();
/// Bitmask of Alcor global hotkeys that failed `RegisterHotKey` due to OS conflict:
/// bit 0 = ReplayToggle, bit 1 = ReplaySave, bit 2 = GamebarToggle, bit 3 = Screenshot,
/// bit 4 = PresetCycle, bit 5 = RecordToggle, bit 6 = RecordPause.
static HOTKEY_CONFLICT_MASK: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

fn hotkey_conflict_bit(id: i32) -> u16 {
    match id {
        HOTKEY_REPLAY_TOGGLE => 1 << 0,
        HOTKEY_REPLAY_SAVE => 1 << 1,
        HOTKEY_GAMEBAR_TOGGLE => 1 << 2,
        HOTKEY_SCREENSHOT => 1 << 3,
        HOTKEY_DESK_PRESET_CYCLE => 1 << 4,
        HOTKEY_RECORD_TOGGLE => 1 << 5,
        HOTKEY_RECORD_PAUSE => 1 << 6,
        HOTKEY_STUTTER_MARK => 1 << 7,
        HOTKEY_GAME_ENTERED => 1 << 8,
        HOTKEY_DESK_STYLE_CYCLE => 1 << 9,
        HOTKEY_MIC_MUTE => 1 << 10,
        _ => 0,
    }
}

fn record_tick_signal() -> &'static (Mutex<u64>, Condvar) {
    RECORD_TICK_WAKE.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

fn notify_record_tick() {
    let (lock, cvar) = record_tick_signal();
    if let Ok(mut seq) = lock.lock() {
        *seq = seq.wrapping_add(1);
        cvar.notify_all();
    }
}

fn record_countdown_signal() -> &'static (Mutex<u64>, Condvar) {
    RECORD_COUNTDOWN_WAKE.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

fn notify_record_countdown() {
    let (lock, cvar) = record_countdown_signal();
    if let Ok(mut seq) = lock.lock() {
        *seq = seq.wrapping_add(1);
        cvar.notify_all();
    }
}

/// Cancels an in-flight pre-recording countdown silently (no file created, no toast).
/// Returns `true` if a countdown was active and canceled.
pub fn cancel_record_countdown(app: Option<&Host>) -> bool {
    let was_active = RECORD_COUNTDOWN_SECS.swap(0, Ordering::AcqRel) > 0;
    RECORD_COUNTDOWN_GEN.fetch_add(1, Ordering::AcqRel);
    notify_record_countdown();
    if let Some(st) = STATE.get() {
        st.popups.update_record_countdown(0, String::new());
    }
    if was_active {
        super::sync_tray_badge();
        if let Some(app) = app {
            app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
        }
    }
    was_active
}

fn localize_media_reason(code: &str) -> String {
    match code {
        "no_encoder" | "unsupported" | "unsupported_gpu" => {
            alcor_core::tr!("alcor.reason.noEncoder")
        }
        "no_frames" | "empty_buffer" => alcor_core::tr!("alcor.reason.noFrames"),
        "disk_low" => alcor_core::tr!("alcor.reason.diskLow"),
        "dir_unwritable" => alcor_core::tr!("alcor.reason.dirUnwritable"),
        "display_unavailable" | "no_display" => alcor_core::tr!("alcor.reason.displayUnavailable"),
        "capture_failed" | "capture_init_failed" => alcor_core::tr!("alcor.reason.captureFailed"),
        "encode_failed" => alcor_core::tr!("alcor.reason.encodeFailed"),
        "write_failed" => alcor_core::tr!("alcor.reason.writeFailed"),
        "replay_not_running" => alcor_core::tr!("alcor.reason.replayNotRunning"),
        _ => alcor_core::tr!("alcor.reason.unknown"),
    }
}

/// Returns true if the given Alcor hotkey slot failed system registration (occupied by another app).
pub fn is_hotkey_system_busy(id: i32) -> bool {
    let bit = hotkey_conflict_bit(id);
    bit != 0 && (HOTKEY_CONFLICT_MASK.load(Ordering::Acquire) & bit) != 0
}
static LAST_EFFECTIVE_AC: AtomicBool = AtomicBool::new(true);
static LID_CLOSED: AtomicBool = AtomicBool::new(false);
static POWER_RESUME_GEN: AtomicU64 = AtomicU64::new(0);
static ACDC_DEBOUNCE_GEN: AtomicU64 = AtomicU64::new(0);
static DISPLAY_CHANGE_GEN: AtomicU64 = AtomicU64::new(0);
static LAST_PRIMARY_DEVICE: Mutex<Option<String>> = Mutex::new(None);
static GAME_AUTO_STOP: AtomicBool = AtomicBool::new(false);
static GAME_AUTO_WAKE: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();
/// Runtime-only Desktop Monitor preset override set by game auto-switching (never dirties `settings.json`).
static RUNTIME_DESK_PRESET_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);
/// Original Windows power scheme / Win11 overlay mode saved before game auto-switching, restored on leave/shutdown.
static SAVED_ORIGINAL_POWER_PLAN: Mutex<Option<(alcor_core::power::PowerModeBackend, String)>> =
    Mutex::new(None);

fn restore_saved_power_plan() {
    let orig = SAVED_ORIGINAL_POWER_PLAN
        .lock()
        .ok()
        .and_then(|mut g| g.take());
    if let Some((backend, guid)) = orig {
        let _ = alcor_core::power::set_effective_power_mode(backend, &guid);
    }
}

fn game_auto_signal() -> &'static (Mutex<u64>, Condvar) {
    GAME_AUTO_WAKE.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

/// Wakes the idle `alcor-game-auto` worker immediately on settings or power transitions.
pub fn notify_game_auto() {
    let (lock, cvar) = game_auto_signal();
    if let Ok(mut seq) = lock.lock() {
        *seq = seq.wrapping_add(1);
        cvar.notify_all();
    }
}

/// Returns the active runtime-only preset override (when game auto-switch is active).
pub fn runtime_desk_preset_override() -> Option<String> {
    RUNTIME_DESK_PRESET_OVERRIDE
        .lock()
        .ok()
        .and_then(|g| g.clone())
}

/// Clears any runtime-only game preset override (called when the user manually picks/edits a preset).
pub fn clear_runtime_desk_preset_override() {
    if let Ok(mut g) = RUNTIME_DESK_PRESET_OVERRIDE.lock() {
        *g = None;
    }
}

/// Runtime-only flag set while `desktop_auto_open_with_game` has automatically shown Desktop Monitor
/// for an active game process without mutating the user's persisted `desktop_monitor.enabled = false`.
static GAME_AUTO_OPEN_DESK_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns `true` while Desktop Monitor is temporarily shown by `desktop_auto_open_with_game`.
pub fn is_game_auto_open_desk_active() -> bool {
    GAME_AUTO_OPEN_DESK_ACTIVE.load(Ordering::Acquire)
}

/// State machine coordinating game-triggered Desktop Monitor auto-open/auto-close (Scheme 1:
/// process lifetime — opens on game launch, stays open across brief Alt+Tab while the game process
/// lives, closes when the game process exits, and respects manual open/close choices).
#[derive(Debug, Default)]
struct GameDeskOpenState {
    auto_opened_by_game: bool,
    auto_game_pid: Option<u32>,
    /// Most recent recognized game PID observed while alive, so manually turning
    /// Desktop Monitor OFF after Alt-Tabbing to Alcor still suppresses auto-reopen
    /// for that game session.
    last_seen_game_pid: Option<u32>,
    manual_suppressed_pid: Option<u32>,
}

static GAME_DESK_OPEN_STATE: Mutex<GameDeskOpenState> = Mutex::new(GameDeskOpenState {
    auto_opened_by_game: false,
    auto_game_pid: None,
    last_seen_game_pid: None,
    manual_suppressed_pid: None,
});

impl GameDeskOpenState {
    fn on_manual_toggle(&mut self, now_enabled: bool) {
        if !now_enabled {
            self.manual_suppressed_pid = self
                .auto_game_pid
                .or(self.last_seen_game_pid)
                .or(self.manual_suppressed_pid);
            self.auto_opened_by_game = false;
            self.auto_game_pid = None;
        } else {
            self.manual_suppressed_pid = None;
            self.auto_opened_by_game = false;
            self.auto_game_pid = None;
        }
    }

    fn evaluate_tick<F: Fn(u32) -> bool>(
        &mut self,
        want_auto_open: bool,
        fg_pid: Option<u32>,
        is_alive: F,
        desk_enabled_in_settings: bool,
    ) -> bool {
        if !want_auto_open {
            self.auto_opened_by_game = false;
            self.auto_game_pid = None;
            self.last_seen_game_pid = None;
            self.manual_suppressed_pid = None;
            return false;
        }
        if let Some(pid) = fg_pid {
            self.last_seen_game_pid = Some(pid);
        } else if let Some(seen) = self.last_seen_game_pid
            && !is_alive(seen)
        {
            self.last_seen_game_pid = None;
        }
        if let Some(sup) = self.manual_suppressed_pid
            && !is_alive(sup)
        {
            self.manual_suppressed_pid = None;
        }
        if desk_enabled_in_settings {
            // User explicitly enabled Desktop Monitor permanently; never auto-close it.
            self.auto_opened_by_game = false;
            self.auto_game_pid = None;
            return false;
        }
        if self.auto_opened_by_game {
            if let Some(pid) = fg_pid {
                if Some(pid) == self.manual_suppressed_pid {
                    self.auto_opened_by_game = false;
                    self.auto_game_pid = None;
                    return false;
                }
                self.auto_game_pid = Some(pid);
                return true;
            }
            if let Some(pid) = self.auto_game_pid
                && is_alive(pid)
            {
                // Keep open during Alt+Tab while the game process is still running.
                return true;
            }
            self.auto_opened_by_game = false;
            self.auto_game_pid = None;
            return false;
        }
        if let Some(pid) = fg_pid
            && Some(pid) != self.manual_suppressed_pid
        {
            self.auto_opened_by_game = true;
            self.auto_game_pid = Some(pid);
            return true;
        }
        false
    }
}

/// Notifies the game auto-open state machine whenever the user manually turns Desktop Monitor
/// on or off (from hotkey, tray, or UI toggle).
pub fn on_manual_desk_toggle(now_enabled: bool) {
    let fg_pid = if !now_enabled {
        alcor_core::game_detect::active_foreground_game().map(|(pid, _)| pid)
    } else {
        None
    };
    if let Ok(mut st) = GAME_DESK_OPEN_STATE.lock() {
        st.on_manual_toggle(now_enabled);
        if !now_enabled && st.manual_suppressed_pid.is_none() {
            st.manual_suppressed_pid = fg_pid;
        }
    }
    if !now_enabled || GAME_AUTO_OPEN_DESK_ACTIVE.load(Ordering::Acquire) {
        GAME_AUTO_OPEN_DESK_ACTIVE.store(false, Ordering::Release);
    }
}

/// Set to `true` while `alcor-game-auto` has at least one game automation feature active and
/// display/session are awake, so `EVENT_SYSTEM_FOREGROUND` can wake it with zero polling lag
/// while staying 0-cost when all game automations are OFF.
static GAME_AUTO_LISTENING: AtomicBool = AtomicBool::new(false);

/// Wakes `alcor-game-auto` immediately on foreground window switches (only when listening).
pub fn notify_game_auto_on_foreground() {
    if GAME_AUTO_LISTENING.load(Ordering::Acquire) {
        notify_game_auto();
    }
}

/// State machine coordinating game-triggered Instant Replay with AC/DC power policy
/// and manual user overrides so they never conflict.
#[derive(Debug, Default)]
struct GameReplayState {
    /// True if the active Replay session was auto-started by entering a game.
    auto_started_by_game: bool,
    /// PID of the game that triggered (or would have triggered) auto-start.
    auto_game_pid: Option<u32>,
    /// If the user manually turned OFF an auto-started Replay during a game session,
    /// suppress auto-restart until that game process exits.
    manual_suppressed_pid: Option<u32>,
    /// True if auto-start was blocked/paused by DC `PauseAndRelease` while this game is active,
    /// so plugging AC back in while the game is still running resumes Replay automatically.
    dc_blocked_game_pid: Option<u32>,
}

static GAME_REPLAY_STATE: Mutex<GameReplayState> = Mutex::new(GameReplayState {
    auto_started_by_game: false,
    auto_game_pid: None,
    manual_suppressed_pid: None,
    dc_blocked_game_pid: None,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GameReplayAction {
    None,
    AutoStart { show_dc_remind: bool },
    AutoStop,
}

impl GameReplayState {
    fn on_manual_toggle(&mut self, now_active: bool) {
        if !now_active {
            if self.auto_started_by_game {
                self.manual_suppressed_pid = self.auto_game_pid;
            }
            self.auto_started_by_game = false;
            self.auto_game_pid = None;
            self.dc_blocked_game_pid = None;
        } else {
            self.manual_suppressed_pid = None;
            self.auto_started_by_game = false;
            self.auto_game_pid = None;
            self.dc_blocked_game_pid = None;
        }
    }

    fn on_dc_pause(&mut self) {
        if self.auto_started_by_game {
            self.dc_blocked_game_pid = self.auto_game_pid;
            self.auto_started_by_game = false;
        }
    }

    fn evaluate_tick(
        &mut self,
        auto_enabled: bool,
        foreground_game_pid: Option<u32>,
        is_alive: impl Fn(u32) -> bool,
        replay_currently_active: bool,
        effective_ac: bool,
        dc_policy: ReplayBatteryPolicy,
    ) -> GameReplayAction {
        // Clear manual suppression once the suppressed game exits.
        if let Some(sup_pid) = self.manual_suppressed_pid
            && foreground_game_pid != Some(sup_pid)
            && !is_alive(sup_pid)
        {
            self.manual_suppressed_pid = None;
        }
        // Clear DC-blocked latch once that game exits.
        if let Some(blk_pid) = self.dc_blocked_game_pid
            && foreground_game_pid != Some(blk_pid)
            && !is_alive(blk_pid)
        {
            self.dc_blocked_game_pid = None;
            if self.auto_game_pid == Some(blk_pid) {
                self.auto_game_pid = None;
            }
        }

        if !auto_enabled {
            self.dc_blocked_game_pid = None;
            if self.auto_started_by_game {
                self.auto_started_by_game = false;
                self.auto_game_pid = None;
                return if replay_currently_active {
                    GameReplayAction::AutoStop
                } else {
                    GameReplayAction::None
                };
            }
            self.auto_game_pid = None;
            return GameReplayAction::None;
        }

        // If we auto-started Replay for a game and that game process has exited, stop cleanly.
        if self.auto_started_by_game {
            let auto_alive = self.auto_game_pid.is_some_and(&is_alive);
            if !auto_alive {
                self.auto_started_by_game = false;
                self.auto_game_pid = None;
                return if replay_currently_active {
                    GameReplayAction::AutoStop
                } else {
                    GameReplayAction::None
                };
            }
            return GameReplayAction::None;
        }

        // Candidate game: either current foreground game or a game that was DC-paused and is still alive.
        let candidate_pid =
            foreground_game_pid.or_else(|| self.dc_blocked_game_pid.filter(|&pid| is_alive(pid)));
        let Some(pid) = candidate_pid else {
            return GameReplayAction::None;
        };

        // Respect manual user OFF override for this game session.
        if self.manual_suppressed_pid == Some(pid) {
            return GameReplayAction::None;
        }
        // If user already started Replay manually beforehand, never hijack ownership.
        if replay_currently_active {
            return GameReplayAction::None;
        }
        // Strict Power Policy Priority: PauseAndRelease on DC blocks auto-start completely.
        if !effective_ac && dc_policy == ReplayBatteryPolicy::PauseAndRelease {
            self.dc_blocked_game_pid = Some(pid);
            self.auto_game_pid = Some(pid);
            return GameReplayAction::None;
        }

        self.dc_blocked_game_pid = None;
        self.auto_started_by_game = true;
        self.auto_game_pid = Some(pid);
        GameReplayAction::AutoStart {
            show_dc_remind: !effective_ac && dc_policy == ReplayBatteryPolicy::KeepAndRemind,
        }
    }
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok();
        let _ = CloseHandle(h);
        ok && code == STILL_ACTIVE.0 as u32
    }
}

#[cfg(not(windows))]
fn is_pid_alive(_pid: u32) -> bool {
    false
}

pub fn is_replay_active() -> bool {
    REPLAY_ACTIVE.load(Ordering::Acquire)
}

pub fn is_saving_replay() -> bool {
    REPLAY_SAVING.load(Ordering::Acquire)
}

pub fn is_recording() -> bool {
    RECORD_ACTIVE.load(Ordering::Acquire)
}

pub fn is_record_paused() -> bool {
    RECORD_ACTIVE.load(Ordering::Acquire) && RECORD_PAUSED.load(Ordering::Acquire)
}

pub fn is_saving_record() -> bool {
    RECORD_SAVING.load(Ordering::Acquire)
}

/// Remaining seconds (`3`, `2`, `1`) during the pre-recording countdown, or `0` when idle.
pub fn record_countdown_remaining() -> u8 {
    RECORD_COUNTDOWN_SECS.load(Ordering::Acquire)
}

/// Returns `(elapsed_secs, bytes_written)` while continuous manual recording is active.
pub fn record_progress() -> Option<(u64, u64)> {
    if !is_recording() {
        return None;
    }
    let st = STATE.get()?;
    let (ms, bytes) = st.replay.lock().ok()?.record_progress();
    Some((ms / 1000, bytes))
}

/// Live Recording & Instant Replay status snapshot exposed to read-only Alcor MCP.
pub fn mcp_recording_status(app: &Host) -> serde_json::Value {
    let rep = app.settings().get().alcor.replay;
    let (rec_secs, rec_bytes) = record_progress().unwrap_or((0, 0));
    let encoder = match probe_replay_admission_cached(false) {
        AdmissionResult::Supported {
            target,
            backend_label,
            ..
        } => serde_json::json!({
            "supported": true,
            "adapter": target.adapter_name,
            "backend": backend_label,
        }),
        AdmissionResult::Unsupported {
            adapter_name,
            reason,
        } => serde_json::json!({
            "supported": false,
            "adapter": adapter_name,
            "reason": reason,
        }),
    };
    serde_json::json!({
        "recording": {
            "active": is_recording(),
            "paused": is_record_paused(),
            "saving": is_saving_record(),
            "countdownEnabled": rep.record_countdown,
            "countdownRemaining": match record_countdown_remaining() {
                0 => None,
                n => Some(n),
            },
            "elapsedSeconds": if is_recording() { Some(rec_secs) } else { None },
            "bytesWritten": if is_recording() { Some(rec_bytes) } else { None },
            "indicatorVisible": rep.record_indicator,
        },
        "instantReplay": {
            "active": is_replay_active(),
            "saving": is_saving_replay(),
            "durationSeconds": rep.duration_secs,
            "autoWithGame": rep.auto_with_game,
            "bufferMode": rep.buffer_mode,
        },
        "capture": {
            "resolution": rep.resolution,
            "fps": rep.fps,
            "bitrateMbps": rep.bitrate_mbps,
            "hdrMode": rep.hdr_mode,
            "systemAudio": rep.capture_system_audio,
            "microphone": rep.capture_mic,
            "cursor": rep.capture_cursor,
            "targetMonitor": rep.target_monitor,
        },
        "encoder": encoder,
    })
}

/// Live capture parameters whose change requires restarting an active Instant Replay session.
#[derive(Clone, PartialEq, Eq)]
struct ReplayLiveParams {
    temp_dir: String,
    duration_secs: u32,
    resolution: String,
    fps: u32,
    bitrate_mbps: u32,
    hdr_mode: String,
    capture_system_audio: bool,
    system_audio_device_id: String,
    capture_mic: bool,
    mic_device_id: String,
    dual_audio_tracks: bool,
    capture_cursor: bool,
    buffer_mode: String,
    memory_budget_mb: u32,
    disk_segment_secs: u8,
    target_monitor: String,
}

impl ReplayLiveParams {
    fn from_settings(s: &alcor_app::settings::AlcorReplaySettings) -> Self {
        Self {
            temp_dir: s.temp_dir.clone(),
            duration_secs: s.duration_secs,
            resolution: s.resolution.clone(),
            fps: s.fps,
            bitrate_mbps: s.bitrate_mbps,
            hdr_mode: s.hdr_mode.clone(),
            capture_system_audio: s.capture_system_audio,
            system_audio_device_id: s.system_audio_device_id.clone(),
            capture_mic: s.capture_mic,
            mic_device_id: s.mic_device_id.clone(),
            dual_audio_tracks: s.dual_audio_tracks,
            capture_cursor: s.capture_cursor,
            buffer_mode: s.buffer_mode.clone(),
            memory_budget_mb: s.memory_budget_mb,
            disk_segment_secs: s.disk_segment_secs,
            target_monitor: s.target_monitor.clone(),
        }
    }
}

struct AlcorState {
    main_hwnd_raw: isize,
    power_notifies: Mutex<Vec<isize>>,
    smtc: Arc<SmtcController>,
    media_widget: Arc<MediaWidgetHandle>,
    popups: Arc<AlcorPopupsHandle>,
    lock_suppress_fs: Arc<AtomicBool>,
    lock_enabled: Arc<AtomicBool>,
    _lock_hook: Mutex<Option<LockKeysHook>>,
    replay: Mutex<ReplayController>,
    active_replay_params: Mutex<Option<ReplayLiveParams>>,
    cached_admission: Mutex<Option<AdmissionResult>>,
}

static STATE: OnceLock<AlcorState> = OnceLock::new();

/// Initializes Alcor's background media, lock-keys, status popups, power notifications,
/// global hotkeys, and Instant Replay controller. Called once on main window setup.
pub fn init(app: &Host, main_hwnd: HWND) {
    if std::env::args().any(|a| a == "--test") {
        return;
    }

    // Allow Explorer's TaskbarCreated broadcast even when Alcor runs elevated (UIPI).
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::ChangeWindowMessageFilterEx(
            main_hwnd,
            super::taskbar_created_message(),
            windows::Win32::UI::WindowsAndMessaging::MSGFLT_ALLOW,
            None,
        );
    }

    // Register WTS session lock/unlock/RDP and WM_POWERBROADCAST notifications
    super::session_power::register(main_hwnd);
    let mut power_notifies = Vec::with_capacity(3);
    unsafe {
        for guid in [
            &GUID_CONSOLE_DISPLAY_STATE,
            &GUID_LIDSWITCH_STATE_CHANGE,
            &GUID_ACDC_POWER_SOURCE,
        ] {
            if let Ok(h) = RegisterPowerSettingNotification(
                windows::Win32::Foundation::HANDLE(main_hwnd.0),
                guid,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            ) && h.0 != 0
            {
                power_notifies.push(h.0);
            }
        }
    }
    let _ = alcor_core::qos::refresh_ac_power_status();
    super::alcor_audio_ctrl::cleanup_stale_app_routes();
    crate::autostart::upgrade_legacy_run_if_needed(app);

    let settings = app.settings().get();
    let alcor = settings.alcor.clone();
    // Deferred Fault Trace startup check (detects previous abnormal reboot / hard freeze
    // and locks pre-crash evidence without slowing down cold start).
    {
        let ft_cfg = alcor.fault_trace.clone();
        let _ = std::thread::Builder::new()
            .name("alcor-fault-init".into())
            .spawn(move || {
                alcor_app::fault_trace::init_startup(&ft_cfg, None);
            });
    }
    alcor_core::game_detect::set_rules(&alcor.game_rules);
    apply_power_policy_atomics(&alcor);
    LAST_EFFECTIVE_AC.store(alcor_core::qos::is_on_ac_power(), Ordering::Release);
    super::taskbar::set_interaction_prefs(
        alcor.taskbar_disable_hover_panel,
        alcor.taskbar_disable_left_click,
        alcor.taskbar_disable_right_click,
    );
    let is_light_tb = super::taskbar_light();
    let is_dark = super::dark(settings.theme);

    let popups = Arc::new(AlcorPopupsHandle::spawn(
        alcor.lock_keys.duration_ms,
        alcor.lock_keys.position,
        alcor.lock_keys.acrylic_enabled,
        is_dark,
    ));

    // Shared slot for widget handle so SMTC callback can notify it immediately
    let widget_slot: Arc<Mutex<Option<Arc<MediaWidgetHandle>>>> = Arc::new(Mutex::new(None));
    let widget_slot_cb = widget_slot.clone();

    let smtc = Arc::new(SmtcController::start(
        alcor.media.enabled,
        alcor.media.blocked_apps.clone(),
        move || {
            if let Some(ref w) = *widget_slot_cb.lock().unwrap_or_else(|e| e.into_inner()) {
                w.notify_media_changed();
            }
        },
    ));

    let app_open = app.clone();
    let app_panel = app.clone();
    let media_widget = Arc::new(MediaWidgetHandle::spawn(
        smtc.clone(),
        alcor.media.clone(),
        is_light_tb,
        Arc::new(move || {
            super::show_main(&app_open);
        }),
        Arc::new(move |anchor| {
            app_panel.emit(crate::native_runtime::HostEvent::AlcorMediaPanel(anchor));
        }),
    ));
    *widget_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(media_widget.clone());

    // Lock Keys + fullscreen-safe global hotkeys low-level hook is lazily installed by
    // `sync_hotkeys_on_main_thread` ONLY when Lock Keys popups or at least one hotkey is active.
    let lock_suppress_fs = Arc::new(AtomicBool::new(alcor.lock_keys.suppress_in_fullscreen));
    let lock_enabled = Arc::new(AtomicBool::new(alcor.lock_keys.enabled));
    let main_hwnd_raw = main_hwnd.0 as isize;

    // Hardware Instant Replay controller with cold-start orphan segment sweep
    let tmp_dir = resolve_replay_tmp_dir(&alcor.replay.temp_dir);
    let popups_replay = popups.clone();
    let app_replay = app.clone();
    let replay = ReplayController::new(tmp_dir, move |notice| {
        let maybe_show_replay_toast =
            |rep_cfg: &crate::settings::AlcorReplaySettings,
             channel: &'static str,
             text: String,
             tone: StatusTone,
             duration_ms: u32,
             on_click: Option<std::sync::Arc<dyn Fn() + Send + Sync>>| {
                if rep_cfg.suppress_in_fullscreen && alcor_core::qos::is_fullscreen_active() {
                    // If a sticky "Saving..." toast was shown before entering fullscreen, dismiss
                    // only that channel so unrelated visible toasts are preserved.
                    if duration_ms > 0 && matches!(channel, "replay_save" | "record_save") {
                        popups_replay.dismiss_channel(channel);
                    }
                    return;
                }
                popups_replay.show_channel_status_ex(
                    channel,
                    text,
                    tone,
                    duration_ms,
                    rep_cfg.toast_position,
                    on_click,
                    rep_cfg.toast_click_mode == ToastClickMode::Always,
                );
            };
        match notice {
            ReplayNotice::Started { silent, .. } => {
                REPLAY_ACTIVE.store(true, Ordering::Release);
                // Do not pollute settings.json with `enabled = true` when Replay was auto-started
                // temporarily by a game session; otherwise rebooting mid-game would auto-start on desktop.
                let is_game_auto = GAME_REPLAY_STATE
                    .lock()
                    .is_ok_and(|g| g.auto_started_by_game);
                if !is_game_auto {
                    persist_replay_enabled(&app_replay, true);
                }
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                if !silent {
                    let rep_cfg = app_replay.settings().get().alcor.replay;
                    maybe_show_replay_toast(
                        &rep_cfg,
                        "replay_state",
                        alcor_core::tr!("alcor.status.replayOn"),
                        StatusTone::Success,
                        rep_cfg.toast_duration_ms,
                        None,
                    );
                }
            }
            ReplayNotice::Stopped => {
                REPLAY_ACTIVE.store(false, Ordering::Release);
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                maybe_show_replay_toast(
                    &rep_cfg,
                    "replay_state",
                    alcor_core::tr!("alcor.status.replayOff"),
                    StatusTone::Error,
                    rep_cfg.toast_duration_ms,
                    None,
                );
            }
            ReplayNotice::SavingReplay => {
                REPLAY_SAVING.store(true, Ordering::Release);
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                maybe_show_replay_toast(
                    &rep_cfg,
                    "replay_save",
                    alcor_core::tr!("alcor.status.replaySaving"),
                    StatusTone::Info,
                    0, // Sticky until Saved / SaveError replaces it in place.
                    None,
                );
            }
            ReplayNotice::Saved(path) => {
                REPLAY_SAVING.store(false, Ordering::Release);
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Replay.mp4");
                let rep_cfg = app_replay.settings().get().alcor.replay;
                let on_click = build_reveal_click_callback(&path, rep_cfg.toast_click_mode);
                maybe_show_replay_toast(
                    &rep_cfg,
                    "replay_save",
                    alcor_core::tr!("alcor.status.replaySaved", name = fname),
                    StatusTone::Success,
                    rep_cfg.toast_duration_ms,
                    on_click,
                );
            }
            ReplayNotice::SaveError(code) => {
                // Export failed while capture session stays running: do NOT mark REPLAY_ACTIVE false!
                REPLAY_SAVING.store(false, Ordering::Release);
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                let reason = localize_media_reason(&code);
                maybe_show_replay_toast(
                    &rep_cfg,
                    "replay_save",
                    alcor_core::tr!("alcor.status.replaySaveFailed", reason = reason),
                    StatusTone::Error,
                    rep_cfg.toast_duration_ms,
                    None,
                );
            }
            ReplayNotice::Error(code) => {
                alcor_core::diagnostics::warn("instant replay", &code);
                REPLAY_ACTIVE.store(false, Ordering::Release);
                REPLAY_SAVING.store(false, Ordering::Release);
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                let reason = localize_media_reason(&code);
                maybe_show_replay_toast(
                    &rep_cfg,
                    "replay_state",
                    alcor_core::tr!("alcor.status.replayFailed", reason = reason),
                    StatusTone::Error,
                    rep_cfg.toast_duration_ms,
                    None,
                );
            }
            ReplayNotice::RecordStarted => {
                RECORD_ACTIVE.store(true, Ordering::Release);
                RECORD_PAUSED.store(false, Ordering::Release);
                RECORD_SAVING.store(false, Ordering::Release);
                notify_record_tick();
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let suppress_toast = SUPPRESS_RECORD_STARTED_TOAST.swap(false, Ordering::AcqRel);
                if !suppress_toast {
                    let rep_cfg = app_replay.settings().get().alcor.replay;
                    maybe_show_replay_toast(
                        &rep_cfg,
                        "record_state",
                        alcor_core::tr!("alcor.status.recordStarted"),
                        StatusTone::Success,
                        rep_cfg.toast_duration_ms,
                        None,
                    );
                }
            }
            ReplayNotice::RecordPaused => {
                RECORD_PAUSED.store(true, Ordering::Release);
                notify_record_tick();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                maybe_show_replay_toast(
                    &rep_cfg,
                    "record_state",
                    alcor_core::tr!("alcor.status.recordPaused"),
                    StatusTone::Warn,
                    rep_cfg.toast_duration_ms,
                    None,
                );
            }
            ReplayNotice::RecordResumed => {
                RECORD_PAUSED.store(false, Ordering::Release);
                notify_record_tick();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                maybe_show_replay_toast(
                    &rep_cfg,
                    "record_state",
                    alcor_core::tr!("alcor.status.recordResumed"),
                    StatusTone::Success,
                    rep_cfg.toast_duration_ms,
                    None,
                );
            }
            ReplayNotice::RecordSaving => {
                RECORD_ACTIVE.store(false, Ordering::Release);
                RECORD_PAUSED.store(false, Ordering::Release);
                RECORD_SAVING.store(true, Ordering::Release);
                notify_record_tick();
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                maybe_show_replay_toast(
                    &rep_cfg,
                    "record_save",
                    alcor_core::tr!("alcor.status.recordSaving"),
                    StatusTone::Info,
                    0, // Sticky until RecordSaved / RecordError replaces it in place.
                    None,
                );
            }
            ReplayNotice::RecordSaved { path, reason } => {
                RECORD_ACTIVE.store(false, Ordering::Release);
                RECORD_PAUSED.store(false, Ordering::Release);
                RECORD_SAVING.store(false, Ordering::Release);
                notify_record_tick();
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Record.mp4");
                let rep_cfg = app_replay.settings().get().alcor.replay;
                let on_click = build_reveal_click_callback(&path, rep_cfg.toast_click_mode);
                let (text, tone, dur) = match reason {
                    RecordStopReason::Manual => (
                        alcor_core::tr!("alcor.status.recordSaved", name = fname),
                        StatusTone::Success,
                        rep_cfg.toast_duration_ms,
                    ),
                    RecordStopReason::DisplayModeChanged => (
                        alcor_core::tr!("alcor.status.recordSavedModeChanged", name = fname),
                        StatusTone::Warn,
                        rep_cfg.toast_duration_ms,
                    ),
                    RecordStopReason::DisplaySwitched => (
                        alcor_core::tr!("alcor.status.recordSavedDisplaySwitched", name = fname),
                        StatusTone::Warn,
                        rep_cfg.toast_duration_ms,
                    ),
                    RecordStopReason::DiskLow => (
                        alcor_core::tr!("alcor.status.recordSavedDiskLow", name = fname),
                        StatusTone::Warn,
                        rep_cfg.toast_duration_ms,
                    ),
                };
                maybe_show_replay_toast(&rep_cfg, "record_save", text, tone, dur, on_click);
            }
            ReplayNotice::RecordError(code) => {
                alcor_core::diagnostics::warn("screen recording", &code);
                SUPPRESS_RECORD_STARTED_TOAST.store(false, Ordering::Release);
                RECORD_ACTIVE.store(false, Ordering::Release);
                RECORD_PAUSED.store(false, Ordering::Release);
                RECORD_SAVING.store(false, Ordering::Release);
                notify_record_tick();
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                let reason = localize_media_reason(&code);
                maybe_show_replay_toast(
                    &rep_cfg,
                    "record_save",
                    alcor_core::tr!("alcor.status.recordFailed", reason = reason),
                    StatusTone::Error,
                    rep_cfg.toast_duration_ms,
                    None,
                );
            }
            ReplayNotice::DcSuppressedToday(date_str) => {
                let unsaved = app_replay.settings().change(move |s| {
                    s.alcor.replay.dc_toast_suppressed_date = Some(date_str.clone());
                });
                let _ = app_replay.settings().save(&unsaved);
            }
        }
    });

    let _ = STATE.set(AlcorState {
        main_hwnd_raw,
        power_notifies: Mutex::new(power_notifies),
        smtc,
        media_widget,
        popups,
        lock_suppress_fs,
        lock_enabled,
        _lock_hook: Mutex::new(None),
        replay: Mutex::new(replay),
        active_replay_params: Mutex::new(None),
        cached_admission: Mutex::new(None),
    });

    if let Ok(mut lp) = LAST_PRIMARY_DEVICE.lock() {
        *lp = current_primary_device_name();
    }

    sync_hotkeys_on_main_thread(main_hwnd, app, false);
    super::apply_tray_status_dot(alcor.tray_status_dot);
    LAST_GAME_FEATURES_ENABLED.store(alcor.game_features_enabled, Ordering::Release);
    sync_monitor_hardware_mask_from_settings(&app.settings().get(), &app.app().sampler);
    super::alcor_telemetry::set_enabled(alcor.telemetry_shm_enabled);
    let display_on = alcor_core::qos::is_display_on();
    alcor_rtss::sync_lifecycle(
        &effective_rtss_for_game_gate(&alcor),
        display_on,
        LID_CLOSED.load(Ordering::Acquire) && !display_on,
    );
    spawn_game_automation_worker(app);
    spawn_record_indicator_worker(app);

    // If Instant Replay was enabled before shutdown/restart, automatically restore it
    // once the desktop shell (DWM/DXGI + WASAPI) is ready (unless DC PauseAndRelease applies).
    if alcor.replay.enabled {
        let paused_by_dc = !alcor_core::qos::is_on_ac_power()
            && alcor.power.replay_battery_policy == ReplayBatteryPolicy::PauseAndRelease;
        if paused_by_dc {
            REPLAY_SUSPENDED_BY_DC_POLICY.store(true, Ordering::Release);
        } else {
            schedule_boot_replay_restore(app);
        }
    }
}

fn apply_power_policy_atomics(alcor: &AlcorSettings) {
    alcor_core::qos::set_power_policy_mode(alcor.power.mode.as_qos_u8());
    alcor_core::qos::set_dc_policy_flags(
        alcor.power.dc_hardware_power_save,
        alcor.power.dc_sleep_fps_monitor,
        alcor.power.dc_balanced_animations,
    );
    let mut bg = 0u8;
    if alcor.fault_trace.enabled {
        bg |= alcor_core::qos::BG_FAULT_TRACE;
    }
    if alcor.stutter_trace.enabled {
        bg |= alcor_core::qos::BG_STUTTER_TRACE;
    }
    if alcor.telemetry_shm_enabled {
        bg |= alcor_core::qos::BG_TELEMETRY_SHM;
    }
    if alcor.power.drain_alert_enabled {
        bg |= alcor_core::qos::BG_DRAIN_ALERT;
    }
    let hwa = &alcor.hardware_alert;
    if hwa.cpu_temp_enabled || hwa.gpu_temp_enabled || hwa.ram_enabled {
        bg |= alcor_core::qos::BG_HW_ALERT;
    }
    alcor_core::qos::set_background_telemetry_flags(bg);
}

/// Computes and applies the minimal hardware subsystem bitmask and taskbar-active
/// flag from `Settings` on cold boot / `--hidden` autostart (before GPUI edits
/// any monitor settings), so the sampler's 600 s tray deep-sleep gate works
/// immediately when no monitors or background telemetry are active.
pub fn sync_monitor_hardware_mask_from_settings(
    settings: &alcor_app::settings::Settings,
    sampler: &alcor_app::sampler::Sampler,
) {
    use alcor_app::settings::{
        DeskModuleKind, Metric, MinimalLayoutForm, Reading, ResolvedDeskPreset,
    };
    use alcor_core::qos::{
        BG_DRAIN_ALERT, BG_FAULT_TRACE, BG_HW_ALERT, BG_STUTTER_TRACE, BG_TELEMETRY_SHM, HW_ALL,
        HW_BATTERIES, HW_CPU_COUNTERS, HW_DISKS, HW_GPUS, HW_KERNEL_SENSORS, HW_NICS, HW_NPUS,
    };

    fn metric_hw_mask(metric: Metric) -> u8 {
        use alcor_core::qos::{
            HW_BATTERIES, HW_CPU_COUNTERS, HW_DISKS, HW_GPUS, HW_KERNEL_SENSORS, HW_NICS, HW_NPUS,
        };
        match metric {
            Metric::Cpu
            | Metric::Memory
            | Metric::MemoryUsed
            | Metric::Uptime
            | Metric::Clock
            | Metric::Frametime => 0,
            Metric::CpuTemperature | Metric::MemoryTemperature | Metric::BoardFan => {
                HW_KERNEL_SENSORS
            }
            Metric::CpuClock | Metric::CpuPower => HW_CPU_COUNTERS | HW_KERNEL_SENSORS,
            Metric::Gpu | Metric::GpuMemory => HW_GPUS,
            Metric::Npu => HW_NPUS,
            Metric::GpuTemperature
            | Metric::GpuHotspot
            | Metric::GpuMemoryTemperature
            | Metric::GpuClock
            | Metric::GpuPower
            | Metric::GpuFan => HW_GPUS | HW_KERNEL_SENSORS,
            Metric::Disk | Metric::DiskActive | Metric::DiskTemperature => HW_DISKS,
            Metric::Network => HW_NICS,
            Metric::Battery | Metric::BatteryPower | Metric::BatteryRemaining => HW_BATTERIES,
        }
    }
    fn metric_key_hw_mask(raw: &str) -> u8 {
        if raw.to_ascii_lowercase().starts_with("fps") {
            return 0;
        }
        let stripped = raw
            .strip_suffix(":read")
            .or_else(|| raw.strip_suffix(":write"))
            .or_else(|| raw.strip_suffix(":rx"))
            .or_else(|| raw.strip_suffix(":tx"))
            .unwrap_or(raw);
        let base = stripped
            .split_once(':')
            .map(|(head, _)| head)
            .unwrap_or(stripped);
        Reading::parse(base)
            .or_else(|| Reading::parse(stripped))
            .map(|r| metric_hw_mask(r.metric))
            .unwrap_or(0)
    }

    let mut mask = 0u8;
    let desk = &settings.desktop_monitor;
    let tb = &settings.taskbar_monitor;
    let alcor = &settings.alcor;
    let tb_active = tb.enabled && !tb.metrics.is_empty();
    let desk_active = desk.enabled || is_game_auto_open_desk_active() || is_hold_peek_active();

    if desk_active {
        let resolved_ov =
            runtime_desk_preset_override().and_then(|id| alcor.resolve_desk_preset_ref(&id));
        let (eff_minimal, std_ov, min_ov) = match resolved_ov {
            Some(ResolvedDeskPreset::Standard(p)) => (false, Some(p), None),
            Some(ResolvedDeskPreset::Minimal(p)) => (true, None, Some(p)),
            None => (alcor.desktop_minimal_mode, None, None),
        };
        let eff_min_form = min_ov.map(|p| p.form).unwrap_or(alcor.desktop_minimal_form);
        if eff_minimal && eff_min_form == MinimalLayoutForm::Strip {
            let eff_strip = min_ov
                .map(|p| p.strip_groups.as_slice())
                .unwrap_or(alcor.desktop_minimal_strip_groups.as_slice());
            for grp in eff_strip {
                for m in &grp.metrics {
                    mask |= metric_key_hw_mask(m);
                }
            }
        } else {
            let mods = if eff_minimal {
                min_ov
                    .map(|p| p.modules.as_slice())
                    .unwrap_or(alcor.desktop_minimal_modules.as_slice())
            } else {
                std_ov
                    .map(|p| p.modules.as_slice())
                    .unwrap_or(alcor.desktop_modules.as_slice())
            };
            if mods.is_empty() {
                for r in &desk.metrics {
                    mask |= metric_hw_mask(r.metric);
                }
            } else {
                for m in mods {
                    match &m.kind {
                        DeskModuleKind::Group { cat, .. } => {
                            let c = cat.to_ascii_lowercase();
                            if c == "cpu" {
                                mask |= HW_CPU_COUNTERS | HW_KERNEL_SENSORS;
                            } else if c.starts_with("gpu") {
                                mask |= HW_GPUS | HW_KERNEL_SENSORS;
                            } else if c == "npu" {
                                mask |= HW_NPUS;
                            } else if c == "disk" {
                                mask |= HW_DISKS;
                            } else if c == "network" {
                                mask |= HW_NICS;
                            } else if c == "battery" {
                                mask |= HW_BATTERIES;
                            } else if c == "system" {
                                for r in &desk.metrics {
                                    if matches!(
                                        r.metric,
                                        Metric::Battery
                                            | Metric::BatteryPower
                                            | Metric::BatteryRemaining
                                    ) {
                                        mask |= HW_BATTERIES;
                                    }
                                }
                            }
                        }
                        DeskModuleKind::Curve { metric, .. }
                        | DeskModuleKind::Kpi { metric, .. } => {
                            mask |= metric_key_hw_mask(metric);
                        }
                    }
                }
            }
        }
    }
    if tb_active {
        for r in &tb.metrics {
            mask |= metric_hw_mask(r.metric);
        }
    }
    if matches!(
        settings.tray_icon,
        alcor_app::settings::TrayIcon::Load
            | alcor_app::settings::TrayIcon::Share
            | alcor_app::settings::TrayIcon::Number
            | alcor_app::settings::TrayIcon::Runner
    ) {
        mask |= metric_hw_mask(settings.tray_metric.metric());
    }
    alcor_core::qos::set_taskbar_monitor_active(tb_active);

    let mut bg_flags = 0u8;
    if alcor.fault_trace.enabled {
        bg_flags |= BG_FAULT_TRACE;
        mask |= HW_CPU_COUNTERS | HW_KERNEL_SENSORS | HW_GPUS | HW_DISKS | HW_NICS;
    }
    if alcor.stutter_trace.enabled {
        bg_flags |= BG_STUTTER_TRACE;
    }
    if alcor.telemetry_shm_enabled {
        bg_flags |= BG_TELEMETRY_SHM;
        mask = HW_ALL;
    }
    if alcor.power.drain_alert_enabled {
        bg_flags |= BG_DRAIN_ALERT;
    }
    let hwa = &alcor.hardware_alert;
    if hwa.cpu_temp_enabled || hwa.gpu_temp_enabled || hwa.ram_enabled {
        bg_flags |= BG_HW_ALERT;
        if hwa.cpu_temp_enabled {
            mask |= HW_KERNEL_SENSORS;
        }
        if hwa.gpu_temp_enabled {
            mask |= HW_GPUS | HW_KERNEL_SENSORS;
        }
    }

    let prev_bg = alcor_core::qos::background_telemetry_flags();
    let prev_mask = alcor_core::qos::monitor_hardware_mask();
    alcor_core::qos::set_background_telemetry_flags(bg_flags);
    alcor_core::qos::set_monitor_hardware_mask(mask);
    if (prev_bg == 0 && bg_flags != 0) || (prev_mask == 0 && mask != 0) {
        sampler.send(crate::sampler::Control::Refresh);
    }
}

fn build_reveal_click_callback(
    path: &std::path::Path,
    mode: ToastClickMode,
) -> Option<Arc<dyn Fn() + Send + Sync>> {
    let allow = match mode {
        ToastClickMode::Off => false,
        ToastClickMode::DesktopOnly => !alcor_core::qos::is_fullscreen_active(),
        ToastClickMode::Always => true,
    };
    if !allow {
        return None;
    }
    let path_str = path.to_string_lossy().into_owned();
    Some(Arc::new(move || {
        let _ = alcor_app::reveal::reveal(&path_str);
    }))
}

fn persist_replay_enabled(app: &Host, enabled: bool) {
    if app.settings().get().alcor.replay.enabled == enabled {
        return;
    }
    let unsaved = app.settings().change(move |s| {
        s.alcor.replay.enabled = enabled;
    });
    let _ = app.settings().save(&unsaved);
}

fn schedule_boot_replay_restore(app: &Host) {
    let app_boot = app.clone();
    std::thread::Builder::new()
        .name("alcor-replay-boot".into())
        .spawn(move || {
            alcor_core::qos::apply_background_eco_qos();
            // Wait up to 15s for Explorer / DWM desktop to come online on Priority-1 logon startup.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while std::time::Instant::now() < deadline {
                if SHUTTING_DOWN.load(Ordering::Acquire) {
                    return;
                }
                let tray = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::FindWindowW(
                        windows::core::w!("Shell_TrayWnd"),
                        windows::core::PCWSTR::null(),
                    )
                    .unwrap_or_default()
                };
                if !tray.0.is_null() {
                    let mut rect = windows::Win32::Foundation::RECT::default();
                    if unsafe {
                        windows::Win32::UI::WindowsAndMessaging::GetWindowRect(tray, &mut rect)
                    }
                    .is_ok()
                        && (rect.right - rect.left) >= 200
                        && (rect.bottom - rect.top) >= 24
                    {
                        break;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            // Brief settle for DWM swapchain & WASAPI endpoints after desktop appears.
            std::thread::sleep(std::time::Duration::from_millis(800));

            if matches!(
                probe_replay_admission_cached(false),
                AdmissionResult::Unsupported { .. }
            ) {
                persist_replay_enabled(&app_boot, false);
                return;
            }

            for attempt in 0..2u8 {
                if SHUTTING_DOWN.load(Ordering::Acquire)
                    || !app_boot.settings().get().alcor.replay.enabled
                    || is_replay_active()
                {
                    return;
                }
                if !alcor_core::qos::is_display_on() {
                    REPLAY_SUSPENDED_BY_POWER.store(true, Ordering::Release);
                    return;
                }
                if !alcor_core::qos::is_on_ac_power()
                    && app_boot.settings().get().alcor.power.replay_battery_policy
                        == ReplayBatteryPolicy::PauseAndRelease
                {
                    REPLAY_SUSPENDED_BY_DC_POLICY.store(true, Ordering::Release);
                    return;
                }
                let Some(st) = STATE.get() else { return };
                let live_params =
                    ReplayLiveParams::from_settings(&app_boot.settings().get().alcor.replay);
                let cfg = ReplayConfig::from(&app_boot.settings().get().alcor.replay);
                let started = if let Ok(mut rep) = st.replay.lock() {
                    if !rep.is_active() {
                        rep.start(cfg);
                        if let Ok(mut p) = st.active_replay_params.lock() {
                            *p = Some(live_params);
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                if started {
                    REPLAY_ACTIVE.store(true, Ordering::Release);
                    super::sync_tray_badge();
                    app_boot.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                    log::info!(
                        "Instant Replay auto-restored at startup (attempt {})",
                        attempt + 1
                    );
                }
                // Wait briefly to confirm initialization succeeded (did not fail early DXGI init).
                std::thread::sleep(std::time::Duration::from_millis(2200));
                if is_replay_active() || !app_boot.settings().get().alcor.replay.enabled {
                    return;
                }
            }
        })
        .ok();
}

pub fn shutdown() {
    SHUTTING_DOWN.store(true, Ordering::Release);
    POWER_RESUME_GEN.fetch_add(1, Ordering::AcqRel);
    ACDC_DEBOUNCE_GEN.fetch_add(1, Ordering::AcqRel);
    DISPLAY_CHANGE_GEN.fetch_add(1, Ordering::AcqRel);
    GAME_AUTO_STOP.store(true, Ordering::Release);
    RECORD_TICK_STOP.store(true, Ordering::Release);
    cancel_record_countdown(None);
    notify_game_auto();
    notify_record_tick();
    clear_runtime_desk_preset_override();
    restore_saved_power_plan();
    super::alcor_audio_ctrl::reset_all_tracked_app_routes();
    alcor_app::stutter_trace::stop_deep_trace();
    if let Some(host) = super::RUNTIME.host.get() {
        let ft_cfg = host.settings().get().alcor.fault_trace;
        alcor_app::fault_trace::mark_clean_shutdown(&ft_cfg);
    }
    super::alcor_telemetry::shutdown();
    alcor_rtss::shutdown();
    if let Some(st) = STATE.get() {
        if st.main_hwnd_raw != 0 {
            let main_hwnd = HWND(st.main_hwnd_raw as *mut _);
            unsafe {
                for id in ALL_HOTKEY_IDS {
                    let _ = UnregisterHotKey(Some(main_hwnd), id);
                }
            }
        }
        if let Ok(mut notifies) = st.power_notifies.lock() {
            for raw in notifies.drain(..) {
                if raw != 0 {
                    unsafe {
                        let _ = UnregisterPowerSettingNotification(HPOWERNOTIFY(raw));
                    }
                }
            }
        }
        if let Ok(mut rep) = st.replay.lock() {
            // Finalizes any open manual recording and silently stops Instant Replay
            // (preserving `alcor.replay.enabled` for next boot).
            rep.shutdown_all();
        }
        REPLAY_ACTIVE.store(false, Ordering::Release);
        RECORD_ACTIVE.store(false, Ordering::Release);
        RECORD_PAUSED.store(false, Ordering::Release);
        st.media_widget.close();
        st.popups.close();
        if let Ok(mut hook) = st._lock_hook.lock() {
            *hook = None;
        }
    }
}

fn effective_rtss_for_game_gate(alcor: &AlcorSettings) -> alcor_app::settings::AlcorRtssSettings {
    let mut cfg = alcor.rtss.clone();
    if !alcor.game_features_enabled {
        cfg.enabled = false;
    }
    cfg
}

static LAST_GAME_FEATURES_ENABLED: AtomicBool = AtomicBool::new(false);

/// Applies updated `AlcorSettings` to live widgets, power policies, RTSS, and global hotkeys.
pub fn apply_settings(app: &Host, alcor: &AlcorSettings) {
    super::apply_tray_status_dot(alcor.tray_status_dot);
    alcor_core::game_detect::set_rules(&alcor.game_rules);
    let prev_ac = LAST_EFFECTIVE_AC.load(Ordering::Acquire);
    apply_power_policy_atomics(alcor);
    let now_ac = alcor_core::qos::is_on_ac_power();
    LAST_EFFECTIVE_AC.store(now_ac, Ordering::Release);
    super::taskbar::set_interaction_prefs(
        alcor.taskbar_disable_hover_panel,
        alcor.taskbar_disable_left_click,
        alcor.taskbar_disable_right_click,
    );
    // Sync RTSS managed lifecycle and local telemetry shared memory immediately on settings changes.
    super::alcor_telemetry::set_enabled(alcor.telemetry_shm_enabled);
    let display_on = alcor_core::qos::is_display_on();
    alcor_rtss::sync_lifecycle(
        &effective_rtss_for_game_gate(alcor),
        display_on,
        LID_CLOSED.load(Ordering::Acquire) && !display_on,
    );
    let prev_game_features =
        LAST_GAME_FEATURES_ENABLED.swap(alcor.game_features_enabled, Ordering::AcqRel);
    if prev_game_features && !alcor.game_features_enabled {
        std::thread::spawn(|| {
            alcor_core::qos::apply_background_eco_qos();
            let _ = alcor_service::request_fps_control(false, None);
        });
    }
    // Apply immediate Replay DC policy changes (e.g. user switched AlwaysAc / AlwaysDc / PauseAndRelease).
    if prev_ac != now_ac {
        handle_effective_power_transition(app, now_ac);
    } else if !now_ac
        && alcor.power.replay_battery_policy == ReplayBatteryPolicy::PauseAndRelease
        && is_replay_active()
    {
        pause_replay_for_dc_policy(app);
    } else if (now_ac || alcor.power.replay_battery_policy != ReplayBatteryPolicy::PauseAndRelease)
        && REPLAY_SUSPENDED_BY_DC_POLICY.load(Ordering::Acquire)
    {
        try_resume_replay_after_dc_policy(app);
    }
    if let Some(st) = STATE.get() {
        let full_settings = app.settings().get();
        let is_light_tb = super::taskbar_light();
        let is_dark = super::dark(full_settings.theme);
        sync_monitor_hardware_mask_from_settings(&full_settings, &app.app().sampler);
        st.smtc.send(MediaCommand::SetEnabled(alcor.media.enabled));
        st.media_widget
            .update_config(alcor.media.clone(), is_light_tb);
        st.smtc.send(MediaCommand::UpdateBlockedApps(
            alcor.media.blocked_apps.clone(),
        ));
        st.lock_enabled
            .store(alcor.lock_keys.enabled, Ordering::Release);
        st.lock_suppress_fs
            .store(alcor.lock_keys.suppress_in_fullscreen, Ordering::Release);
        st.popups.update_prefs(
            alcor.lock_keys.duration_ms,
            alcor.lock_keys.position,
            alcor.lock_keys.acrylic_enabled,
            is_dark,
        );
        // Sync live lock-free audio DSP parameters immediately without restarting recording/replay.
        alcor_replay::audio::set_live_audio_params(
            alcor.replay.system_audio_volume_pct,
            alcor.replay.mic_gain_pct,
            alcor.replay.mic_noise_gate_enabled,
            alcor.replay.mic_noise_gate_pct,
            alcor.replay.mic_ducking_enabled
                && !(alcor.replay.dual_audio_tracks
                    && alcor.replay.capture_system_audio
                    && alcor.replay.capture_mic),
            alcor.replay.mic_ducking_target_pct,
        );
        // If Instant Replay is currently active (and Manual Recording is NOT active) and the user
        // changed a live capture parameter, seamlessly restart Replay so new settings take effect.
        let next_params = ReplayLiveParams::from_settings(&alcor.replay);
        let (should_restart, preserve_device) = if is_replay_active() && !is_recording() {
            st.active_replay_params
                .lock()
                .ok()
                .map(|cur| {
                    let changed = cur.as_ref() != Some(&next_params);
                    let same_target = cur
                        .as_ref()
                        .is_some_and(|p| p.target_monitor == next_params.target_monitor);
                    (changed, same_target)
                })
                .unwrap_or((false, true))
        } else {
            (false, true)
        };
        if should_restart {
            let cfg = ReplayConfig::from(&alcor.replay);
            if let Ok(mut rep) = st.replay.lock() {
                if rep.is_active() && !rep.is_recording() {
                    rep.restart_with_config(cfg, preserve_device);
                    if let Ok(mut cur) = st.active_replay_params.lock() {
                        *cur = Some(next_params);
                    }
                }
            }
        }
        notify_record_tick();
    }
    if let Some(hwnd) = app.get_window("main").and_then(|w| w.hwnd().ok()) {
        // Marshal RegisterHotKey onto main_hwnd's owning UI thread: Win32 rejects
        // RegisterHotKey from worker threads with ERROR_WINDOW_OF_OTHER_THREAD (1408).
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_SYNC_ALCOR_HOTKEYS, WPARAM(1), LPARAM(0));
        }
    }
    if !alcor.game_features_enabled || !alcor.desktop_auto_switch_preset {
        clear_runtime_desk_preset_override();
    }
    if !alcor.game_features_enabled || !alcor.desktop_auto_open_with_game {
        if let Ok(mut gd) = GAME_DESK_OPEN_STATE.lock() {
            gd.auto_opened_by_game = false;
            gd.auto_game_pid = None;
            gd.manual_suppressed_pid = None;
        }
        GAME_AUTO_OPEN_DESK_ACTIVE.store(false, Ordering::Release);
    }
    notify_game_auto();
}

pub fn sync_theme(app: &Host) {
    super::alcor_render::invalidate_system_accent_cache();
    let settings = app.settings().get();
    if let Some(st) = STATE.get() {
        st.media_widget
            .update_config(settings.alcor.media.clone(), super::taskbar_light());
        st.popups.update_prefs(
            settings.alcor.lock_keys.duration_ms,
            settings.alcor.lock_keys.position,
            settings.alcor.lock_keys.acrylic_enabled,
            super::dark(settings.theme),
        );
    }
}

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
            if let Ok(big) = LoadImageW(
                Some(module.into()),
                resource,
                IMAGE_ICON,
                big_w,
                big_h,
                flags,
            ) {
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

/// Forwarded from main_wndproc when Explorer finishes initializing or restarts (`TaskbarCreated`).
pub fn on_taskbar_created(app: &Host) {
    if let Some(hwnd) = app.get_window("main").and_then(|window| window.hwnd().ok()) {
        apply_window_icon(hwnd);
    }
    if let Some(st) = STATE.get() {
        let settings = app.settings().get();
        st.media_widget
            .update_config(settings.alcor.media.clone(), super::taskbar_light());
        st.media_widget.notify_taskbar_created();
    }
}

/// Forwarded from main_wndproc on `WM_DISPLAYCHANGE`.
///
/// When the Windows primary display genuinely changes (e.g. `DISPLAY1` -> `DISPLAY2`):
/// - Automatically turns off Desktop Monitor if currently enabled (avoiding stale overlay
///   placement or cross-GPU overhead on the old monitor).
/// - If Instant Replay is currently active, silently clears the old buffer and restarts
///   recording from scratch on the new primary display without showing a prompt popup.
/// - Same-display resolution/refresh/HDR changes leave Desktop Monitor untouched.
/// Immediately updates the live Taskbar Media Player widget geometry during slider drag previews.
pub fn preview_media_settings(cfg: alcor_app::settings::AlcorMediaSettings) {
    if let Some(st) = STATE.get() {
        st.media_widget.update_config(cfg, super::taskbar_light());
    }
}

pub fn on_display_change(app: &Host) {
    alcor_screenshot::invalidate_display_cache();
    super::alcor_render::invalidate_monitor_adapter_cache();
    if let Some(st) = STATE.get() {
        if let Ok(mut cached) = st.cached_admission.lock() {
            *cached = None;
        }
        st.media_widget.notify_display_change();
    }
    let generation = DISPLAY_CHANGE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let app_c = app.clone();
    std::thread::Builder::new()
        .name("alcor-display-check".into())
        .spawn(move || {
            // Debounce multi-message WM_DISPLAYCHANGE bursts while Windows settles topology.
            std::thread::sleep(std::time::Duration::from_millis(450));
            if SHUTTING_DOWN.load(Ordering::Acquire)
                || DISPLAY_CHANGE_GEN.load(Ordering::Acquire) != generation
            {
                return;
            }
            let Some(new_primary) = current_primary_device_name() else {
                return;
            };

            let switched_primary = {
                let mut lp = LAST_PRIMARY_DEVICE
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                match lp.as_deref() {
                    Some(prev) if prev.eq_ignore_ascii_case(&new_primary) => false,
                    Some(_) => {
                        *lp = Some(new_primary.clone());
                        true
                    }
                    None => {
                        *lp = Some(new_primary.clone());
                        false
                    }
                }
            };
            if !switched_primary {
                // Display mode / resolution / wake changes on the same primary monitor:
                // reset Desktop Monitor topmost cooldowns and re-check game automation.
                super::desk::reset_topmost_guard();
                super::desk::reassert_topmost_current();
                notify_game_auto();
                // Also handle Scheme 1 unplug of an explicitly selected fixed device even when
                // Windows' primary display itself did not change.
                let target_mon = app_c.settings().get().alcor.replay.target_monitor;
                if let Some(dev) = target_mon.strip_prefix("device:") {
                    let connected = alcor_screenshot::list_connected_displays()
                        .iter()
                        .any(|d| d.device_name.eq_ignore_ascii_case(dev));
                    if !connected {
                        if let Some(st) = STATE.get() {
                            if is_recording() {
                                if let Ok(mut rep) = st.replay.lock() {
                                    rep.stop_recording(RecordStopReason::DisplaySwitched);
                                }
                            }
                            if is_replay_active() {
                                switch_replay_to_primary_after_display_change(
                                    &app_c,
                                    st,
                                    &new_primary,
                                );
                            }
                        }
                    }
                }
                return;
            }

            // 1. Automatically turn off Desktop Monitor when the primary display changes.
            let was_persisted_on = app_c.settings().with(|s| s.desktop_monitor.enabled);
            let was_auto_open = GAME_AUTO_OPEN_DESK_ACTIVE.swap(false, Ordering::AcqRel);
            if was_persisted_on || was_auto_open {
                alcor_core::qos::set_gamebar_active(false);
                clear_runtime_desk_preset_override();
                if let Ok(mut gd) = GAME_DESK_OPEN_STATE.lock() {
                    gd.auto_opened_by_game = false;
                    gd.auto_game_pid = None;
                    gd.manual_suppressed_pid = None;
                }
                if was_persisted_on {
                    let unsaved = app_c.settings().change(|s| {
                        s.desktop_monitor.enabled = false;
                    });
                    let _ = app_c.settings().save(&unsaved);
                }
                notify_game_auto();
                app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
            }

            // 2. Scheme 1 for Recording & Replay:
            //    If the user selected a specific `device:` monitor that is still connected,
            //    neither Recording nor Replay is affected by a primary-display switch.
            let target_mon = app_c.settings().get().alcor.replay.target_monitor;
            if let Some(dev) = target_mon.strip_prefix("device:") {
                let still_connected = alcor_screenshot::list_connected_displays()
                    .iter()
                    .any(|d| d.device_name.eq_ignore_ascii_case(dev));
                if still_connected {
                    return;
                }
            }

            let Some(st) = STATE.get() else { return };
            // Conservative policy for Manual Recording: finalize & save immediately with amber toast.
            if is_recording() {
                if let Ok(mut rep) = st.replay.lock() {
                    rep.stop_recording(RecordStopReason::DisplaySwitched);
                }
            }

            // Instant Replay silently switches to the new primary display.
            if is_replay_active() {
                switch_replay_to_primary_after_display_change(&app_c, st, &new_primary);
            }
        })
        .ok();
}

fn switch_replay_to_primary_after_display_change(app_c: &Host, st: &AlcorState, new_primary: &str) {
    let already_on_new = st
        .replay
        .lock()
        .ok()
        .and_then(|rep| rep.captured_device_name())
        .is_some_and(|cur| cur.eq_ignore_ascii_case(new_primary));
    if already_on_new {
        return;
    }

    match probe_hardware_encoder_admission_for_device(new_primary) {
        AdmissionResult::Supported { .. } => {
            let replay_settings = app_c.settings().get().alcor.replay;
            let cfg = ReplayConfig::from(&replay_settings);
            if let Ok(mut rep) = st.replay.lock() {
                if rep.is_active() {
                    rep.switch_to_device(cfg, new_primary.to_string());
                }
            }
        }
        AdmissionResult::Unsupported {
            adapter_name,
            reason,
        } => {
            if let Ok(mut rep) = st.replay.lock() {
                if rep.is_active() {
                    rep.stop_silent();
                }
            }
            REPLAY_ACTIVE.store(false, Ordering::Release);
            persist_replay_enabled(app_c, false);
            super::sync_tray_badge();
            app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
            let rep_cfg = app_c.settings().get().alcor.replay;
            if !(rep_cfg.suppress_in_fullscreen && alcor_core::qos::is_fullscreen_active()) {
                st.popups.show_channel_status(
                    "replay_state",
                    alcor_core::tr!(
                        "alcor.status.replayFailed",
                        reason = format!("{adapter_name}: {reason}")
                    ),
                    StatusTone::Error,
                    rep_cfg.toast_duration_ms,
                    rep_cfg.toast_position,
                    None,
                );
            }
        }
    }
}

pub(super) fn sync_hotkeys_on_main_thread(main_hwnd: HWND, app: &Host, notify_conflict: bool) {
    if SHUTTING_DOWN.load(Ordering::Acquire) {
        return;
    }
    let alcor = app.settings().get().alcor;
    let main_ll = super::hotkey::active_ll_hotkey(app);
    let snapshot: (Vec<String>, bool, Option<(i32, u32, u16)>) = (
        vec![
            alcor.replay.record_hotkey_toggle.trim().to_owned(),
            alcor.replay.record_hotkey_pause.trim().to_owned(),
            alcor.replay.mic_mute_hotkey.trim().to_owned(),
            alcor.replay.hotkey_toggle.trim().to_owned(),
            alcor.replay.hotkey_save.trim().to_owned(),
            alcor.gamebar_hotkey.trim().to_owned(),
            if alcor.screenshot.enabled {
                alcor.screenshot.hotkey.trim().to_owned()
            } else {
                String::new()
            },
            alcor.desktop_preset_hotkey.trim().to_owned(),
            alcor.desktop_style_cycle_hotkey.trim().to_owned(),
            if alcor.stutter_trace.enabled {
                alcor.stutter_trace.mark_stutter_hotkey.trim().to_owned()
            } else {
                String::new()
            },
            if alcor.stutter_trace.enabled
                && alcor.game_features_enabled
                && alcor.stutter_trace.game_stutter_enabled
            {
                alcor.stutter_trace.mark_game_start_hotkey.trim().to_owned()
            } else {
                String::new()
            },
        ],
        alcor.lock_keys.enabled,
        main_ll,
    );
    static LAST_HOTKEY_SNAPSHOT: Mutex<Option<(Vec<String>, bool, Option<(i32, u32, u16)>)>> =
        Mutex::new(None);
    // Deduplicate regardless of `notify_conflict`: unrelated settings edits (opacity,
    // tray dot, media, theme) must never unregister/re-register unchanged Win32 hotkeys.
    if let Ok(guard) = LAST_HOTKEY_SNAPSHOT.lock()
        && guard.as_ref() == Some(&snapshot)
    {
        return;
    }
    if let Ok(mut guard) = LAST_HOTKEY_SNAPSHOT.lock() {
        *guard = Some(snapshot);
    }
    // Unregister every Alcor hotkey first so swapping two bindings (e.g. A <-> B)
    // never triggers a false ERROR_HOTKEY_ALREADY_REGISTERED against our own HWND.
    unsafe {
        for id in ALL_HOTKEY_IDS {
            let _ = UnregisterHotKey(Some(main_hwnd), id);
        }
    }
    let mut ll_list = Vec::new();
    let mut conflict_mask: u16 = 0;
    let mut reg = |id: i32, combo: &str, name: &str| {
        let trimmed = combo.trim();
        if trimmed.is_empty() {
            return;
        }
        match parse_hotkey(trimmed) {
            Ok(acc) => {
                // Primary path: Win32 kernel RegisterHotKey (MOD_NOREPEAT).
                // Processed in kernel before game DirectInput / Riot Vanguard / ACE, preventing
                // in-game F10 conflicts (e.g. League of Legends report key) and surviving UIPI.
                let mods = HOT_KEY_MODIFIERS(acc.modifiers()) | MOD_NOREPEAT;
                let res = unsafe {
                    RegisterHotKey(Some(main_hwnd), id, mods, u32::from(acc.virtual_key()))
                };
                match res {
                    Ok(()) => {
                        log::info!("alcor hotkey registered (Win32): {name} = {trimmed}");
                    }
                    Err(e) => {
                        conflict_mask |= hotkey_conflict_bit(id);
                        let code = (e.code().0 as u32) & 0xFFFF;
                        log::warn!(
                            "alcor hotkey RegisterHotKey failed: {name} = {trimmed} (code={code})"
                        );
                        let is_busy = code == ERROR_HOTKEY_ALREADY_REGISTERED.0;
                        if notify_conflict && is_busy {
                            if let Some(st) = STATE.get() {
                                st.popups.show_channel_status(
                                    "hotkey_busy",
                                    alcor_core::tr!("alcor.status.hotkeyBusy", key = trimmed),
                                    StatusTone::Warn,
                                    3000,
                                    app.settings().get().alcor.replay.toast_position,
                                    None,
                                );
                            }
                        }
                        if is_busy {
                            // Never steal a hotkey already owned by another app via WH_KEYBOARD_LL.
                            return;
                        }
                    }
                }
                // Secondary fallback: non-consuming WH_KEYBOARD_LL (300ms dedup in handle_hotkey).
                // Never swallows keys (`consume: false`) so F10 / Alt never cause SC_KEYMENU stalls.
                ll_list.push(LlHotkey {
                    id,
                    mods: acc.modifiers() & 0x0F,
                    vk: u16::from(acc.virtual_key()),
                    consume: false,
                });
            }
            Err(e) => {
                log::warn!("alcor hotkey parse failed: {name} = {trimmed} ({e:?})");
            }
        }
    };
    reg(
        HOTKEY_RECORD_TOGGLE,
        &alcor.replay.record_hotkey_toggle,
        "record_toggle",
    );
    reg(
        HOTKEY_RECORD_PAUSE,
        &alcor.replay.record_hotkey_pause,
        "record_pause",
    );
    reg(HOTKEY_MIC_MUTE, &alcor.replay.mic_mute_hotkey, "mic_mute");
    reg(
        HOTKEY_REPLAY_TOGGLE,
        &alcor.replay.hotkey_toggle,
        "replay_toggle",
    );
    reg(HOTKEY_REPLAY_SAVE, &alcor.replay.hotkey_save, "replay_save");
    reg(
        HOTKEY_GAMEBAR_TOGGLE,
        &alcor.gamebar_hotkey,
        "gamebar_toggle",
    );
    if alcor.screenshot.enabled {
        reg(HOTKEY_SCREENSHOT, &alcor.screenshot.hotkey, "screenshot");
    } else {
        unsafe {
            let _ = UnregisterHotKey(Some(main_hwnd), HOTKEY_SCREENSHOT);
        }
    }
    reg(
        HOTKEY_DESK_PRESET_CYCLE,
        &alcor.desktop_preset_hotkey,
        "desk_preset_cycle",
    );
    reg(
        HOTKEY_DESK_STYLE_CYCLE,
        &alcor.desktop_style_cycle_hotkey,
        "desk_style_cycle",
    );
    if alcor.stutter_trace.enabled {
        reg(
            HOTKEY_STUTTER_MARK,
            &alcor.stutter_trace.mark_stutter_hotkey,
            "stutter_mark",
        );
        if alcor.game_features_enabled && alcor.stutter_trace.game_stutter_enabled {
            reg(
                HOTKEY_GAME_ENTERED,
                &alcor.stutter_trace.mark_game_start_hotkey,
                "game_entered",
            );
        } else {
            unsafe {
                let _ = UnregisterHotKey(Some(main_hwnd), HOTKEY_GAME_ENTERED);
            }
        }
    } else {
        unsafe {
            let _ = UnregisterHotKey(Some(main_hwnd), HOTKEY_STUTTER_MARK);
            let _ = UnregisterHotKey(Some(main_hwnd), HOTKEY_GAME_ENTERED);
        }
    }
    HOTKEY_CONFLICT_MASK.store(conflict_mask, Ordering::Release);
    if let Some((id, mods, vk)) = super::hotkey::active_ll_hotkey(app) {
        ll_list.push(LlHotkey {
            id,
            mods,
            vk,
            consume: false,
        });
    }
    if let Some(st) = STATE.get() {
        let need_ll_hook = alcor.lock_keys.enabled || !ll_list.is_empty();
        if let Ok(mut hook_guard) = st._lock_hook.lock() {
            if need_ll_hook {
                if hook_guard.is_none() {
                    let popups_lock = st.popups.clone();
                    let hwnd_raw = st.main_hwnd_raw;
                    *hook_guard = LockKeysHook::install(
                        st.lock_enabled.clone(),
                        st.lock_suppress_fs.clone(),
                        Arc::new(move |ev| {
                            popups_lock.show_lock_key(ev);
                        }),
                        Arc::new(move |hotkey_id| {
                            if hwnd_raw != 0 {
                                unsafe {
                                    let _ = PostMessageW(
                                        Some(HWND(hwnd_raw as *mut _)),
                                        WM_HOTKEY,
                                        WPARAM(hotkey_id as usize),
                                        LPARAM(0),
                                    );
                                }
                            }
                        }),
                    )
                    .ok();
                }
                if let Some(ref hook) = *hook_guard {
                    hook.set_hotkeys(ll_list);
                }
            } else if hook_guard.is_some() {
                // Uninstall WH_KEYBOARD_LL completely when Lock Keys is off and no hotkeys are bound:
                // zero global keystroke context-switches and zero idle hook thread.
                *hook_guard = None;
            }
        }
    }
}

pub fn toggle_replay(app: &Host) {
    let Some(st) = STATE.get() else { return };
    // Manual user toggle always overrides any pending power-suspend resume state
    REPLAY_SUSPENDED_BY_POWER.store(false, Ordering::Release);
    REPLAY_SUSPENDED_BY_DC_POLICY.store(false, Ordering::Release);
    POWER_RESUME_GEN.fetch_add(1, Ordering::AcqRel);
    let replay_settings = app.settings().get().alcor.replay;
    let live_params = ReplayLiveParams::from_settings(&replay_settings);
    let cfg = ReplayConfig::from(&replay_settings);
    let now_active = if let Ok(mut rep) = st.replay.lock() {
        rep.toggle(&cfg);
        let active = rep.is_active();
        if let Ok(mut cur) = st.active_replay_params.lock() {
            *cur = active.then_some(live_params);
        }
        active
    } else {
        return;
    };
    REPLAY_ACTIVE.store(now_active, Ordering::Release);
    if let Ok(mut gr) = GAME_REPLAY_STATE.lock() {
        gr.on_manual_toggle(now_active);
    }
    persist_replay_enabled(app, now_active);
    super::sync_tray_badge();
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
}

pub fn toggle_record(app: &Host) {
    let Some(st) = STATE.get() else { return };
    if is_saving_record() {
        return;
    }
    if cancel_record_countdown(Some(app)) {
        return;
    }
    let replay_settings = app.settings().get().alcor.replay;
    let already_recording = st
        .replay
        .lock()
        .map(|rep| rep.is_recording())
        .unwrap_or(false);
    if already_recording {
        if let Ok(mut rep) = st.replay.lock() {
            rep.stop_recording(RecordStopReason::Manual);
        }
        notify_record_tick();
        super::sync_tray_badge();
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
        return;
    }

    let hw_supported = matches!(
        probe_replay_admission_cached(false),
        AdmissionResult::Supported { .. }
    );
    if replay_settings.record_countdown && hw_supported {
        let my_gen = RECORD_COUNTDOWN_GEN.fetch_add(1, Ordering::AcqRel) + 1;
        let target_monitor = replay_settings.target_monitor.clone();
        RECORD_COUNTDOWN_SECS.store(3, Ordering::Release);
        st.popups.update_record_countdown(3, target_monitor.clone());
        super::sync_tray_badge();
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);

        let app_c = app.clone();
        let spawned = std::thread::Builder::new()
            .name("alcor-rec-countdown".into())
            .spawn(move || {
                for step in [3u8, 2u8, 1u8] {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
                    let (lock, cvar) = record_countdown_signal();
                    let Ok(mut guard) = lock.lock() else {
                        return;
                    };
                    loop {
                        if RECORD_COUNTDOWN_GEN.load(Ordering::Acquire) != my_gen
                            || RECORD_TICK_STOP.load(Ordering::Acquire)
                        {
                            return;
                        }
                        let now = std::time::Instant::now();
                        if now >= deadline {
                            break;
                        }
                        let (g, _) = cvar
                            .wait_timeout(guard, deadline - now)
                            .unwrap_or_else(|e| e.into_inner());
                        guard = g;
                    }
                    drop(guard);

                    if RECORD_COUNTDOWN_GEN.load(Ordering::Acquire) != my_gen
                        || RECORD_TICK_STOP.load(Ordering::Acquire)
                        || SHUTTING_DOWN.load(Ordering::Acquire)
                    {
                        return;
                    }
                    if !alcor_core::qos::is_display_on() || alcor_core::qos::is_session_locked() {
                        cancel_record_countdown(Some(&app_c));
                        return;
                    }
                    if step > 1 {
                        let next = step - 1;
                        RECORD_COUNTDOWN_SECS.store(next, Ordering::Release);
                        if let Some(st) = STATE.get() {
                            st.popups
                                .update_record_countdown(next, target_monitor.clone());
                        }
                        app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                    }
                }

                if RECORD_COUNTDOWN_GEN.load(Ordering::Acquire) != my_gen
                    || RECORD_TICK_STOP.load(Ordering::Acquire)
                    || SHUTTING_DOWN.load(Ordering::Acquire)
                {
                    return;
                }
                if !alcor_core::qos::is_display_on() || alcor_core::qos::is_session_locked() {
                    cancel_record_countdown(Some(&app_c));
                    return;
                }
                RECORD_COUNTDOWN_SECS.store(0, Ordering::Release);
                let Some(st) = STATE.get() else { return };
                st.popups.update_record_countdown(0, String::new());
                let latest_settings = app_c.settings().get().alcor.replay;
                let cfg = ReplayConfig::from(&latest_settings);
                if let Ok(mut rep) = st.replay.lock()
                    && RECORD_COUNTDOWN_GEN.load(Ordering::Acquire) == my_gen
                    && !SHUTTING_DOWN.load(Ordering::Acquire)
                    && !rep.is_recording()
                {
                    SUPPRESS_RECORD_STARTED_TOAST.store(true, Ordering::Release);
                    rep.start_recording(cfg);
                }
                notify_record_tick();
                super::sync_tray_badge();
                app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
            })
            .is_ok();
        if spawned {
            return;
        }
        // Fallback: start immediately if thread spawn fails.
        RECORD_COUNTDOWN_SECS.store(0, Ordering::Release);
        st.popups.update_record_countdown(0, String::new());
    }

    SUPPRESS_RECORD_STARTED_TOAST.store(false, Ordering::Release);
    let cfg = ReplayConfig::from(&replay_settings);
    if let Ok(mut rep) = st.replay.lock()
        && !rep.is_recording()
    {
        rep.start_recording(cfg);
    }
    notify_record_tick();
    super::sync_tray_badge();
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
}

pub fn toggle_record_pause(app: &Host) {
    let Some(st) = STATE.get() else { return };
    if !is_recording() {
        return;
    }
    if let Ok(mut rep) = st.replay.lock() {
        rep.toggle_record_pause();
    }
    notify_record_tick();
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
}

pub fn save_replay(app: &Host) {
    let Some(st) = STATE.get() else { return };
    let replay_cfg = app.settings().get().alcor.replay;
    if let Ok(rep) = st.replay.lock() {
        rep.save_replay_with_archive(&replay_cfg.export_dir, replay_cfg.organize_by_app);
    }
}

/// Displays a concise floating status toast using the user's configured popup style.
pub fn show_status_toast(_app: &Host, tone: StatusTone, title: &str, body: &str) {
    let Some(st) = STATE.get() else { return };
    let msg = if body.is_empty() {
        title.to_owned()
    } else {
        format!("{title}：{body}")
    };
    st.popups.show_status(msg, tone, 2000);
}

/// Shows the Alcor floating light toast for a sustained DC high-drain background process,
/// with "View process" (brings Alcor to Processes filtered to that app) and "Ignore once".
pub fn show_drain_alert_toast(app: &Host, ev: super::alcor_drain_alert::DrainAlertEvent) {
    let Some(st) = STATE.get() else { return };
    let power = app.settings().get().alcor.power;
    let fullscreen = alcor_core::qos::is_fullscreen_active();
    if fullscreen && power.drain_alert_suppress_in_fullscreen {
        return;
    }
    let cpu_rounded = ev.cpu_percent.round() as u32;
    let text = alcor_core::tr!(
        "alcor.drain.toast",
        name = ev.name.as_str(),
        cpu = cpu_rounded
    );
    if fullscreen {
        // Pure click-through in fullscreen when user explicitly unchecked "Hide in fullscreen".
        st.popups.show_channel_status(
            "drain_alert",
            text,
            StatusTone::Warn,
            power.drain_alert_duration_ms.clamp(500, 10_000),
            power.drain_alert_position,
            None,
        );
        return;
    }
    let app_view = app.clone();
    let name_view = ev.name.clone();
    let pid_ign = ev.pid;
    let birth_ign = ev.create_time;
    st.popups.show_channel_actions(
        "drain_alert",
        text,
        StatusTone::Warn,
        power.drain_alert_duration_ms.clamp(500, 10_000),
        power.drain_alert_position,
        vec![
            PopupAction {
                label: alcor_core::tr!("alcor.drain.viewProcess"),
                primary: true,
                on_click: Arc::new(move || {
                    super::show_main(&app_view);
                    app_view.emit(crate::native_runtime::HostEvent::RevealProcessByName(
                        name_view.clone(),
                    ));
                }),
            },
            PopupAction {
                label: alcor_core::tr!("alcor.drain.ignoreOnce"),
                primary: false,
                on_click: Arc::new(move || {
                    super::alcor_drain_alert::ignore_instance(pid_ign, birth_ign);
                }),
            },
        ],
    );
}

/// Triggers a zero-idle-overhead one-shot lossless PNG fullscreen screenshot.
pub fn take_screenshot(app: &Host) {
    let sc = app.settings().get().alcor.screenshot;
    if !sc.enabled {
        return;
    }
    let Some(st) = STATE.get() else { return };
    let popups = st.popups.clone();
    let click_mode = sc.toast_click_mode;
    let toast_pos = sc.toast_position;
    let toast_dur = sc.toast_duration_ms;
    let suppress_fs = sc.suppress_in_fullscreen;
    alcor_screenshot::capture_async(sc, move |res| match res {
        Ok(ok) => {
            if suppress_fs && alcor_core::qos::is_fullscreen_active() {
                return;
            }
            let fname = ok
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("screenshot.png");
            let on_click = build_reveal_click_callback(&ok.path, click_mode);
            let msg = if ok.copied_to_clipboard {
                alcor_core::tr!("alcor.status.screenshotSavedAndCopied", name = fname)
            } else {
                alcor_core::tr!("alcor.status.screenshotSaved", name = fname)
            };
            popups.show_channel_status_ex(
                "screenshot",
                msg,
                StatusTone::Success,
                toast_dur,
                toast_pos,
                on_click,
                click_mode == ToastClickMode::Always,
            );
        }
        Err(err) => {
            alcor_core::diagnostics::warn("quick screenshot", &err.detail);
            if suppress_fs && alcor_core::qos::is_fullscreen_active() {
                return;
            }
            let reason = localize_media_reason(err.reason_key);
            popups.show_channel_status(
                "screenshot",
                alcor_core::tr!("alcor.status.screenshotFailedReason", reason = reason),
                StatusTone::Error,
                toast_dur.max(2500),
                toast_pos,
                None,
            );
        }
    });
}

pub fn probe_replay_admission_cached(force_refresh: bool) -> AdmissionResult {
    if let Some(st) = STATE.get() {
        if !force_refresh {
            if let Some(ref res) = *st
                .cached_admission
                .lock()
                .unwrap_or_else(|e| e.into_inner())
            {
                return res.clone();
            }
        }
        let res = probe_hardware_encoder_admission(false);
        *st.cached_admission
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(res.clone());
        return res;
    }
    probe_hardware_encoder_admission(false)
}

/// Non-blocking cache lookup for GPUI `render()`: returns `Some(cached)` immediately
/// if already probed, or `None` without touching DXGI/Media Foundation on the UI thread.
pub fn try_cached_replay_admission() -> Option<AdmissionResult> {
    STATE.get().and_then(|st| {
        st.cached_admission
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    })
}

static REPLAY_PROBING: AtomicBool = AtomicBool::new(false);

/// Claims the single in-flight hardware encoder admission probe slot.
pub fn try_claim_replay_probe() -> bool {
    REPLAY_PROBING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

pub fn release_replay_probe() {
    REPLAY_PROBING.store(false, Ordering::Release);
}

pub fn toggle_mic_record_mute(app: &Host) {
    let muted = alcor_replay::audio::toggle_mic_record_muted();
    notify_record_tick();
    if let Some(st) = STATE.get() {
        let rep_cfg = app.settings().get().alcor.replay;
        if !(rep_cfg.suppress_in_fullscreen && alcor_core::qos::is_fullscreen_active()) {
            st.popups.show_channel_status(
                "mic_mute",
                if muted {
                    alcor_core::tr!("alcor.status.micMuted")
                } else {
                    alcor_core::tr!("alcor.status.micUnmuted")
                },
                if muted {
                    StatusTone::Warn
                } else {
                    StatusTone::Success
                },
                rep_cfg.toast_duration_ms.clamp(500, 5000),
                rep_cfg.toast_position,
                None,
            );
        }
    }
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
}

static HOLD_PEEK_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn is_hold_peek_active() -> bool {
    HOLD_PEEK_ACTIVE.load(Ordering::Acquire)
}

/// Global hotkey handler for Desktop Monitor: honors `Hold` (runtime-only peek with zero
/// `settings.json` writes) or falls through to normal `toggle_gamebar`.
pub fn handle_gamebar_hotkey(app: &Host) {
    let (hotkey_mode, hotkey_str, persisted_on, want_game_preset, game_preset_id) =
        app.settings().with(|s| {
            (
                s.alcor.desktop_hotkey_mode,
                s.alcor.gamebar_hotkey.clone(),
                s.desktop_monitor.enabled,
                s.alcor.game_features_enabled
                    && s.alcor.desktop_auto_switch_preset
                    && !s.alcor.desktop_game_preset_id.is_empty(),
                s.alcor.desktop_game_preset_id.clone(),
            )
        });
    if hotkey_mode == alcor_app::settings::DesktopHotkeyMode::Hold {
        // If Desktop Monitor is already open via game auto-open, let the hotkey dismiss it cleanly.
        if is_game_auto_open_desk_active() {
            toggle_gamebar(app);
            return;
        }
        // Hold-to-peek mode: runtime-only overlay visibility without writing settings.json or showing toasts.
        if HOLD_PEEK_ACTIVE.swap(true, Ordering::AcqRel) {
            return;
        }
        let applied_hold_preset = if !persisted_on
            && want_game_preset
            && runtime_desk_preset_override().is_none()
            && alcor_core::game_detect::active_foreground_game().is_some()
        {
            if let Ok(mut ov) = RUNTIME_DESK_PRESET_OVERRIDE.lock() {
                *ov = Some(game_preset_id);
                true
            } else {
                false
            }
        } else {
            false
        };
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
        let vk = parse_hotkey(hotkey_str.trim())
            .ok()
            .map(|a| i32::from(a.virtual_key()))
            .unwrap_or(0);
        let app_c = app.clone();
        let spawned = std::thread::Builder::new()
            .name("alcor-desk-hold".into())
            .spawn(move || {
                use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
                let start = std::time::Instant::now();
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(35));
                    if SHUTTING_DOWN.load(Ordering::Acquire)
                        || start.elapsed() > std::time::Duration::from_secs(60)
                    {
                        break;
                    }
                    let held = vk != 0 && unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 };
                    if !held {
                        break;
                    }
                }
                HOLD_PEEK_ACTIVE.store(false, Ordering::Release);
                if applied_hold_preset && !is_game_auto_open_desk_active() {
                    clear_runtime_desk_preset_override();
                }
                if !SHUTTING_DOWN.load(Ordering::Acquire) {
                    app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                }
            });
        if spawned.is_err() {
            HOLD_PEEK_ACTIVE.store(false, Ordering::Release);
            if applied_hold_preset && !is_game_auto_open_desk_active() {
                clear_runtime_desk_preset_override();
            }
            app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
        }
        return;
    }
    toggle_gamebar(app);
}

pub fn toggle_gamebar(app: &Host) {
    let persisted_on = app.settings().get().desktop_monitor.enabled;
    let auto_open_on = is_game_auto_open_desk_active();
    let next_enabled = if !persisted_on && auto_open_on {
        // User pressed hotkey/tray to hide a game-auto-opened Desktop Monitor:
        // suppress auto-open for the current game session without flipping persisted `enabled = true`.
        on_manual_desk_toggle(false);
        clear_runtime_desk_preset_override();
        false
    } else {
        let next = !persisted_on;
        on_manual_desk_toggle(next);
        let unsaved = app.settings().change(move |s| {
            s.desktop_monitor.enabled = next;
        });
        let _ = app.settings().save(&unsaved);
        next
    };
    notify_game_auto();
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    if let Some(st) = STATE.get() {
        let alcor_cfg = app.settings().get().alcor;
        if !(alcor_cfg.desktop_toast_suppress_in_fullscreen
            && alcor_core::qos::is_fullscreen_active())
        {
            st.popups.show_channel_status(
                "desktop_state",
                if next_enabled {
                    alcor_core::tr!("alcor.status.desktopOn")
                } else {
                    alcor_core::tr!("alcor.status.desktopOff")
                },
                if next_enabled {
                    StatusTone::Success
                } else {
                    StatusTone::Error
                },
                alcor_cfg.desktop_toast_duration_ms,
                alcor_cfg.desktop_toast_position,
                None,
            );
        }
    }
}

/// Notifies background Alcor workers (game automation, Replay, RTSS, Desktop Monitor,
/// and taskbar media widget) on session unlock.
pub fn on_session_unlock(app: &Host) {
    // Self-heal display_on in case Modern Standby omitted or reordered GUID_CONSOLE_DISPLAY_STATE(1).
    alcor_core::qos::set_display_on(true);
    super::desk::reset_topmost_guard();
    super::desk::reassert_topmost_current();
    alcor_rtss::sync_lifecycle(
        &effective_rtss_for_game_gate(&app.settings().get().alcor),
        true,
        false,
    );
    try_resume_replay_after_power(app);
    notify_game_auto();
    if GAME_AUTO_OPEN_DESK_ACTIVE.load(Ordering::Acquire)
        || runtime_desk_preset_override().is_some()
    {
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    }
    if let Some(st) = STATE.get() {
        st.media_widget.notify_media_changed();
    }
}

/// Cycles Desktop Monitor display style: Standard -> Minimal Grid -> Minimal Strip -> Standard.
pub fn cycle_desk_style(app: &Host) {
    clear_runtime_desk_preset_override();
    let cur = app.settings().get().alcor;
    let (next_minimal, next_form, style_key) = if !cur.desktop_minimal_mode {
        (
            true,
            alcor_app::settings::MinimalLayoutForm::Grid,
            "components.alcor.minimal.styleGrid",
        )
    } else if cur.desktop_minimal_form == alcor_app::settings::MinimalLayoutForm::Grid {
        (
            true,
            alcor_app::settings::MinimalLayoutForm::Strip,
            "components.alcor.minimal.styleStrip",
        )
    } else {
        (
            false,
            cur.desktop_minimal_form,
            "components.alcor.minimal.styleStandard",
        )
    };
    let unsaved = app.settings().change(move |s| {
        s.alcor.desktop_minimal_mode = next_minimal;
        if next_minimal {
            s.ensure_minimal_desktop_presets();
            let remembered_id = s.alcor.active_minimal_preset_id(next_form).to_owned();
            if !s.apply_minimal_desktop_preset(&remembered_id) {
                if let Some(target_id) = s
                    .alcor
                    .desktop_minimal_presets
                    .iter()
                    .find(|p| p.form == next_form)
                    .map(|p| p.id.clone())
                {
                    let _ = s.apply_minimal_desktop_preset(&target_id);
                } else {
                    s.alcor.desktop_minimal_form = next_form;
                }
            }
        }
    });
    let _ = app.settings().save(&unsaved);
    notify_game_auto();
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    if let Some(st) = STATE.get() {
        let alcor_cfg = app.settings().get().alcor;
        if !(alcor_cfg.desktop_toast_suppress_in_fullscreen
            && alcor_core::qos::is_fullscreen_active())
        {
            let style_name = alcor_core::i18n::text(style_key);
            st.popups.show_channel_status(
                "desktop_style",
                alcor_core::tr!("components.alcor.minimal.styleSwitched", style = style_name),
                StatusTone::Info,
                alcor_cfg.desktop_toast_duration_ms,
                alcor_cfg.desktop_toast_position,
                None,
            );
        }
    }
}

/// Evaluates sustained hardware overheat / high RAM alerts on each snapshot (0 work when all 3 OFF).
pub fn evaluate_hardware_alerts(app: &Host, snapshot: &alcor_core::Snapshot) {
    static TRACKER: std::sync::LazyLock<Mutex<super::alcor_hw_alert::HardwareAlertTracker>> =
        std::sync::LazyLock::new(|| Mutex::new(Default::default()));
    static WAS_ACTIVE: AtomicBool = AtomicBool::new(false);
    // Lock-free, zero-allocation fast path when all 3 hardware alerts are disabled.
    if (alcor_core::qos::background_telemetry_flags() & alcor_core::qos::BG_HW_ALERT) == 0 {
        if WAS_ACTIVE.swap(false, Ordering::AcqRel)
            && let Ok(mut guard) = TRACKER.lock()
        {
            *guard = Default::default();
        }
        return;
    }
    let settings = app.settings().get();
    let cfg = &settings.alcor.hardware_alert;
    if !cfg.cpu_temp_enabled && !cfg.gpu_temp_enabled && !cfg.ram_enabled {
        // Reset tracker once on enabled -> disabled transition so stale sustain timers never leak.
        if WAS_ACTIVE.swap(false, Ordering::AcqRel)
            && let Ok(mut guard) = TRACKER.lock()
        {
            *guard = Default::default();
        }
        return;
    }
    WAS_ACTIVE.store(true, Ordering::Release);
    if !alcor_core::qos::is_display_on()
        || alcor_core::qos::is_session_locked()
        || (cfg.suppress_in_fullscreen && alcor_core::qos::is_fullscreen_active())
    {
        if let Ok(mut guard) = TRACKER.lock() {
            guard.reset_all();
        }
        return;
    }
    let fired = {
        let Ok(mut guard) = TRACKER.lock() else {
            return;
        };
        guard.evaluate(
            snapshot,
            cfg,
            &settings.thresholds,
            std::time::Instant::now(),
        )
    };
    if fired.is_empty() {
        return;
    }
    let Some(st) = STATE.get() else { return };
    for trig in fired {
        let (chan, msg) = match trig {
            super::alcor_hw_alert::HardwareAlertTrigger::CpuTemp { current, threshold } => (
                "hw_alert_cpu",
                alcor_core::tr!(
                    "components.alcor.hwAlert.toastCpu",
                    value = current.round() as u32,
                    threshold = threshold.round() as u32
                ),
            ),
            super::alcor_hw_alert::HardwareAlertTrigger::GpuTemp { current, threshold } => (
                "hw_alert_gpu",
                alcor_core::tr!(
                    "components.alcor.hwAlert.toastGpu",
                    value = current.round() as u32,
                    threshold = threshold.round() as u32
                ),
            ),
            super::alcor_hw_alert::HardwareAlertTrigger::RamUsage {
                current_pct,
                threshold_pct,
            } => (
                "hw_alert_ram",
                alcor_core::tr!(
                    "components.alcor.hwAlert.toastRam",
                    value = current_pct.round() as u32,
                    threshold = threshold_pct.round() as u32
                ),
            ),
        };
        st.popups.show_channel_status(
            chan,
            msg,
            StatusTone::Error,
            cfg.toast_duration_ms.clamp(500, 10_000),
            cfg.toast_position,
            None,
        );
    }
}

/// Cycles to the next saved Desktop Monitor preset via global hotkey and shows a brief toast.
pub fn cycle_desk_preset(app: &Host) {
    let had_override = runtime_desk_preset_override().is_some();
    clear_runtime_desk_preset_override();
    let default_name = alcor_core::tr!("components.alcor.presets.defaultName");
    let current = app.settings().get();
    let is_minimal = current.alcor.desktop_minimal_mode;
    let active_form = current.alcor.desktop_minimal_form;
    let (target_id, display_name) = if is_minimal {
        let same_form: Vec<&alcor_app::settings::MinimalDeskPreset> = current
            .alcor
            .desktop_minimal_presets
            .iter()
            .filter(|p| p.form == active_form)
            .collect();
        if same_form.len() <= 1 {
            if had_override {
                app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
            }
            return;
        }
        let active_id = current.alcor.active_minimal_preset_id(active_form);
        let cur_idx = same_form
            .iter()
            .position(|p| p.id == active_id)
            .unwrap_or(0);
        let next_idx = (cur_idx + 1) % same_form.len();
        let next_preset = same_form[next_idx];
        let base_name = if next_preset.name.trim().is_empty() {
            default_name
        } else {
            next_preset.name.clone()
        };
        let badge = alcor_core::i18n::text(match next_preset.form {
            alcor_app::settings::MinimalLayoutForm::Grid => "components.alcor.minimal.badgeGrid",
            alcor_app::settings::MinimalLayoutForm::Strip => "components.alcor.minimal.badgeStrip",
        });
        (next_preset.id.clone(), format!("[{badge}] {base_name}"))
    } else {
        if current.alcor.desktop_presets.len() <= 1 {
            if had_override {
                app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
            }
            return;
        }
        let cur_idx = current
            .alcor
            .desktop_presets
            .iter()
            .position(|p| p.id == current.alcor.desktop_active_preset_id)
            .unwrap_or(0);
        let next_idx = (cur_idx + 1) % current.alcor.desktop_presets.len();
        let next_preset = &current.alcor.desktop_presets[next_idx];
        let name = if next_preset.name.trim().is_empty() {
            default_name
        } else {
            next_preset.name.clone()
        };
        (next_preset.id.clone(), name)
    };
    let unsaved = app.settings().change(move |s| {
        if is_minimal {
            s.ensure_minimal_desktop_presets();
            let _ = s.apply_minimal_desktop_preset(&target_id);
        } else {
            s.ensure_desktop_presets();
            let _ = s.apply_desktop_preset(&target_id);
        }
    });
    let _ = app.settings().save(&unsaved);
    notify_game_auto();
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    if let Some(st) = STATE.get() {
        let alcor_cfg = app.settings().get().alcor;
        if !(alcor_cfg.desktop_toast_suppress_in_fullscreen
            && alcor_core::qos::is_fullscreen_active())
        {
            st.popups.show_channel_status(
                "desktop_preset",
                alcor_core::tr!("alcor.status.presetSwitched", name = display_name),
                StatusTone::Info,
                alcor_cfg.desktop_toast_duration_ms,
                alcor_cfg.desktop_toast_position,
                None,
            );
        }
    }
}

/// Handles `WM_HOTKEY` dispatched from the main window (either Win32 `RegisterHotKey`
/// or our non-consuming `WH_KEYBOARD_LL` fallback); deduplicates within 300ms per ID and
/// dispatches work asynchronously so `main_hwnd`'s message pump returns in < 0.1ms.
pub fn handle_hotkey(app: &Host, id: i32) -> bool {
    if !matches!(
        id,
        HOTKEY_REPLAY_TOGGLE
            | HOTKEY_REPLAY_SAVE
            | HOTKEY_GAMEBAR_TOGGLE
            | HOTKEY_SCREENSHOT
            | HOTKEY_DESK_PRESET_CYCLE
            | HOTKEY_DESK_STYLE_CYCLE
            | HOTKEY_RECORD_TOGGLE
            | HOTKEY_RECORD_PAUSE
            | HOTKEY_STUTTER_MARK
            | HOTKEY_GAME_ENTERED
            | HOTKEY_MIC_MUTE
    ) {
        return false;
    }
    static LAST_FIRED: Mutex<[(i32, Option<std::time::Instant>); 11]> = Mutex::new([
        (HOTKEY_REPLAY_TOGGLE, None),
        (HOTKEY_REPLAY_SAVE, None),
        (HOTKEY_GAMEBAR_TOGGLE, None),
        (HOTKEY_SCREENSHOT, None),
        (HOTKEY_DESK_PRESET_CYCLE, None),
        (HOTKEY_DESK_STYLE_CYCLE, None),
        (HOTKEY_RECORD_TOGGLE, None),
        (HOTKEY_RECORD_PAUSE, None),
        (HOTKEY_STUTTER_MARK, None),
        (HOTKEY_GAME_ENTERED, None),
        (HOTKEY_MIC_MUTE, None),
    ]);
    if let Ok(mut table) = LAST_FIRED.lock() {
        let now = std::time::Instant::now();
        for (slot_id, at) in table.iter_mut() {
            if *slot_id == id {
                if at.is_some_and(|prev| {
                    now.saturating_duration_since(prev) < std::time::Duration::from_millis(300)
                }) {
                    return true;
                }
                *at = Some(now);
                break;
            }
        }
    }
    let app_async = app.clone();
    let _ = std::thread::Builder::new()
        .name("alcor-hk-exec".into())
        .spawn(move || match id {
            HOTKEY_RECORD_TOGGLE => toggle_record(&app_async),
            HOTKEY_RECORD_PAUSE => toggle_record_pause(&app_async),
            HOTKEY_MIC_MUTE => toggle_mic_record_mute(&app_async),
            HOTKEY_REPLAY_TOGGLE => toggle_replay(&app_async),
            HOTKEY_REPLAY_SAVE => save_replay(&app_async),
            HOTKEY_GAMEBAR_TOGGLE => handle_gamebar_hotkey(&app_async),
            HOTKEY_SCREENSHOT => take_screenshot(&app_async),
            HOTKEY_DESK_PRESET_CYCLE => cycle_desk_preset(&app_async),
            HOTKEY_DESK_STYLE_CYCLE => cycle_desk_style(&app_async),
            HOTKEY_STUTTER_MARK => {
                let alcor = app_async.settings().get().alcor;
                if alcor_app::stutter_trace::mark_manual_stutter(
                    &alcor.stutter_trace,
                    is_replay_active(),
                ) {
                    if let Some(st) = STATE.get() {
                        st.popups.show_channel_status(
                            "stutter_mark",
                            alcor_core::tr!("system.stutter.toastMarked"),
                            StatusTone::Info,
                            alcor.replay.toast_duration_ms.clamp(500, 5000),
                            alcor.replay.toast_position,
                            None,
                        );
                    }
                }
            }
            HOTKEY_GAME_ENTERED => {
                let alcor = app_async.settings().get().alcor;
                if alcor_app::stutter_trace::mark_game_entered(&alcor.stutter_trace) {
                    if let Some(st) = STATE.get() {
                        st.popups.show_channel_status(
                            "game_entered",
                            alcor_core::tr!("system.stutter.toastEntered"),
                            StatusTone::Info,
                            alcor.replay.toast_duration_ms.clamp(500, 5000),
                            alcor.replay.toast_position,
                            None,
                        );
                    }
                }
            }
            _ => {}
        });
    true
}

/// Feeds a live sampler snapshot into Fault Trace & Game Stutter Trace (zero-cost when OFF).
pub fn ingest_trace_sample(app: &Host, snap: &alcor_core::Snapshot) {
    // Passive daily battery health snapshot (zero-op on desktops; single atomic check once/day on laptops).
    if let Some(bat) = snap.hardware.batteries.first() {
        alcor_app::battery_health::maybe_record_daily(
            bat.info.designed_capacity,
            bat.info.full_capacity,
            bat.info.cycle_count,
        );
    }
    let alcor = app.settings().get().alcor;
    if !alcor.fault_trace.enabled && !alcor.stutter_trace.enabled {
        return;
    }
    let (etw_snap, rtss_snap) = super::alcor_telemetry::latest_fps_for_telemetry();
    let active_game = etw_snap
        .as_ref()
        .filter(|f| f.active && !f.process_name.is_empty())
        .map(|f| f.process_name.clone());
    if alcor.fault_trace.enabled {
        alcor_app::fault_trace::maybe_record_sample(
            &alcor.fault_trace,
            snap,
            active_game.as_deref(),
        );
    }
    if alcor.stutter_trace.enabled {
        let game_on = alcor.game_features_enabled && alcor.stutter_trace.game_stutter_enabled;
        let (fps, low1, ft) = if !game_on {
            (None, None, None)
        } else if let Some(r) = rtss_snap {
            (
                (r.fps > 0.0).then_some(r.fps),
                (r.low_1_fps > 0.0).then_some(r.low_1_fps),
                (r.frametime_ms > 0.0).then_some(r.frametime_ms),
            )
        } else if let Some(f) = etw_snap.filter(|f| f.active) {
            (
                (f.fps > 0.0).then_some(f.fps),
                (f.fps_1_percent_low > 0.0).then_some(f.fps_1_percent_low),
                (f.frametime_ms > 0.0).then_some(f.frametime_ms),
            )
        } else {
            (None, None, None)
        };
        alcor_app::stutter_trace::ingest_tick(
            &alcor.stutter_trace,
            snap,
            if game_on {
                active_game.as_deref()
            } else {
                None
            },
            fps,
            low1,
            ft,
            is_replay_active(),
        );
    }
}

fn suspend_replay_for_power(app: &Host) {
    POWER_RESUME_GEN.fetch_add(1, Ordering::AcqRel);
    cancel_record_countdown(Some(app));
    // Also stop ETW FPS capture while lid is closed / display is off / suspended
    std::thread::spawn(|| {
        let _ = alcor_service::request_fps_control(false, None);
    });
    if let Some(st) = STATE.get() {
        if let Ok(mut rep) = st.replay.lock() {
            if rep.is_recording() {
                // Save live manual recording cleanly before lid-close / sleep so footage is never corrupted.
                rep.stop_recording(RecordStopReason::DisplaySwitched);
            }
            if rep.is_active() {
                REPLAY_SUSPENDED_BY_POWER.store(true, Ordering::Release);
                rep.stop_silent();
                REPLAY_ACTIVE.store(false, Ordering::Release);
                drop(rep);
                super::sync_tray_badge();
                app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                log::info!("Instant Replay auto-paused for lid-close / display-off / sleep");
            }
        }
    }
}

fn try_resume_replay_after_power(app: &Host) {
    // Never resume DXGI Desktop Duplication while the display is off OR while the
    // Windows Lock Screen (Secure Desktop) is active; keep `REPLAY_SUSPENDED_BY_POWER`
    // armed so `on_session_unlock()` resumes cleanly once the desktop is interactive.
    if SHUTTING_DOWN.load(Ordering::Acquire)
        || !alcor_core::qos::is_display_on()
        || alcor_core::qos::is_session_locked()
    {
        return;
    }
    if !REPLAY_SUSPENDED_BY_POWER.swap(false, Ordering::AcqRel) {
        return;
    }
    if is_replay_active() {
        return;
    }
    // Re-check current AC/DC power state so unplugging while display-off + PauseAndRelease
    // never erroneously restarts Replay on wake; it will auto-resume when AC is replugged.
    let _ = alcor_core::qos::refresh_ac_power_status();
    let power_cfg = app.settings().get().alcor.power;
    if !alcor_core::qos::is_on_ac_power()
        && power_cfg.replay_battery_policy == ReplayBatteryPolicy::PauseAndRelease
    {
        REPLAY_SUSPENDED_BY_DC_POLICY.store(true, Ordering::Release);
        return;
    }
    let generation = POWER_RESUME_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let app_c = app.clone();
    std::thread::Builder::new()
        .name("alcor-replay-resume".into())
        .spawn(move || {
            // Brief settle wait so DXGI output modes finish restoring after lid-open / wake
            std::thread::sleep(std::time::Duration::from_millis(650));
            if SHUTTING_DOWN.load(Ordering::Acquire)
                || POWER_RESUME_GEN.load(Ordering::Acquire) != generation
                || is_replay_active()
            {
                return;
            }
            if !alcor_core::qos::is_display_on() || alcor_core::qos::is_session_locked() {
                // Re-arm so unlock or display wake resumes Instant Replay once desktop is visible.
                REPLAY_SUSPENDED_BY_POWER.store(true, Ordering::Release);
                return;
            }
            let alcor_cfg = app_c.settings().get().alcor;
            let replay_settings = alcor_cfg.replay;
            let auto_game_allowed =
                alcor_cfg.game_features_enabled && replay_settings.auto_with_game;
            // Preserve game-auto ownership so resuming a game-triggered session never
            // pollutes `settings.json` with `replay.enabled = true`, and don't restart
            // if the game already exited while suspended.
            let resume_game_pid = GAME_REPLAY_STATE.lock().ok().and_then(|g| {
                g.auto_game_pid
                    .filter(|_| g.auto_started_by_game || g.dc_blocked_game_pid.is_some())
            });
            if let Some(pid) = resume_game_pid {
                if !auto_game_allowed || !is_pid_alive(pid) {
                    if let Ok(mut gr) = GAME_REPLAY_STATE.lock() {
                        gr.auto_started_by_game = false;
                        gr.auto_game_pid = None;
                        gr.dc_blocked_game_pid = None;
                    }
                    if !replay_settings.enabled {
                        return;
                    }
                }
            } else if !replay_settings.enabled {
                return;
            }
            let Some(st) = STATE.get() else { return };
            let live_params = ReplayLiveParams::from_settings(&replay_settings);
            let cfg = ReplayConfig::from(&replay_settings);
            let started = if let Ok(mut rep) = st.replay.lock() {
                if !rep.is_active() {
                    if let Some(pid) = resume_game_pid
                        && auto_game_allowed
                        && is_pid_alive(pid)
                        && let Ok(mut gr) = GAME_REPLAY_STATE.lock()
                    {
                        gr.auto_started_by_game = true;
                        gr.auto_game_pid = Some(pid);
                        gr.dc_blocked_game_pid = None;
                    }
                    rep.start(cfg);
                    if let Ok(mut cur) = st.active_replay_params.lock() {
                        *cur = Some(live_params);
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if started {
                REPLAY_ACTIVE.store(true, Ordering::Release);
                super::sync_tray_badge();
                app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                log::info!("Instant Replay auto-resumed after lid-open / display wake");
            }
        })
        .ok();
}

/// Forwarded from `main_wndproc` on `WTS_REMOTE_CONNECT` / `WTS_REMOTE_DISCONNECT`.
pub fn on_remote_session_change(app: &Host, connected: bool) {
    if SHUTTING_DOWN.load(Ordering::Acquire) {
        return;
    }
    let now_on = connected || alcor_core::qos::is_display_on();
    if connected {
        alcor_core::qos::set_display_on(true);
        app.app().sampler.send(crate::sampler::Control::Refresh);
        if let Some(st) = STATE.get() {
            st.media_widget.notify_media_changed();
        }
        try_resume_replay_after_power(app);
        notify_game_auto();
    } else if !now_on {
        suspend_replay_for_power(app);
    }
    let display_on = alcor_core::qos::is_display_on();
    alcor_rtss::sync_lifecycle(
        &effective_rtss_for_game_gate(&app.settings().get().alcor),
        display_on,
        LID_CLOSED.load(Ordering::Acquire) && !display_on,
    );
}

/// Handles `WM_POWERBROADCAST` events (`PBT_POWERSETTINGCHANGE`, `PBT_APMSUSPEND`,
/// `PBT_APMRESUMEAUTOMATIC`, `PBT_APMRESUMESUSPEND`) on the main window.
pub fn handle_power_broadcast_event(app: &Host, event: u32, lparam: isize) {
    match event {
        PBT_APMSUSPEND => {
            alcor_core::qos::set_display_on(false);
            suspend_replay_for_power(app);
            alcor_rtss::sync_lifecycle(
                &effective_rtss_for_game_gate(&app.settings().get().alcor),
                false,
                true,
            );
        }
        PBT_APMRESUMEAUTOMATIC => {
            // Unattended background wake (e.g. Windows Update / scheduled task): keep display_on
            // false until Windows signals interactive wake (`PBT_APMRESUMESUSPEND` or
            // `GUID_CONSOLE_DISPLAY_STATE != 0`), so Replay/RTSS don't spin up on a dark screen.
            let now_ac = alcor_core::qos::refresh_ac_power_status();
            let prev_ac = LAST_EFFECTIVE_AC.swap(now_ac, Ordering::AcqRel);
            if prev_ac != now_ac {
                handle_effective_power_transition(app, now_ac);
            }
        }
        PBT_APMRESUMESUSPEND => {
            alcor_core::qos::set_display_on(true);
            super::desk::reset_topmost_guard();
            super::desk::reassert_topmost_current();
            let now_ac = alcor_core::qos::refresh_ac_power_status();
            let prev_ac = LAST_EFFECTIVE_AC.swap(now_ac, Ordering::AcqRel);
            if prev_ac != now_ac {
                handle_effective_power_transition(app, now_ac);
            } else {
                app.app().sampler.send(crate::sampler::Control::Refresh);
                alcor_rtss::sync_lifecycle(
                    &effective_rtss_for_game_gate(&app.settings().get().alcor),
                    true,
                    false,
                );
            }
            if let Some(st) = STATE.get() {
                st.media_widget.notify_media_changed();
            }
            try_resume_replay_after_power(app);
            notify_game_auto();
            if GAME_AUTO_OPEN_DESK_ACTIVE.load(Ordering::Acquire)
                || runtime_desk_preset_override().is_some()
            {
                app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
            }
        }
        PBT_POWERSETTINGCHANGE => {
            if lparam == 0 {
                return;
            }
            unsafe {
                let pbs = &*(lparam as *const POWERBROADCAST_SETTING);
                if pbs.PowerSetting == GUID_LIDSWITCH_STATE_CHANGE && pbs.DataLength >= 4 {
                    let state = *(pbs.Data.as_ptr() as *const u32);
                    // 0 = lid closed, 1 = lid open
                    let closed = state == 0;
                    LID_CLOSED.store(closed, Ordering::Release);
                    if !closed {
                        // On Modern Standby laptops where `GUID_CONSOLE_DISPLAY_STATE(1)` is
                        // reordered or omitted on lid open, recover `display_on` when unlocked.
                        if let Some(false) = super::session_power::on_lid_opened() {
                            log::info!("sampler: standby=false");
                        }
                        super::desk::reset_topmost_guard();
                        super::desk::reassert_topmost_current();
                    }
                    let display_on = alcor_core::qos::is_display_on();
                    // Only suspend on lid close when displays are actually off (respect docked clamshell mode).
                    if closed && !display_on {
                        suspend_replay_for_power(app);
                    } else if !closed {
                        app.app().sampler.send(crate::sampler::Control::Refresh);
                        try_resume_replay_after_power(app);
                        notify_game_auto();
                        if GAME_AUTO_OPEN_DESK_ACTIVE.load(Ordering::Acquire)
                            || runtime_desk_preset_override().is_some()
                        {
                            app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                        }
                    }
                    alcor_rtss::sync_lifecycle(
                        &effective_rtss_for_game_gate(&app.settings().get().alcor),
                        display_on,
                        closed && !display_on,
                    );
                } else if pbs.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && pbs.DataLength >= 4 {
                    let state = *(pbs.Data.as_ptr() as *const u32);
                    // 0 = display off, 1 = on, 2 = dimmed.
                    // Over Remote Desktop the local console display stays off while the
                    // remote user actively views the session; never pause display-driven
                    // sampling or replay for console display-off during RDP.
                    let now_on = state != 0 || super::session_power::is_remote_session();
                    let was_on = alcor_core::qos::is_display_on();
                    alcor_core::qos::set_display_on(now_on);
                    if !now_on {
                        suspend_replay_for_power(app);
                    } else {
                        if !was_on {
                            super::desk::reset_topmost_guard();
                            super::desk::reassert_topmost_current();
                            app.app().sampler.send(crate::sampler::Control::Refresh);
                            if let Some(st) = STATE.get() {
                                st.media_widget.notify_media_changed();
                            }
                        }
                        try_resume_replay_after_power(app);
                        notify_game_auto();
                    }
                    alcor_rtss::sync_lifecycle(
                        &effective_rtss_for_game_gate(&app.settings().get().alcor),
                        now_on,
                        LID_CLOSED.load(Ordering::Acquire) && !now_on,
                    );
                } else if pbs.PowerSetting == GUID_ACDC_POWER_SOURCE && pbs.DataLength >= 4 {
                    let src = *(pbs.Data.as_ptr() as *const u32);
                    // 0 = AC, 1 = DC Battery, 2 = Short-term UPS
                    let physical_ac = src == 0;
                    alcor_core::qos::set_on_ac_power(physical_ac);
                    // Debounce AC<->DC transitions by 1.5s to filter transient USB-C PD renegotiations.
                    let gen_id = ACDC_DEBOUNCE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
                    let app_c = app.clone();
                    std::thread::Builder::new()
                        .name("alcor-power-debounce".into())
                        .spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(1500));
                            if SHUTTING_DOWN.load(Ordering::Acquire)
                                || ACDC_DEBOUNCE_GEN.load(Ordering::Acquire) != gen_id
                            {
                                return;
                            }
                            let now_ac = alcor_core::qos::is_on_ac_power();
                            let prev_ac = LAST_EFFECTIVE_AC.swap(now_ac, Ordering::AcqRel);
                            if prev_ac != now_ac {
                                handle_effective_power_transition(&app_c, now_ac);
                            }
                        })
                        .ok();
                }
            }
        }
        _ => {}
    }
}

fn handle_effective_power_transition(app: &Host, now_ac: bool) {
    let alcor = app.settings().get().alcor;
    // Always sync managed RTSS lifecycle and notify frontend so Power/Components UI updates live.
    let display_on = alcor_core::qos::is_display_on();
    alcor_rtss::sync_lifecycle(
        &effective_rtss_for_game_gate(&alcor),
        display_on,
        LID_CLOSED.load(Ordering::Acquire) && !display_on,
    );
    app.app().sampler.send(crate::sampler::Control::Refresh);
    super::taskbar_power_changed();
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    notify_game_auto();

    if !now_ac {
        if alcor_core::qos::dc_sleep_fps_monitor_active()
            && !alcor_core::qos::is_fullscreen_active()
        {
            std::thread::spawn(|| {
                let _ = alcor_service::request_fps_control(false, None);
            });
        }
        match alcor.power.replay_battery_policy {
            ReplayBatteryPolicy::PauseAndRelease => pause_replay_for_dc_policy(app),
            ReplayBatteryPolicy::KeepAndRemind => on_switched_to_dc(app),
            ReplayBatteryPolicy::KeepSilent => {}
        }
    } else {
        try_resume_replay_after_dc_policy(app);
    }
}

fn pause_replay_for_dc_policy(app: &Host) {
    if !is_replay_active() {
        return;
    }
    let Some(st) = STATE.get() else { return };
    if let Ok(mut rep) = st.replay.lock() {
        if rep.is_active() {
            REPLAY_SUSPENDED_BY_DC_POLICY.store(true, Ordering::Release);
            if let Ok(mut gr) = GAME_REPLAY_STATE.lock() {
                gr.on_dc_pause();
            }
            rep.stop_silent();
            REPLAY_ACTIVE.store(false, Ordering::Release);
            drop(rep);
            super::sync_tray_badge();
            app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
            log::info!("Instant Replay paused by DC battery policy (will resume on AC)");
        }
    }
}

fn try_resume_replay_after_dc_policy(app: &Host) {
    if SHUTTING_DOWN.load(Ordering::Acquire)
        || !REPLAY_SUSPENDED_BY_DC_POLICY.load(Ordering::Acquire)
    {
        return;
    }
    if !alcor_core::qos::is_display_on() {
        // Keep resume pending until display wakes instead of dropping it.
        if REPLAY_SUSPENDED_BY_DC_POLICY.swap(false, Ordering::AcqRel) {
            REPLAY_SUSPENDED_BY_POWER.store(true, Ordering::Release);
        }
        return;
    }
    if !REPLAY_SUSPENDED_BY_DC_POLICY.swap(false, Ordering::AcqRel) || is_replay_active() {
        return;
    }
    let app_c = app.clone();
    std::thread::Builder::new()
        .name("alcor-replay-ac-resume".into())
        .spawn(move || {
            if SHUTTING_DOWN.load(Ordering::Acquire)
                || !alcor_core::qos::is_display_on()
                || is_replay_active()
            {
                return;
            }
            let replay_settings = app_c.settings().get().alcor.replay;
            // If paused during a game-auto-started session, only resume when that game is still alive.
            let auto_game_allowed = app_c.settings().get().alcor.game_features_enabled
                && replay_settings.auto_with_game;
            let dc_blocked_game = GAME_REPLAY_STATE
                .lock()
                .ok()
                .and_then(|g| g.dc_blocked_game_pid);
            if let Some(pid) = dc_blocked_game {
                if !auto_game_allowed || !is_pid_alive(pid) {
                    if let Ok(mut gr) = GAME_REPLAY_STATE.lock() {
                        gr.dc_blocked_game_pid = None;
                        gr.auto_game_pid = None;
                    }
                    if !replay_settings.enabled {
                        return;
                    }
                }
            } else if !replay_settings.enabled {
                return;
            }
            let Some(st) = STATE.get() else { return };
            let live_params = ReplayLiveParams::from_settings(&replay_settings);
            let cfg = ReplayConfig::from(&replay_settings);
            let started = if let Ok(mut rep) = st.replay.lock() {
                if !rep.is_active() {
                    if dc_blocked_game.is_some()
                        && auto_game_allowed
                        && let Ok(mut gr) = GAME_REPLAY_STATE.lock()
                    {
                        gr.auto_started_by_game = true;
                        gr.dc_blocked_game_pid = None;
                    }
                    rep.start(cfg);
                    if let Ok(mut cur) = st.active_replay_params.lock() {
                        *cur = Some(live_params);
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if started {
                REPLAY_ACTIVE.store(true, Ordering::Release);
                super::sync_tray_badge();
                app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                log::info!("Instant Replay auto-resumed after switching back to AC policy");
            }
        })
        .ok();
}

fn on_switched_to_dc(app: &Host) {
    let Some(st) = STATE.get() else { return };
    if !is_replay_active() {
        return;
    }
    let cfg = ReplayConfig::from(&app.settings().get().alcor.replay);
    if !alcor_replay::toast::should_show_dc_toast(cfg.dc_toast_suppressed_date.as_deref()) {
        return;
    }

    let rep_cfg = app.settings().get().alcor.replay;
    let fullscreen = alcor_core::qos::is_fullscreen_active();
    if fullscreen && rep_cfg.suppress_in_fullscreen {
        return;
    }
    let toast_pos = rep_cfg.toast_position;
    if fullscreen {
        // Pure click-through in fullscreen (never shows clickable buttons over fullscreen games).
        st.popups.show_channel_status(
            "battery_replay",
            alcor_core::tr!("alcor.status.batteryReplay"),
            StatusTone::Warn,
            rep_cfg.toast_duration_ms.clamp(500, 10_000),
            toast_pos,
            None,
        );
        return;
    }
    let app_sup = app.clone();
    let app_stop = app.clone();
    st.popups.show_channel_actions(
        "battery_replay",
        alcor_core::tr!("alcor.status.batteryReplay"),
        StatusTone::Warn,
        12_000,
        toast_pos,
        vec![
            PopupAction {
                label: alcor_core::tr!("alcor.status.stopReplayBtn"),
                primary: true,
                on_click: Arc::new(move || {
                    REPLAY_SUSPENDED_BY_POWER.store(false, Ordering::Release);
                    if let Ok(mut gr) = GAME_REPLAY_STATE.lock() {
                        gr.on_manual_toggle(false);
                    }
                    persist_replay_enabled(&app_stop, false);
                    if let Some(st2) = STATE.get() {
                        if let Ok(mut r2) = st2.replay.lock() {
                            r2.stop();
                        }
                    }
                }),
            },
            PopupAction {
                label: alcor_core::tr!("alcor.status.dismissToday"),
                primary: false,
                on_click: Arc::new(move || {
                    let today = alcor_replay::toast::today_local_date_string();
                    let unsaved = app_sup.settings().change(move |s| {
                        s.alcor.replay.dc_toast_suppressed_date = Some(today.clone());
                    });
                    let _ = app_sup.settings().save(&unsaved);
                }),
            },
        ],
    );
}

/// 1-FPS EcoQoS worker driving the WDA_EXCLUDEFROMCAPTURE corner recording timer badge.
/// Completely parked on a Condvar (zero wakeups / 0% CPU) whenever no manual recording is active.
fn spawn_record_indicator_worker(app: &Host) {
    RECORD_TICK_STOP.store(false, Ordering::Release);
    let app_c = app.clone();
    std::thread::Builder::new()
        .name("alcor-rec-badge".into())
        .spawn(move || {
            alcor_core::qos::apply_background_eco_qos();
            let mut badge_shown = false;
            while !RECORD_TICK_STOP.load(Ordering::Acquire) {
                let Some(st) = STATE.get() else {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                };
                let (lock, cvar) = record_tick_signal();
                let observed_seq = lock.lock().map(|g| *g).unwrap_or(0);
                if !is_recording() {
                    if badge_shown {
                        let rep_cfg = app_c.settings().get().alcor.replay;
                        st.popups.update_record_indicator(
                            false,
                            false,
                            false,
                            0,
                            rep_cfg.record_indicator_position,
                            rep_cfg.target_monitor,
                        );
                        badge_shown = false;
                    }
                    if let Ok(guard) = lock.lock() {
                        drop(cvar.wait_while(guard, |s| {
                            *s == observed_seq
                                && !RECORD_TICK_STOP.load(Ordering::Acquire)
                                && !is_recording()
                        }));
                    }
                    continue;
                }
                let rep_cfg = app_c.settings().get().alcor.replay;
                let (elapsed_secs, _bytes) = record_progress().unwrap_or((0, 0));
                let visible = rep_cfg.record_indicator;
                let paused = is_record_paused();
                let mic_muted = rep_cfg.capture_mic && alcor_replay::audio::is_mic_record_muted();
                st.popups.update_record_indicator(
                    visible,
                    paused,
                    mic_muted,
                    elapsed_secs,
                    rep_cfg.record_indicator_position,
                    rep_cfg.target_monitor,
                );
                badge_shown = visible;
                // Refresh UI elapsed timer only when main window is actively shown (not hidden/minimized).
                // Uses a lightweight tick event so recording never triggers 1 Hz GetSettings / monitor rebuilds.
                if alcor_core::qos::is_main_window_visible() {
                    app_c.emit(crate::native_runtime::HostEvent::RecordProgressTick);
                }
                if let Ok(guard) = lock.lock() {
                    drop(cvar.wait_timeout_while(
                        guard,
                        std::time::Duration::from_millis(1000),
                        |s| *s == observed_seq && !RECORD_TICK_STOP.load(Ordering::Acquire),
                    ));
                }
            }
        })
        .ok();
}

/// Lightweight EcoQoS coordinator for:
/// 1. Desktop Monitor auto-preset switching on game enter / leave (2-tick leave debounce, runtime-only)
/// 2. Instant Replay game-triggered auto-start / auto-stop (respecting DC power policy & manual overrides)
/// Completely parked on a `Condvar` (zero CPU wakeups) whenever both toggles are OFF or display is off.
fn spawn_game_automation_worker(app: &Host) {
    GAME_AUTO_STOP.store(false, Ordering::Release);
    let app_c = app.clone();
    std::thread::Builder::new()
        .name("alcor-game-auto".into())
        .spawn(move || {
            alcor_core::qos::apply_background_eco_qos();
            let mut preset_in_game = false;
            let mut non_game_ticks: u8 = 0;
            let mut last_applied_game_preset = String::new();
            let mut plan_in_game = false;
            let mut plan_non_game_ticks: u8 = 0;
            let mut last_applied_plan_guid = String::new();

            while !GAME_AUTO_STOP.load(Ordering::Acquire) {
                let (lock, cvar) = game_auto_signal();
                let observed_seq = lock.lock().map(|g| *g).unwrap_or(0);
                // Project only the lightweight automation flags/strings without cloning the full Settings tree.
                let (
                    desk_enabled_in_settings,
                    want_auto_open,
                    want_preset_cfg,
                    want_preset,
                    desktop_game_preset_id,
                    desktop_idle_preset_id,
                    current_desk_ref,
                    want_replay,
                    replay_battery_policy,
                    want_power_plan,
                    game_power_plan_ac_only,
                    game_power_plan_guid,
                ) = app_c.settings().with(|s| {
                    let game_on = s.alcor.game_features_enabled;
                    let want_auto_open = game_on && s.alcor.desktop_auto_open_with_game;
                    let want_preset_cfg = game_on
                        && s.alcor.desktop_auto_switch_preset
                        && (!s.alcor.desktop_game_preset_id.is_empty()
                            || !s.alcor.desktop_idle_preset_id.is_empty());
                    let want_preset =
                        want_preset_cfg && (s.desktop_monitor.enabled || want_auto_open);
                    let want_replay = game_on && s.alcor.replay.auto_with_game;
                    let want_power_plan = game_on
                        && s.alcor.power.game_power_plan_enabled
                        && !s.alcor.power.game_power_plan_guid.trim().is_empty();
                    (
                        s.desktop_monitor.enabled,
                        want_auto_open,
                        want_preset_cfg,
                        want_preset,
                        s.alcor.desktop_game_preset_id.clone(),
                        s.alcor.desktop_idle_preset_id.clone(),
                        s.alcor.current_desk_preset_ref(),
                        want_replay,
                        s.alcor.power.replay_battery_policy,
                        want_power_plan,
                        s.alcor.power.game_power_plan_ac_only,
                        s.alcor.power.game_power_plan_guid.clone(),
                    )
                });

                let display_or_locked_off =
                    !alcor_core::qos::is_display_on() || alcor_core::qos::is_session_locked();
                if (!want_auto_open && !want_preset && !want_replay && !want_power_plan)
                    || display_or_locked_off
                {
                    GAME_AUTO_LISTENING.store(false, Ordering::Release);
                    let mut desk_changed = false;
                    if !want_auto_open {
                        if let Ok(mut gd) = GAME_DESK_OPEN_STATE.lock() {
                            gd.evaluate_tick(false, None, is_pid_alive, desk_enabled_in_settings);
                        }
                        if GAME_AUTO_OPEN_DESK_ACTIVE.swap(false, Ordering::AcqRel) {
                            desk_changed = true;
                        }
                    }
                    if !want_preset {
                        preset_in_game = false;
                        non_game_ticks = 0;
                        last_applied_game_preset.clear();
                        if runtime_desk_preset_override().is_some() {
                            clear_runtime_desk_preset_override();
                            desk_changed = true;
                        }
                    }
                    if desk_changed {
                        app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                    }
                    if !want_replay {
                        let should_stop_auto =
                            GAME_REPLAY_STATE.lock().ok().is_some_and(|mut gr| {
                                gr.dc_blocked_game_pid = None;
                                if gr.auto_started_by_game {
                                    gr.auto_started_by_game = false;
                                    gr.auto_game_pid = None;
                                    true
                                } else {
                                    gr.auto_game_pid = None;
                                    false
                                }
                            });
                        if should_stop_auto
                            && let Some(st) = STATE.get()
                            && let Ok(mut rep) = st.replay.lock()
                            && rep.is_active()
                        {
                            rep.stop();
                            if let Ok(mut cur) = st.active_replay_params.lock() {
                                *cur = None;
                            }
                            REPLAY_ACTIVE.store(false, Ordering::Release);
                            drop(rep);
                            super::sync_tray_badge();
                            app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                        }
                    }
                    if !want_power_plan || display_or_locked_off {
                        plan_in_game = false;
                        plan_non_game_ticks = 0;
                        last_applied_plan_guid.clear();
                        restore_saved_power_plan();
                    }
                    if let Ok(guard) = lock.lock() {
                        drop(cvar.wait_while(guard, |s| {
                            *s == observed_seq && !GAME_AUTO_STOP.load(Ordering::Acquire)
                        }));
                    }
                    continue;
                }

                GAME_AUTO_LISTENING.store(true, Ordering::Release);
                let fg_game = alcor_core::game_detect::active_foreground_game();
                let fg_pid = fg_game.as_ref().map(|(pid, _)| *pid);

                // 0. Game-triggered Desktop Monitor auto-open/auto-close (Scheme 1: process lifetime).
                // Evaluate BEFORE preset switching so entering a game applies the game preset and
                // opens the monitor in a single atomic emit (zero flash of the idle preset).
                let next_auto_open = if let Ok(mut gd) = GAME_DESK_OPEN_STATE.lock() {
                    gd.evaluate_tick(
                        want_auto_open,
                        fg_pid,
                        is_pid_alive,
                        desk_enabled_in_settings,
                    )
                } else {
                    false
                };
                let prev_auto_open =
                    GAME_AUTO_OPEN_DESK_ACTIVE.swap(next_auto_open, Ordering::AcqRel);
                let mut desk_emit_needed = prev_auto_open != next_auto_open;

                // 1. Desktop Monitor preset auto-switching (cross-mode, 2-tick leave debounce;
                // runtime-only override, zero disk writes).
                let desk_effectively_on = desk_enabled_in_settings || next_auto_open;
                if want_preset_cfg && desk_effectively_on {
                    if fg_pid.is_some() {
                        non_game_ticks = 0;
                        let target = &desktop_game_preset_id;
                        let target_changed_mid_game =
                            preset_in_game && *target != last_applied_game_preset;
                        if !preset_in_game
                            || (!prev_auto_open && next_auto_open)
                            || target_changed_mid_game
                        {
                            preset_in_game = true;
                            last_applied_game_preset = target.clone();
                            let effective_cur = runtime_desk_preset_override()
                                .unwrap_or_else(|| current_desk_ref.clone());
                            let already_matches = app_c
                                .settings()
                                .with(|s| s.alcor.matches_desk_preset_ref(&effective_cur, target));
                            if !target.is_empty() && !already_matches {
                                if let Ok(mut ov) = RUNTIME_DESK_PRESET_OVERRIDE.lock() {
                                    *ov = Some(target.clone());
                                }
                                desk_emit_needed = true;
                            }
                        }
                    } else if preset_in_game {
                        non_game_ticks = non_game_ticks.saturating_add(1);
                        if non_game_ticks >= 2 {
                            preset_in_game = false;
                            last_applied_game_preset.clear();
                            let target = &desktop_idle_preset_id;
                            let matches_base = target.is_empty()
                                || app_c.settings().with(|s| {
                                    s.alcor.matches_desk_preset_ref(&current_desk_ref, target)
                                });
                            let changed = if let Ok(mut ov) = RUNTIME_DESK_PRESET_OVERRIDE.lock() {
                                let next = (!matches_base).then(|| target.clone());
                                if *ov != next {
                                    *ov = next;
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            };
                            if changed {
                                desk_emit_needed = true;
                            }
                        }
                    }
                } else {
                    preset_in_game = false;
                    non_game_ticks = 0;
                    last_applied_game_preset.clear();
                    if runtime_desk_preset_override().is_some() {
                        clear_runtime_desk_preset_override();
                        desk_emit_needed = true;
                    }
                }
                if desk_emit_needed {
                    app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                }

                // 2. Game-triggered Instant Replay (strictly subordinated to AC/DC power policy & manual override)
                let action = if let Ok(mut gr) = GAME_REPLAY_STATE.lock() {
                    gr.evaluate_tick(
                        want_replay,
                        fg_pid,
                        is_pid_alive,
                        is_replay_active(),
                        alcor_core::qos::is_on_ac_power(),
                        replay_battery_policy,
                    )
                } else {
                    GameReplayAction::None
                };

                match action {
                    GameReplayAction::AutoStart { show_dc_remind } => {
                        if matches!(
                            probe_replay_admission_cached(false),
                            AdmissionResult::Unsupported { .. }
                        ) {
                            if let Ok(mut gr) = GAME_REPLAY_STATE.lock() {
                                gr.auto_started_by_game = false;
                            }
                        } else {
                            let replay_settings = app_c.settings().get().alcor.replay;
                            let live_params = ReplayLiveParams::from_settings(&replay_settings);
                            let cfg = ReplayConfig::from(&replay_settings);
                            if let Some(st) = STATE.get()
                                && let Ok(mut rep) = st.replay.lock()
                                && !rep.is_active()
                            {
                                rep.start(cfg);
                                if let Ok(mut cur) = st.active_replay_params.lock() {
                                    *cur = Some(live_params);
                                }
                                REPLAY_ACTIVE.store(true, Ordering::Release);
                                drop(rep);
                                super::sync_tray_badge();
                                app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                                if show_dc_remind {
                                    on_switched_to_dc(&app_c);
                                }
                            }
                        }
                    }
                    GameReplayAction::AutoStop => {
                        if let Some(st) = STATE.get()
                            && let Ok(mut rep) = st.replay.lock()
                            && rep.is_active()
                        {
                            rep.stop();
                            if let Ok(mut cur) = st.active_replay_params.lock() {
                                *cur = None;
                            }
                            REPLAY_ACTIVE.store(false, Ordering::Release);
                            drop(rep);
                            persist_replay_enabled(&app_c, false);
                            super::sync_tray_badge();
                            app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                        }
                    }
                    GameReplayAction::None => {}
                }

                // 3. Game-triggered Windows Power Plan / Win11 Overlay Power Mode switcher
                // (auto-falls back to Win11 3 modes when Control Panel has <= 1 scheme; 3-tick leave debounce, AC-only protection, auto-restore)
                let power_plan_allowed = want_power_plan
                    && (!game_power_plan_ac_only || alcor_core::qos::is_on_ac_power());
                if power_plan_allowed {
                    if fg_pid.is_some() {
                        plan_non_game_ticks = 0;
                        let target = game_power_plan_guid.trim();
                        if !plan_in_game || !last_applied_plan_guid.eq_ignore_ascii_case(target) {
                            let (backend, modes) = alcor_core::power::list_effective_power_modes();
                            if modes.iter().any(|m| m.guid.eq_ignore_ascii_case(target)) {
                                let current =
                                    alcor_core::power::active_effective_power_mode(backend);
                                if current
                                    .as_deref()
                                    .is_some_and(|c| c.eq_ignore_ascii_case(target))
                                {
                                    plan_in_game = true;
                                    last_applied_plan_guid = target.to_string();
                                } else if alcor_core::power::set_effective_power_mode(
                                    backend, target,
                                )
                                .is_ok()
                                {
                                    if let Ok(mut saved) = SAVED_ORIGINAL_POWER_PLAN.lock()
                                        && saved.is_none()
                                    {
                                        *saved = current.map(|g| (backend, g));
                                    }
                                    plan_in_game = true;
                                    last_applied_plan_guid = target.to_string();
                                }
                            }
                        }
                    } else if plan_in_game {
                        plan_non_game_ticks = plan_non_game_ticks.saturating_add(1);
                        if plan_non_game_ticks >= 3 {
                            plan_in_game = false;
                            plan_non_game_ticks = 0;
                            last_applied_plan_guid.clear();
                            restore_saved_power_plan();
                        }
                    }
                } else if plan_in_game {
                    plan_in_game = false;
                    plan_non_game_ticks = 0;
                    last_applied_plan_guid.clear();
                    restore_saved_power_plan();
                }

                // Event-driven adaptive sleep: foreground window changes wake this thread in <50 ms
                // via `notify_game_auto_on_foreground()`, so when no game process is active or pending
                // leave debounce we relax the fallback timer to 10 s (AC) / 30 s (DC).
                let has_active_game_work = fg_pid.is_some()
                    || next_auto_open
                    || preset_in_game
                    || plan_in_game
                    || GAME_REPLAY_STATE.lock().ok().is_some_and(|gr| {
                        gr.auto_started_by_game || gr.dc_blocked_game_pid.is_some()
                    })
                    || GAME_DESK_OPEN_STATE
                        .lock()
                        .ok()
                        .is_some_and(|gd| gd.manual_suppressed_pid.is_some());
                let wait_dur = match (has_active_game_work, alcor_core::qos::is_on_ac_power()) {
                    (true, true) => std::time::Duration::from_millis(1500),
                    (true, false) => std::time::Duration::from_millis(2500),
                    (false, true) => std::time::Duration::from_secs(10),
                    (false, false) => std::time::Duration::from_secs(30),
                };
                let (lock, cvar) = game_auto_signal();
                if let Ok(guard) = lock.lock() {
                    drop(cvar.wait_timeout_while(guard, wait_dur, |s| {
                        *s == observed_seq && !GAME_AUTO_STOP.load(Ordering::Acquire)
                    }));
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod game_replay_tests {
    use super::*;

    #[test]
    fn dc_pause_policy_blocks_game_auto_start_and_resumes_on_ac() {
        let mut st = GameReplayState::default();
        // On DC with PauseAndRelease: entering a game must NOT start Replay.
        let act = st.evaluate_tick(
            true,
            Some(1234),
            |p| p == 1234,
            false,
            false,
            ReplayBatteryPolicy::PauseAndRelease,
        );
        assert_eq!(act, GameReplayAction::None);
        assert_eq!(st.dc_blocked_game_pid, Some(1234));

        // Plugging back into AC while game is still running starts Replay automatically.
        let act = st.evaluate_tick(
            true,
            Some(1234),
            |p| p == 1234,
            false,
            true,
            ReplayBatteryPolicy::PauseAndRelease,
        );
        assert_eq!(
            act,
            GameReplayAction::AutoStart {
                show_dc_remind: false
            }
        );
        assert!(st.auto_started_by_game);

        // Exiting the game stops auto-started Replay.
        let act = st.evaluate_tick(
            true,
            None,
            |_| false,
            true,
            true,
            ReplayBatteryPolicy::PauseAndRelease,
        );
        assert_eq!(act, GameReplayAction::AutoStop);
        assert!(!st.auto_started_by_game);
    }

    #[test]
    fn manual_off_during_game_suppresses_auto_restart_until_game_exits() {
        let mut st = GameReplayState::default();
        assert_eq!(
            st.evaluate_tick(
                true,
                Some(555),
                |p| p == 555,
                false,
                true,
                ReplayBatteryPolicy::KeepAndRemind
            ),
            GameReplayAction::AutoStart {
                show_dc_remind: false
            }
        );
        // User manually turns off Replay while game 555 is still running.
        st.on_manual_toggle(false);
        assert_eq!(st.manual_suppressed_pid, Some(555));
        assert_eq!(
            st.evaluate_tick(
                true,
                Some(555),
                |p| p == 555,
                false,
                true,
                ReplayBatteryPolicy::KeepAndRemind
            ),
            GameReplayAction::None
        );
        // Once game 555 exits, a subsequent game 777 auto-starts cleanly.
        assert_eq!(
            st.evaluate_tick(
                true,
                None,
                |_| false,
                false,
                true,
                ReplayBatteryPolicy::KeepAndRemind
            ),
            GameReplayAction::None
        );
        assert_eq!(
            st.evaluate_tick(
                true,
                Some(777),
                |p| p == 777,
                false,
                true,
                ReplayBatteryPolicy::KeepAndRemind
            ),
            GameReplayAction::AutoStart {
                show_dc_remind: false
            }
        );
    }

    #[test]
    fn manual_desktop_replay_is_never_stopped_by_game_exit() {
        let mut st = GameReplayState::default();
        // User already started Replay manually -> replay_currently_active = true.
        assert_eq!(
            st.evaluate_tick(
                true,
                Some(888),
                |p| p == 888,
                true,
                true,
                ReplayBatteryPolicy::KeepSilent
            ),
            GameReplayAction::None
        );
        assert!(!st.auto_started_by_game);
        assert_eq!(
            st.evaluate_tick(
                true,
                None,
                |_| false,
                true,
                true,
                ReplayBatteryPolicy::KeepSilent
            ),
            GameReplayAction::None
        );
    }

    #[test]
    fn dc_keep_and_remind_allows_game_auto_start_with_remind_flag() {
        let mut st = GameReplayState::default();
        assert_eq!(
            st.evaluate_tick(
                true,
                Some(900),
                |p| p == 900,
                false,
                false,
                ReplayBatteryPolicy::KeepAndRemind
            ),
            GameReplayAction::AutoStart {
                show_dc_remind: true
            }
        );
    }

    #[test]
    fn game_desk_auto_open_process_lifecycle_and_manual_override() {
        let mut st = GameDeskOpenState::default();
        // Idle desktop -> stays closed.
        assert!(!st.evaluate_tick(true, None, |_| false, false));
        // Game 101 enters foreground -> auto-opens.
        assert!(st.evaluate_tick(true, Some(101), |p| p == 101, false));
        // User Alt+Tabs away while game 101 is still alive -> stays open (Scheme 1).
        assert!(st.evaluate_tick(true, None, |p| p == 101, false));
        // Game 101 exits -> auto-closes.
        assert!(!st.evaluate_tick(true, None, |_| false, false));

        // Game 202 starts -> auto-opens, then user manually closes via hotkey/tray.
        assert!(st.evaluate_tick(true, Some(202), |p| p == 202, false));
        st.on_manual_toggle(false);
        assert_eq!(st.manual_suppressed_pid, Some(202));
        // Remains suppressed while game 202 is running.
        assert!(!st.evaluate_tick(true, Some(202), |p| p == 202, false));
        // Once game 202 exits, a new game 303 auto-opens cleanly.
        assert!(!st.evaluate_tick(true, None, |_| false, false));
        assert!(st.evaluate_tick(true, Some(303), |p| p == 303, false));

        // When user already manually enabled Desktop Monitor in settings, auto-open stays inactive
        // so exiting the game never closes the user's monitor.
        let mut st2 = GameDeskOpenState::default();
        assert!(!st2.evaluate_tick(true, Some(404), |p| p == 404, true));
        assert!(!st2.evaluate_tick(true, None, |_| false, true));
    }
}
