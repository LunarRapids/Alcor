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
use alcor_media::lock_keys::{LlHotkey, LockKeysHook};
use alcor_media::smtc::{MediaCommand, SmtcController};
use alcor_replay::capability::{
    AdmissionResult, current_primary_device_name, probe_hardware_encoder_admission,
    probe_hardware_encoder_admission_for_device,
};
use alcor_replay::controller::{ReplayController, ReplayNotice};
use alcor_replay::{ReplayConfig, resolve_replay_tmp_dir};
use alcor_app::settings::{AlcorSettings, ReplayBatteryPolicy, ToastClickMode};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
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
pub(super) const WM_APP_SYNC_ALCOR_HOTKEYS: u32 = WM_APP + 0x41;

static REPLAY_ACTIVE: AtomicBool = AtomicBool::new(false);
static REPLAY_SUSPENDED_BY_POWER: AtomicBool = AtomicBool::new(false);
static REPLAY_SUSPENDED_BY_DC_POLICY: AtomicBool = AtomicBool::new(false);
/// Bitmask of Alcor global hotkeys that failed `RegisterHotKey` due to OS conflict:
/// bit 0 = ReplayToggle, bit 1 = ReplaySave, bit 2 = GamebarToggle, bit 3 = Screenshot.
static HOTKEY_CONFLICT_MASK: AtomicU8 = AtomicU8::new(0);

fn hotkey_conflict_bit(id: i32) -> u8 {
    match id {
        HOTKEY_REPLAY_TOGGLE => 1 << 0,
        HOTKEY_REPLAY_SAVE => 1 << 1,
        HOTKEY_GAMEBAR_TOGGLE => 1 << 2,
        HOTKEY_SCREENSHOT => 1 << 3,
        _ => 0,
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

pub fn is_replay_active() -> bool {
    REPLAY_ACTIVE.load(Ordering::Acquire)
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
    capture_mic: bool,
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
            capture_mic: s.capture_mic,
            buffer_mode: s.buffer_mode.clone(),
            memory_budget_mb: s.memory_budget_mb,
            disk_segment_secs: s.disk_segment_secs,
            target_monitor: s.target_monitor.clone(),
        }
    }
}

struct AlcorState {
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

    // Register WM_POWERBROADCAST display-off, lid-switch, and AC/DC notifications
    unsafe {
        let _ = RegisterPowerSettingNotification(
            windows::Win32::Foundation::HANDLE(main_hwnd.0),
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        let _ = RegisterPowerSettingNotification(
            windows::Win32::Foundation::HANDLE(main_hwnd.0),
            &GUID_LIDSWITCH_STATE_CHANGE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        let _ = RegisterPowerSettingNotification(
            windows::Win32::Foundation::HANDLE(main_hwnd.0),
            &GUID_ACDC_POWER_SOURCE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
    }
    let _ = alcor_core::qos::refresh_ac_power_status();
    crate::autostart::upgrade_legacy_run_if_needed(app);

    let settings = app.settings().get();
    let alcor = settings.alcor.clone();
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

    // Lock Keys + fullscreen-safe global hotkeys low-level hook
    let lock_suppress_fs = Arc::new(AtomicBool::new(alcor.lock_keys.suppress_in_fullscreen));
    let lock_enabled = Arc::new(AtomicBool::new(alcor.lock_keys.enabled));
    let popups_lock = popups.clone();
    let main_hwnd_raw = main_hwnd.0 as isize;
    let lock_hook = LockKeysHook::install(
        lock_enabled.clone(),
        lock_suppress_fs.clone(),
        Arc::new(move |ev| {
            popups_lock.show_lock_key(ev);
        }),
        Arc::new(move |hotkey_id| {
            if main_hwnd_raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(main_hwnd_raw as *mut _)),
                        WM_HOTKEY,
                        WPARAM(hotkey_id as usize),
                        LPARAM(0),
                    );
                }
            }
        }),
    )
    .ok();

    // Hardware Instant Replay controller with cold-start orphan segment sweep
    let tmp_dir = resolve_replay_tmp_dir(&alcor.replay.temp_dir);
    let popups_replay = popups.clone();
    let app_replay = app.clone();
    let replay = ReplayController::new(tmp_dir, move |notice| {
        match notice {
            ReplayNotice::Started { silent, .. } => {
                REPLAY_ACTIVE.store(true, Ordering::Release);
                persist_replay_enabled(&app_replay, true);
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                if !silent {
                    let rep_cfg = app_replay.settings().get().alcor.replay;
                    // Green indicator for "enabled"
                    popups_replay.show_status_at(
                        alcor_core::tr!("alcor.status.replayOn"),
                        StatusTone::Success,
                        rep_cfg.toast_duration_ms,
                        rep_cfg.toast_position,
                    );
                }
            }
            ReplayNotice::Stopped => {
                REPLAY_ACTIVE.store(false, Ordering::Release);
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                let rep_cfg = app_replay.settings().get().alcor.replay;
                // Red indicator for "disabled"
                popups_replay.show_status_at(
                    alcor_core::tr!("alcor.status.replayOff"),
                    StatusTone::Error,
                    rep_cfg.toast_duration_ms,
                    rep_cfg.toast_position,
                );
            }
            ReplayNotice::Saved(path) => {
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("replay.mp4");
                let rep_cfg = app_replay.settings().get().alcor.replay;
                let on_click = build_reveal_click_callback(&path, rep_cfg.toast_click_mode);
                popups_replay.show_status_clickable_at(
                    alcor_core::tr!("alcor.status.replaySaved", name = fname),
                    StatusTone::Info,
                    rep_cfg.toast_duration_ms,
                    rep_cfg.toast_position,
                    on_click,
                );
            }
            ReplayNotice::SaveError(msg) => {
                // Export failed while capture session stays running: do NOT mark REPLAY_ACTIVE false!
                popups_replay.show_status(msg, StatusTone::Info, 4000);
            }
            ReplayNotice::Error(msg) => {
                alcor_core::diagnostics::warn("instant replay", &msg);
                REPLAY_ACTIVE.store(false, Ordering::Release);
                super::sync_tray_badge();
                app_replay.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                popups_replay.show_status(msg, StatusTone::Info, 4500);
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
        smtc,
        media_widget,
        popups,
        lock_suppress_fs,
        lock_enabled,
        _lock_hook: Mutex::new(lock_hook),
        replay: Mutex::new(replay),
        active_replay_params: Mutex::new(None),
        cached_admission: Mutex::new(None),
    });

    if let Ok(mut lp) = LAST_PRIMARY_DEVICE.lock() {
        *lp = current_primary_device_name();
    }

    sync_hotkeys_on_main_thread(main_hwnd, app, false);
    alcor_rtss::sync_lifecycle(
        &alcor.rtss,
        alcor_core::qos::is_display_on(),
        LID_CLOSED.load(Ordering::Acquire),
    );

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
                if !app_boot.settings().get().alcor.replay.enabled || is_replay_active() {
                    return;
                }
                if LID_CLOSED.load(Ordering::Acquire) || !alcor_core::qos::is_display_on() {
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
    alcor_rtss::shutdown();
    if let Some(st) = STATE.get() {
        if let Ok(mut rep) = st.replay.lock() {
            // Silent stop preserves `alcor.replay.enabled` so Instant Replay auto-resumes on next boot!
            rep.stop_silent();
        }
        REPLAY_ACTIVE.store(false, Ordering::Release);
        st.media_widget.close();
        st.popups.close();
        if let Ok(mut hook) = st._lock_hook.lock() {
            *hook = None;
        }
    }
}

/// Applies updated `AlcorSettings` to live widgets, power policies, RTSS, and global hotkeys.
pub fn apply_settings(app: &Host, alcor: &AlcorSettings) {
    let prev_ac = LAST_EFFECTIVE_AC.load(Ordering::Acquire);
    apply_power_policy_atomics(alcor);
    let now_ac = alcor_core::qos::is_on_ac_power();
    LAST_EFFECTIVE_AC.store(now_ac, Ordering::Release);
    super::taskbar::set_interaction_prefs(
        alcor.taskbar_disable_hover_panel,
        alcor.taskbar_disable_left_click,
        alcor.taskbar_disable_right_click,
    );
    // Sync RTSS managed lifecycle immediately on settings changes.
    alcor_rtss::sync_lifecycle(
        &alcor.rtss,
        alcor_core::qos::is_display_on(),
        LID_CLOSED.load(Ordering::Acquire),
    );
    // Apply immediate Replay DC policy changes (e.g. user switched AlwaysAc / AlwaysDc / PauseAndRelease).
    if prev_ac != now_ac {
        handle_effective_power_transition(app, now_ac);
    } else if !now_ac
        && alcor.power.replay_battery_policy == ReplayBatteryPolicy::PauseAndRelease
        && is_replay_active()
    {
        pause_replay_for_dc_policy(app);
    } else if (now_ac
        || alcor.power.replay_battery_policy != ReplayBatteryPolicy::PauseAndRelease)
        && REPLAY_SUSPENDED_BY_DC_POLICY.load(Ordering::Acquire)
    {
        try_resume_replay_after_dc_policy(app);
    }
    if let Some(st) = STATE.get() {
        let is_light_tb = super::taskbar_light();
        let is_dark = super::dark(app.settings().get().theme);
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
        // If Instant Replay is currently active and the user changed a live recording parameter
        // (FPS, resolution, bitrate, HDR, duration, mic, buffer mode, or monitor), seamlessly
        // restart the session so the new settings take effect immediately.
        let next_params = ReplayLiveParams::from_settings(&alcor.replay);
        let (should_restart, preserve_device) = if is_replay_active() {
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
                if rep.is_active() {
                    rep.restart_with_config(cfg, preserve_device);
                    if let Ok(mut cur) = st.active_replay_params.lock() {
                        *cur = Some(next_params);
                    }
                }
            }
        }
    }
    if let Some(hwnd) = app.get_window("main").and_then(|w| w.hwnd().ok()) {
        // Marshal RegisterHotKey onto main_hwnd's owning UI thread: Win32 rejects
        // RegisterHotKey from worker threads with ERROR_WINDOW_OF_OTHER_THREAD (1408).
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_SYNC_ALCOR_HOTKEYS, WPARAM(1), LPARAM(0));
        }
    }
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

/// Forwarded from main_wndproc when Explorer finishes initializing or restarts (`TaskbarCreated`).
pub fn on_taskbar_created(app: &Host) {
    if let Some(hwnd) = app
        .get_window("main")
        .and_then(|window| window.hwnd().ok())
    {
        crate::platform::apply_window_icon(hwnd);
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
pub fn on_display_change(app: &Host) {
    if let Some(st) = STATE.get() {
        if let Ok(mut cached) = st.cached_admission.lock() {
            *cached = None;
        }
    }
    let generation = DISPLAY_CHANGE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let app_c = app.clone();
    std::thread::Builder::new()
        .name("alcor-display-check".into())
        .spawn(move || {
            // Debounce multi-message WM_DISPLAYCHANGE bursts while Windows settles topology.
            std::thread::sleep(std::time::Duration::from_millis(450));
            if DISPLAY_CHANGE_GEN.load(Ordering::Acquire) != generation {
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
                return;
            }

            // 1. Automatically turn off Desktop Monitor when the primary display changes.
            if app_c.settings().get().desktop_monitor.enabled {
                alcor_core::qos::set_gamebar_active(false);
                let unsaved = app_c.settings().change(|s| {
                    s.desktop_monitor.enabled = false;
                });
                let _ = app_c.settings().save(&unsaved);
                app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
            }

            // 2. If Instant Replay was active, silently restart recording from scratch on the
            //    new primary display (zero prompt popup).
            if !is_replay_active() {
                return;
            }
            let Some(st) = STATE.get() else { return };
            let already_on_new = st
                .replay
                .lock()
                .ok()
                .and_then(|rep| rep.captured_device_name())
                .is_some_and(|cur| cur.eq_ignore_ascii_case(&new_primary));
            if already_on_new {
                return;
            }

            match probe_hardware_encoder_admission_for_device(&new_primary) {
                AdmissionResult::Supported { .. } => {
                    let replay_settings = app_c.settings().get().alcor.replay;
                    let cfg = ReplayConfig::from(&replay_settings);
                    if let Ok(mut rep) = st.replay.lock() {
                        if rep.is_active() {
                            rep.switch_to_device(cfg, new_primary);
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
                    persist_replay_enabled(&app_c, false);
                    super::sync_tray_badge();
                    app_c.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                    st.popups.show_status(
                        format!("{adapter_name}: {reason}"),
                        StatusTone::Info,
                        4500,
                    );
                }
            }
        })
        .ok();
}

pub(super) fn sync_hotkeys_on_main_thread(main_hwnd: HWND, app: &Host, notify_conflict: bool) {
    let alcor = app.settings().get().alcor;
    let has_ll_hook = STATE
        .get()
        .and_then(|st| st._lock_hook.lock().ok().map(|g| g.is_some()))
        .unwrap_or(false);
    let mut ll_list = Vec::new();
    let mut conflict_mask: u8 = 0;
    let mut reg = |id: i32, combo: &str, name: &str| {
        unsafe {
            let _ = UnregisterHotKey(Some(main_hwnd), id);
        }
        let trimmed = combo.trim();
        if trimmed.is_empty() {
            return;
        }
        match parse_hotkey(trimmed) {
            Ok(acc) => {
                if has_ll_hook {
                    // Use ONLY our dedicated WH_KEYBOARD_LL hook with paired key-down + key-up
                    // suppression so games NEVER see an orphaned F10 key-up (which triggers
                    // SC_KEYMENU and temporarily stalls game keyboard input).
                    ll_list.push(LlHotkey {
                        id,
                        mods: acc.modifiers() & 0x0F,
                        vk: u16::from(acc.virtual_key()),
                        consume: true,
                    });
                    log::info!("alcor hotkey registered (LL): {name} = {trimmed}");
                } else {
                    let mods = HOT_KEY_MODIFIERS(acc.modifiers()) | MOD_NOREPEAT;
                    let res = unsafe {
                        RegisterHotKey(Some(main_hwnd), id, mods, u32::from(acc.virtual_key()))
                    };
                    match res {
                        Ok(()) => {
                            log::info!("alcor hotkey registered: {name} = {trimmed}");
                        }
                        Err(e) => {
                            conflict_mask |= hotkey_conflict_bit(id);
                            let code = (e.code().0 as u32) & 0xFFFF;
                            log::warn!(
                                "alcor hotkey RegisterHotKey failed: {name} = {trimmed} (code={code})"
                            );
                            if notify_conflict && code == ERROR_HOTKEY_ALREADY_REGISTERED.0 {
                                if let Some(st) = STATE.get() {
                                    st.popups.show_status(
                                        alcor_core::tr!("alcor.status.hotkeyBusy", key = trimmed),
                                        StatusTone::Info,
                                        3000,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => {
                log::warn!("alcor hotkey parse failed: {name} = {trimmed} ({e:?})");
            }
        }
    };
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
        if let Ok(hook_guard) = st._lock_hook.lock() {
            if let Some(ref hook) = *hook_guard {
                hook.set_hotkeys(ll_list);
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
    persist_replay_enabled(app, now_active);
    super::sync_tray_badge();
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
}

pub fn save_replay(app: &Host) {
    let Some(st) = STATE.get() else { return };
    let replay_cfg = app.settings().get().alcor.replay;
    if let Ok(rep) = st.replay.lock() {
        rep.save_replay_with_archive(&replay_cfg.export_dir, replay_cfg.organize_by_app);
    }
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
    alcor_screenshot::capture_async(sc, move |res| match res {
        Ok(path) => {
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("screenshot.png");
            let on_click = build_reveal_click_callback(&path, click_mode);
            popups.show_status_clickable_at(
                alcor_core::tr!("alcor.status.screenshotSaved", name = fname),
                StatusTone::Success,
                toast_dur,
                toast_pos,
                on_click,
            );
        }
        Err(err) => {
            alcor_core::diagnostics::warn("quick screenshot", &err);
            popups.show_status_at(
                alcor_core::tr!("alcor.status.screenshotFailed"),
                StatusTone::Error,
                toast_dur.max(2000),
                toast_pos,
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

pub fn toggle_gamebar(app: &Host) {
    let next_enabled = !app.settings().get().desktop_monitor.enabled;
    let unsaved = app.settings().change(move |s| {
        s.desktop_monitor.enabled = next_enabled;
    });
    let _ = app.settings().save(&unsaved);
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    if let Some(st) = STATE.get() {
        let alcor_cfg = app.settings().get().alcor;
        st.popups.show_status_at(
            if next_enabled {
                alcor_core::tr!("alcor.status.desktopOn")
            } else {
                alcor_core::tr!("alcor.status.desktopOff")
            },
            // Green for enabled, Red for disabled
            if next_enabled {
                StatusTone::Success
            } else {
                StatusTone::Error
            },
            alcor_cfg.desktop_toast_duration_ms,
            alcor_cfg.desktop_toast_position,
        );
    }
}

/// Handles `WM_HOTKEY` dispatched from the main window (either Win32 `RegisterHotKey`
/// or our fullscreen-safe `WH_KEYBOARD_LL` hook); deduplicates within 300ms per ID.
pub fn handle_hotkey(app: &Host, id: i32) -> bool {
    if !matches!(
        id,
        HOTKEY_REPLAY_TOGGLE | HOTKEY_REPLAY_SAVE | HOTKEY_GAMEBAR_TOGGLE | HOTKEY_SCREENSHOT
    ) {
        return false;
    }
    static LAST_FIRED: Mutex<[(i32, Option<std::time::Instant>); 4]> = Mutex::new([
        (HOTKEY_REPLAY_TOGGLE, None),
        (HOTKEY_REPLAY_SAVE, None),
        (HOTKEY_GAMEBAR_TOGGLE, None),
        (HOTKEY_SCREENSHOT, None),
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
    match id {
        HOTKEY_REPLAY_TOGGLE => {
            toggle_replay(app);
            true
        }
        HOTKEY_REPLAY_SAVE => {
            save_replay(app);
            true
        }
        HOTKEY_GAMEBAR_TOGGLE => {
            toggle_gamebar(app);
            true
        }
        HOTKEY_SCREENSHOT => {
            take_screenshot(app);
            true
        }
        _ => false,
    }
}

fn suspend_replay_for_power(app: &Host) {
    POWER_RESUME_GEN.fetch_add(1, Ordering::AcqRel);
    // Also stop ETW FPS capture while lid is closed / display is off / suspended
    std::thread::spawn(|| {
        let _ = alcor_service::request_fps_control(false, None);
    });
    if !is_replay_active() {
        return;
    }
    let Some(st) = STATE.get() else { return };
    if let Ok(mut rep) = st.replay.lock() {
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

fn try_resume_replay_after_power(app: &Host) {
    if LID_CLOSED.load(Ordering::Acquire) || !alcor_core::qos::is_display_on() {
        return;
    }
    if !REPLAY_SUSPENDED_BY_POWER.swap(false, Ordering::AcqRel) {
        return;
    }
    if is_replay_active() {
        return;
    }
    let generation = POWER_RESUME_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let app_c = app.clone();
    std::thread::Builder::new()
        .name("alcor-replay-resume".into())
        .spawn(move || {
            // Brief settle wait so DXGI output modes finish restoring after lid-open / wake
            std::thread::sleep(std::time::Duration::from_millis(650));
            if POWER_RESUME_GEN.load(Ordering::Acquire) != generation
                || LID_CLOSED.load(Ordering::Acquire)
                || !alcor_core::qos::is_display_on()
                || is_replay_active()
            {
                return;
            }
            let Some(st) = STATE.get() else { return };
            let replay_settings = app_c.settings().get().alcor.replay;
            let live_params = ReplayLiveParams::from_settings(&replay_settings);
            let cfg = ReplayConfig::from(&replay_settings);
            let started = if let Ok(mut rep) = st.replay.lock() {
                if !rep.is_active() {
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

/// Handles `WM_POWERBROADCAST` events (`PBT_POWERSETTINGCHANGE`, `PBT_APMSUSPEND`,
/// `PBT_APMRESUMEAUTOMATIC`, `PBT_APMRESUMESUSPEND`) on the main window.
pub fn handle_power_broadcast_event(app: &Host, event: u32, lparam: isize) {
    match event {
        PBT_APMSUSPEND => {
            alcor_core::qos::set_display_on(false);
            suspend_replay_for_power(app);
            alcor_rtss::sync_lifecycle(&app.settings().get().alcor.rtss, false, true);
        }
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
            if !LID_CLOSED.load(Ordering::Acquire) {
                alcor_core::qos::set_display_on(true);
                let _ = alcor_core::qos::refresh_ac_power_status();
                app.app().sampler.send(crate::sampler::Control::Refresh);
                if let Some(st) = STATE.get() {
                    st.media_widget.notify_media_changed();
                }
                try_resume_replay_after_power(app);
                alcor_rtss::sync_lifecycle(&app.settings().get().alcor.rtss, true, false);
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
                    if closed {
                        suspend_replay_for_power(app);
                    } else {
                        app.app().sampler.send(crate::sampler::Control::Refresh);
                        try_resume_replay_after_power(app);
                    }
                    alcor_rtss::sync_lifecycle(
                        &app.settings().get().alcor.rtss,
                        alcor_core::qos::is_display_on(),
                        closed,
                    );
                } else if pbs.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && pbs.DataLength >= 4 {
                    let state = *(pbs.Data.as_ptr() as *const u32);
                    // 0 = display off, 1 = on, 2 = dimmed
                    let now_on = state != 0;
                    let was_on = alcor_core::qos::is_display_on();
                    alcor_core::qos::set_display_on(now_on);
                    if !now_on {
                        suspend_replay_for_power(app);
                    } else {
                        if !was_on {
                            app.app().sampler.send(crate::sampler::Control::Refresh);
                            if let Some(st) = STATE.get() {
                                st.media_widget.notify_media_changed();
                            }
                        }
                        try_resume_replay_after_power(app);
                    }
                    alcor_rtss::sync_lifecycle(
                        &app.settings().get().alcor.rtss,
                        now_on,
                        LID_CLOSED.load(Ordering::Acquire),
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
                            if ACDC_DEBOUNCE_GEN.load(Ordering::Acquire) != gen_id {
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
    alcor_rtss::sync_lifecycle(
        &alcor.rtss,
        alcor_core::qos::is_display_on(),
        LID_CLOSED.load(Ordering::Acquire),
    );
    app.app().sampler.send(crate::sampler::Control::Refresh);
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);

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
    if !REPLAY_SUSPENDED_BY_DC_POLICY.swap(false, Ordering::AcqRel) {
        return;
    }
    if LID_CLOSED.load(Ordering::Acquire)
        || !alcor_core::qos::is_display_on()
        || is_replay_active()
    {
        return;
    }
    let replay_settings = app.settings().get().alcor.replay;
    if !replay_settings.enabled {
        return;
    }
    let Some(st) = STATE.get() else { return };
    let live_params = ReplayLiveParams::from_settings(&replay_settings);
    let cfg = ReplayConfig::from(&replay_settings);
    let started = if let Ok(mut rep) = st.replay.lock() {
        if !rep.is_active() {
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
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
        log::info!("Instant Replay auto-resumed after switching back to AC policy");
    }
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

    // Always-topmost Win11 Acrylic interactive popup with directly clickable actions
    // (works immediately without AUMID registration, visible over fullscreen, zero duplicate toast).
    let app_sup = app.clone();
    let app_stop = app.clone();
    st.popups.show_status_with_actions(
        alcor_core::tr!("alcor.status.batteryReplay"),
        StatusTone::Info,
        12_000,
        vec![
            PopupAction {
                label: alcor_core::tr!("alcor.status.stopReplayBtn"),
                primary: true,
                on_click: Arc::new(move || {
                    REPLAY_SUSPENDED_BY_POWER.store(false, Ordering::Release);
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
