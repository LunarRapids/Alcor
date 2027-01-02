use std::collections::HashMap;

use alcor_app::commands as app_commands;
use alcor_core::rules::{ProcessRule, RuleStats};
use alcor_service::ServiceStatus;

use super::{HostShellPort, ServicePrivilegeRouter};
use crate::AppState;
use crate::autostart;
use crate::hotkey::HotkeyError;
use crate::native_runtime::{Host, HostEvent};
use crate::settings::{
    DesktopMonitorPatch, GraphicsAdapter, HostGraphicsPort, Language, SettingsView,
    TaskbarMonitorPatch, Theme, ThresholdsPatch, TrayPatch, Unsaved, graphics_adapter_log,
};
use crate::shell::hotkey::{HotkeyChange, HotkeyFinish};

pub(super) fn settings_view(app: &Host) -> SettingsView {
    settings_view_with(app, false)
}

fn settings_view_with(app: &Host, refresh_gpus: bool) -> SettingsView {
    let store = app.settings();
    let mut settings = store.get();
    if store.unread() {
        settings.history = false;
        settings.hotkey_enabled = false;
        settings.update_check = false;
    }
    SettingsView {
        settings,
        autostart: autostart::enabled(&app.package_info().name),
        hotkey_error: crate::shell::hotkey::error(app),
        default_hotkey: crate::settings::DEFAULT_HOTKEY,
        graphics_adapters: crate::settings::list_graphics_adapters(refresh_gpus),
        unread: store.unread(),
    }
}

pub fn get_settings(app: &Host) -> SettingsView {
    settings_view_with(app, true)
}

pub fn privileged_service_status() -> Result<ServiceStatus, String> {
    alcor_service::status().map_err(|issue| crate::errors::format_service_issue(&issue))
}

pub fn manage_privileged_service(
    state: &AppState,
    action: alcor_service::ManageServiceAction,
) -> Result<ServiceStatus, String> {
    let status = alcor_service::manage(action)
        .inspect_err(|issue| {
            log::warn!(
                "privileged service {} failed: {}",
                alcor_core::diagnostics::action(action.as_str()),
                issue.diagnostic()
            );
        })
        .map_err(|issue| crate::errors::format_service_issue(&issue))?;
    if matches!(
        action,
        alcor_service::ManageServiceAction::Start | alcor_service::ManageServiceAction::Install
    ) {
        state.sampler.send(crate::sampler::Control::Refresh);
    }
    Ok(status)
}

/// Switches the language at once; the change is returned to save off the
/// interface thread ([`save_change`]).
pub fn set_language(app: &Host, language: Language) -> (SettingsView, Unsaved) {
    let unsaved =
        app_commands::set_language(app.settings(), &HostShellPort(Some(app)), language, |loc| {
            crate::catalog::set_locale(loc);
        });
    crate::shell::alcor_runtime::sync_theme(app);
    (settings_view(app), unsaved)
}

/// Switches the theme at once; the change is returned to save off the
/// interface thread ([`save_change`]).
pub fn set_theme(app: &Host, theme: Theme) -> (SettingsView, Unsaved) {
    let unsaved = app_commands::set_theme(app.settings(), &HostShellPort(Some(app)), theme);
    crate::shell::alcor_runtime::sync_theme(app);
    (settings_view(app), unsaved)
}

/// Saves a change the interface thread made, off that thread. A failure
/// reaches the interface as the failure of `command`, the command that made
/// the change (`HostEvent::SettingsNotSaved`); the change stays in effect,
/// and the next save writes it.
pub fn save_change(app: &Host, unsaved: &Unsaved, command: &'static str) {
    if let Err(error) = app.settings().save(unsaved) {
        app.emit(HostEvent::SettingsNotSaved {
            command,
            error: alcor_core::os_message::io_error(&error),
        });
    }
}

/// The administrator start's state, for settings and onboarding.
pub fn administrator_status(app: &Host) -> alcor_service::admin::Status {
    crate::admin::status(app)
}

/// Turns the administrator start on or off (`admin::set_mode`).
pub fn set_administrator_mode(
    app: &Host,
    enabled: bool,
    defer: bool,
    repair: Option<bool>,
) -> Result<alcor_service::admin::Status, String> {
    crate::admin::set_mode(app, enabled, defer, repair)
}

/// Applies a deferred administrator start change.
pub fn apply_administrator_mode(app: &Host) -> Result<(), String> {
    crate::admin::apply_mode(app)
}

/// Records that the onboarding of `version` was completed or skipped.
pub fn complete_onboarding(app: &Host, version: u32) -> Result<SettingsView, String> {
    app_commands::complete_onboarding(app.settings(), version)?;
    Ok(settings_view(app))
}

/// Whether the first start of a new version shows what it changed.
pub fn set_whats_new(app: &Host, enabled: bool) -> Result<SettingsView, String> {
    app_commands::set_whats_new(app.settings(), enabled)?;
    Ok(settings_view(app))
}

/// Whether a Windows notification says that an update waits.
pub fn set_update_notify(app: &Host, enabled: bool) -> Result<SettingsView, String> {
    app_commands::set_update_notify(app.settings(), enabled)?;
    Ok(settings_view(app))
}

/// Draws the interface with the graphics card or, turned off, with the
/// system's software rasterizer. The open windows change renderer in place.
pub fn set_hardware_acceleration(app: &Host, enabled: bool) -> Result<SettingsView, String> {
    app_commands::set_hardware_acceleration(app.settings(), &HostGraphicsPort, enabled)?;
    Ok(settings_view_with(app, true))
}

/// Selects which hardware graphics adapter draws the interface while hardware
/// acceleration on. The open windows move to the selected adapter in place.
pub fn set_graphics_adapter(app: &Host, adapter: GraphicsAdapter) -> Result<SettingsView, String> {
    let log_id = graphics_adapter_log(&adapter);
    app_commands::set_graphics_adapter(app.settings(), &HostGraphicsPort, adapter, &log_id)?;
    Ok(settings_view_with(app, true))
}

/// Records that the first start of this version has been dealt with, so what
/// it changed does not show again.
pub fn note_version_seen(app: &Host) -> Result<SettingsView, String> {
    app_commands::note_version_seen(app.settings(), env!("CARGO_PKG_VERSION"))?;
    Ok(settings_view(app))
}

pub fn set_close_to_tray(app: &Host, value: bool) -> Result<SettingsView, String> {
    app_commands::set_close_to_tray(app.settings(), value)?;
    Ok(settings_view(app))
}

/// Turns AI access on or off: the pipe opens or closes at once.
pub fn set_ai_access(app: &Host, value: bool) -> Result<SettingsView, String> {
    app_commands::set_ai_access(app.settings(), value, |on| {
        crate::automation::apply(app, on)
    })?;
    Ok(settings_view(app))
}

pub fn ai_access_status(app: &Host) -> alcor_app::automation::AccessStatus {
    crate::automation::status(app)
}

/// The tray icon's look, metric, hover card and what a right click opens; each
/// one given changes, and the icon follows at once.
pub fn set_tray(app: &Host, patch: TrayPatch) -> Result<SettingsView, String> {
    app_commands::set_tray_patch(app.settings(), &HostShellPort(Some(app)), patch)?;
    Ok(settings_view(app))
}

/// The desktop monitor's settings; each one given changes. The interface
/// shows, hides or rearranges the monitor's window from the settings
/// returned.
pub fn set_desktop_monitor(app: &Host, patch: DesktopMonitorPatch) -> Result<SettingsView, String> {
    let opacity_changed = patch.opacity.is_some();
    let enabled_changed = patch.enabled;
    // Update game auto-open state BEFORE writing settings to disk so the
    // background game watcher cannot observe `enabled == false` mid-save and
    // immediately re-open Desktop Monitor.
    if let Some(enabled) = enabled_changed {
        crate::shell::alcor_runtime::on_manual_desk_toggle(enabled);
    }
    app_commands::set_desktop_monitor(app.settings(), patch)?;
    if enabled_changed.is_some() {
        crate::shell::alcor_runtime::notify_game_auto();
    }
    if opacity_changed {
        let unsaved = app.settings().change(|s| {
            s.sync_active_desk_preset_from_live();
        });
        let _ = app.settings().save(&unsaved);
    }
    Ok(settings_view(app))
}

/// The taskbar monitor's settings; each one given changes, and the monitor
/// follows at once. Changing its taskbar side automatically moves the taskbar
/// media player to the opposite side so the two widgets never collide.
pub fn set_taskbar_monitor(app: &Host, patch: TaskbarMonitorPatch) -> Result<SettingsView, String> {
    if patch.place.is_some() || patch.display.is_some() {
        let unsaved = app.settings().change(move |s| {
            patch.clone().apply(&mut s.taskbar_monitor);
            let monitor_place = s
                .taskbar_monitor
                .place
                .unwrap_or_else(|| crate::shell::taskbar_usual_place(&s.taskbar_monitor.display));
            if alcor_app::settings::same_taskbar_display(
                &s.taskbar_monitor.display,
                &s.alcor.media.display,
            ) && s.alcor.media.place == monitor_place
            {
                s.alcor.media.place = alcor_app::settings::opposite_taskbar_place(monitor_place);
            }
        });
        app.settings()
            .save(&unsaved)
            .map_err(|e| alcor_core::os_message::io_error(&e))?;
        let updated = app.settings().get();
        // Update media widget first so its old occupied span is cleared immediately
        // before Taskbar Monitor lays out on the vacated side.
        crate::shell::alcor_runtime::apply_settings(app, &updated.alcor);
        crate::shell::apply_taskbar_monitor(app, &updated.taskbar_monitor);
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
        return Ok(settings_view(app));
    }
    app_commands::set_taskbar_monitor(app.settings(), &HostShellPort(Some(app)), patch)?;
    Ok(settings_view(app))
}

/// The limits that colour the monitors' readings and the tray icon. The
/// interface colours the monitors from the settings returned; the tray
/// icon follows with its next sample.
pub fn set_thresholds(app: &Host, patch: ThresholdsPatch) -> Result<SettingsView, String> {
    app_commands::set_thresholds(app.settings(), patch)?;
    crate::shell::apply_thresholds(&app.settings().get().thresholds);
    Ok(settings_view(app))
}

/// How often to sample while minimized and while in the tray, ms; takes
/// effect at once.
pub fn set_background_intervals(
    app: &Host,
    minimized: u64,
    tray: u64,
) -> Result<SettingsView, String> {
    app_commands::set_background_intervals(app.settings(), &app.app().sampler, minimized, tray)?;
    Ok(settings_view(app))
}

/// Replaces the show/hide hotkey and turns it on: registers it, and leaves
/// the change to save off the interface thread and then to complete on it
/// ([`finish_hotkey`]). On failure the old one stays.
pub fn set_hotkey(app: &Host, hotkey: String) -> Result<HotkeyChange, HotkeyError> {
    crate::shell::hotkey::set(app, &hotkey)
}

/// Turns the hotkey on or off, keeping the combination; completed as
/// [`set_hotkey`].
pub fn set_hotkey_enabled(app: &Host, enabled: bool) -> Result<HotkeyChange, HotkeyError> {
    crate::shell::hotkey::set_enabled(app, enabled)
}

/// Completes a hotkey change on the interface thread once its save is over:
/// the settings it answers with, or why it failed, and the change back
/// that a failure made, to save in turn.
pub fn finish_hotkey(
    app: &Host,
    finish: HotkeyFinish,
    saved: std::io::Result<()>,
) -> (Result<SettingsView, HotkeyError>, Option<Unsaved>) {
    let (result, undo) = finish.run(app, saved);
    (result.map(|()| settings_view(app)), undo)
}

/// Frees the hotkey while the settings page records a new one.
pub fn suspend_hotkey(app: &Host) {
    crate::shell::hotkey::suspend(app);
}

/// Registers the saved hotkey again: after recording, or to retry one that
/// another program held.
pub fn resume_hotkey(app: &Host) -> SettingsView {
    crate::shell::hotkey::resume(app);
    settings_view(app)
}

pub fn set_autostart(app: &Host, enabled: bool) -> Result<SettingsView, String> {
    let product = &app.package_info().name;
    if !enabled {
        autostart::disable(product)?;
    } else if let Some(path) = alcor_service::admin::launcher(&app.config().identifier) {
        autostart::enable_admin(app, &path)?;
    } else if autostart::running_as_copy() {
        // Enabling as usual would name this copy of the task manager replacement.
        autostart::enable_installed(product)?;
    } else {
        autostart::enable_current(product)?;
    }
    Ok(settings_view(app))
}

/// Replaces the process rules and applies them to running processes at once.
pub fn set_rules(app: &Host, rules: Vec<ProcessRule>) -> Result<SettingsView, String> {
    app_commands::set_rules(app.settings(), &app.app().sampler, rules, |rules| {
        app.app().rules.set_rules(rules);
    })?;
    Ok(settings_view(app))
}

pub fn rule_stats(state: &AppState) -> HashMap<String, RuleStats> {
    state.rules.stats()
}

/// The explicit switch action may request UAC; startup never does. Persist
/// only after the driver is ready, so cancellation/failure leaves it off.
/// `replace`: the user agreed to replace a PawnIO registration other software
/// made, after a replaceable failure.
pub fn set_kernel_sensors(
    app: &Host,
    enabled: bool,
    replace: bool,
) -> Result<SettingsView, alcor_app::ports::KernelSensorError> {
    app_commands::set_kernel_sensors(
        app.settings(),
        &app.app().sampler,
        &ServicePrivilegeRouter,
        enabled,
        replace,
    )?;
    Ok(settings_view(app))
}

pub fn set_alcor_settings(
    app: &Host,
    alcor: crate::settings::AlcorSettings,
) -> Result<SettingsView, String> {
    let prev_tb_place = app.settings().get().taskbar_monitor.place;
    let alcor_clone = alcor.clone();
    let manual_preset_or_mode_change =
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let manual_flag = manual_preset_or_mode_change.clone();
    let unsaved = app.settings().change(move |s| {
        let prev_active = s.alcor.desktop_active_preset_id.clone();
        let prev_min_mode = s.alcor.desktop_minimal_mode;
        let prev_min_form = s.alcor.desktop_minimal_form;
        let prev_min_grid_active = s.alcor.desktop_minimal_grid_active_preset_id.clone();
        let prev_min_strip_active = s.alcor.desktop_minimal_strip_active_preset_id.clone();
        let prev_min_active = s.alcor.active_minimal_preset_id(prev_min_form).to_owned();
        let prev_min_grid = (
            s.alcor.desktop_minimal_modules.clone(),
            s.alcor.desktop_minimal_font_scale_pct,
            s.alcor.desktop_minimal_section_gap,
            s.alcor.desktop_minimal_opacity,
            s.alcor.desktop_minimal_transparent,
            s.alcor.desktop_minimal_text_shadow,
            s.alcor.desktop_minimal_bg_theme.clone(),
        );
        let prev_min_strip = (
            s.alcor.desktop_minimal_strip_groups.clone(),
            s.alcor.desktop_minimal_strip_separator,
            s.alcor.desktop_minimal_strip_font_scale_pct,
            s.alcor.desktop_minimal_strip_section_gap,
            s.alcor.desktop_minimal_strip_opacity,
            s.alcor.desktop_minimal_strip_transparent,
            s.alcor.desktop_minimal_strip_text_shadow,
            s.alcor.desktop_minimal_strip_bg_theme.clone(),
        );
        s.alcor = alcor_clone.clone();
        // Rule 1: keep Taskbar Monitor on the opposite side of Taskbar Media Player only
        // when both are docked on the same display; across separate displays they stay independent.
        let monitor_place = s
            .taskbar_monitor
            .place
            .unwrap_or_else(|| crate::shell::taskbar_usual_place(&s.taskbar_monitor.display));
        if alcor_app::settings::same_taskbar_display(
            &s.taskbar_monitor.display,
            &s.alcor.media.display,
        ) && monitor_place == s.alcor.media.place
        {
            s.taskbar_monitor.place = Some(alcor_app::settings::opposite_taskbar_place(
                s.alcor.media.place,
            ));
        }
        s.alcor.game_rules.whitelist =
            alcor_core::game_detect::normalize_exe_list(&s.alcor.game_rules.whitelist);
        s.alcor.game_rules.blacklist =
            alcor_core::game_detect::normalize_exe_list(&s.alcor.game_rules.blacklist);
        s.ensure_desktop_presets();
        if s.alcor.desktop_active_preset_id == prev_active {
            s.sync_active_desk_preset_from_live();
        } else {
            let active_id = s.alcor.desktop_active_preset_id.clone();
            let _ = s.apply_desktop_preset(&active_id);
        }
        s.ensure_minimal_desktop_presets();
        let target_form = s.alcor.desktop_minimal_form;
        let next_form_active = s.alcor.active_minimal_preset_id(target_form).to_owned();
        let prev_target_active = match target_form {
            alcor_app::settings::MinimalLayoutForm::Grid => prev_min_grid_active.as_str(),
            alcor_app::settings::MinimalLayoutForm::Strip => prev_min_strip_active.as_str(),
        };
        if target_form != prev_min_form {
            let live_unchanged = (
                &s.alcor.desktop_minimal_modules,
                s.alcor.desktop_minimal_font_scale_pct,
                s.alcor.desktop_minimal_section_gap,
                s.alcor.desktop_minimal_opacity,
                s.alcor.desktop_minimal_transparent,
                s.alcor.desktop_minimal_text_shadow,
                &s.alcor.desktop_minimal_bg_theme,
            ) == (
                &prev_min_grid.0,
                prev_min_grid.1,
                prev_min_grid.2,
                prev_min_grid.3,
                prev_min_grid.4,
                prev_min_grid.5,
                &prev_min_grid.6,
            ) && (
                &s.alcor.desktop_minimal_strip_groups,
                s.alcor.desktop_minimal_strip_separator,
                s.alcor.desktop_minimal_strip_font_scale_pct,
                s.alcor.desktop_minimal_strip_section_gap,
                s.alcor.desktop_minimal_strip_opacity,
                s.alcor.desktop_minimal_strip_transparent,
                s.alcor.desktop_minimal_strip_text_shadow,
                &s.alcor.desktop_minimal_strip_bg_theme,
            ) == (
                &prev_min_strip.0,
                prev_min_strip.1,
                prev_min_strip.2,
                prev_min_strip.3,
                prev_min_strip.4,
                prev_min_strip.5,
                prev_min_strip.6,
                &prev_min_strip.7,
            );
            if live_unchanged {
                let _ = s.apply_minimal_desktop_preset(&next_form_active);
            } else {
                s.sync_active_minimal_preset_from_live();
            }
        } else if next_form_active != prev_target_active {
            let _ = s.apply_minimal_desktop_preset(&next_form_active);
        } else {
            s.sync_active_minimal_preset_from_live();
        }
        s.ensure_auto_switch_preset_refs();
        let final_min_active = s
            .alcor
            .active_minimal_preset_id(s.alcor.desktop_minimal_form);
        if s.alcor.desktop_active_preset_id != prev_active
            || final_min_active != prev_min_active
            || s.alcor.desktop_minimal_mode != prev_min_mode
            || s.alcor.desktop_minimal_form != prev_min_form
        {
            manual_flag.store(true, std::sync::atomic::Ordering::Release);
        }
    });
    if manual_preset_or_mode_change.load(std::sync::atomic::Ordering::Acquire) {
        crate::shell::alcor_runtime::clear_runtime_desk_preset_override();
    }
    app.settings()
        .save(&unsaved)
        .map_err(|e| alcor_core::os_message::io_error(&e))?;
    let updated = app.settings().get();
    crate::shell::apply_thresholds_enabled(updated.alcor.thresholds_enabled);
    crate::shell::alcor_runtime::apply_settings(app, &updated.alcor);
    if updated.taskbar_monitor.place != prev_tb_place {
        crate::shell::apply_taskbar_monitor(app, &updated.taskbar_monitor);
    }
    Ok(settings_view(app))
}

pub fn alcor_toggle_replay(app: &Host) -> SettingsView {
    crate::shell::alcor_runtime::toggle_replay(app);
    settings_view(app)
}

pub fn alcor_save_replay(app: &Host) {
    crate::shell::alcor_runtime::save_replay(app);
}

pub fn alcor_toggle_record(app: &Host) -> SettingsView {
    crate::shell::alcor_runtime::toggle_record(app);
    settings_view(app)
}

pub fn alcor_toggle_record_pause(app: &Host) {
    crate::shell::alcor_runtime::toggle_record_pause(app);
}

pub fn alcor_take_screenshot(app: &Host) {
    crate::shell::alcor_runtime::take_screenshot(app);
}

pub fn alcor_cycle_desk_preset(app: &Host) {
    crate::shell::alcor_runtime::cycle_desk_preset(app);
}

pub fn alcor_pick_replay_dir(app: &Host, is_temp: bool) -> Result<SettingsView, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static PICK_DIR_ACTIVE: AtomicBool = AtomicBool::new(false);
    if PICK_DIR_ACTIVE.swap(true, Ordering::AcqRel) {
        return Ok(settings_view(app));
    }
    struct ResetGuard;
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            PICK_DIR_ACTIVE.store(false, Ordering::Release);
        }
    }
    let _reset = ResetGuard;

    let title = if is_temp {
        alcor_core::tr!("host.pickReplayTemp")
    } else {
        alcor_core::tr!("host.pickReplayExport")
    };
    if let Some(path_str) = super::pick_folder_win32(&title) {
        let unsaved = app.settings().change(move |s| {
            if is_temp {
                s.alcor.replay.temp_dir = path_str.clone();
            } else {
                s.alcor.replay.export_dir = path_str.clone();
            }
        });
        app.settings()
            .save(&unsaved)
            .map_err(|e| alcor_core::os_message::io_error(&e))?;
        let alcor = app.settings().get().alcor;
        crate::shell::alcor_runtime::apply_settings(app, &alcor);
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    }
    Ok(settings_view(app))
}

pub fn alcor_pick_screenshot_dir(app: &Host) -> Result<SettingsView, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static PICK_SHOT_DIR_ACTIVE: AtomicBool = AtomicBool::new(false);
    if PICK_SHOT_DIR_ACTIVE.swap(true, Ordering::AcqRel) {
        return Ok(settings_view(app));
    }
    struct ResetGuard;
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            PICK_SHOT_DIR_ACTIVE.store(false, Ordering::Release);
        }
    }
    let _reset = ResetGuard;

    let title = alcor_core::tr!("host.pickScreenshotDir");
    if let Some(path_str) = super::pick_folder_win32(&title) {
        let unsaved = app.settings().change(move |s| {
            s.alcor.screenshot.save_dir = path_str.clone();
        });
        app.settings()
            .save(&unsaved)
            .map_err(|e| alcor_core::os_message::io_error(&e))?;
        let alcor = app.settings().get().alcor;
        crate::shell::alcor_runtime::apply_settings(app, &alcor);
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    }
    Ok(settings_view(app))
}

pub fn alcor_pick_rtss_exe(app: &Host) -> Result<SettingsView, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static PICK_RTSS_ACTIVE: AtomicBool = AtomicBool::new(false);
    if PICK_RTSS_ACTIVE.swap(true, Ordering::AcqRel) {
        return Ok(settings_view(app));
    }
    struct ResetGuard;
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            PICK_RTSS_ACTIVE.store(false, Ordering::Release);
        }
    }
    let _reset = ResetGuard;

    let title = alcor_core::tr!("host.pickRtssExe");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .add_filter("RTSS.exe", &["exe"]);
    let main = app.hwnd().map_or(0, |h| h.0 as isize);
    let picked = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::File,
    )
    .map(|p| p.to_string_lossy().into_owned());
    if let Some(path_str) = picked {
        crate::shell::alcor_rtss::reset_uac_cancelled();
        let unsaved = app.settings().change(move |s| {
            s.alcor.rtss.exe_path = path_str.clone();
        });
        app.settings()
            .save(&unsaved)
            .map_err(|e| alcor_core::os_message::io_error(&e))?;
        let alcor = app.settings().get().alcor;
        crate::shell::alcor_runtime::apply_settings(app, &alcor);
        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    }
    Ok(settings_view(app))
}

pub fn alcor_resize_desktop(
    app: &Host,
    left_ratio_pct: Option<u8>,
    custom_width: Option<f32>,
    custom_height: Option<f32>,
) -> Result<SettingsView, String> {
    let unsaved = app.settings().change(move |s| {
        if let Some(r) = left_ratio_pct {
            s.alcor.desktop_left_ratio_pct = r.clamp(30, 72);
        }
        if let Some(w) = custom_width {
            s.alcor.desktop_custom_width = Some(w.clamp(280.0, 960.0));
        }
        if let Some(h) = custom_height {
            s.alcor.desktop_custom_height = Some(h.clamp(160.0, 820.0));
        }
    });
    app.settings()
        .save(&unsaved)
        .map_err(|e| alcor_core::os_message::io_error(&e))?;
    Ok(settings_view(app))
}

pub fn alcor_open_dir(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(alcor_core::tr!("host.fileMissing"));
    }
    super::open_folder(std::path::Path::new(trimmed))
}

pub fn alcor_apply_desk_preset(app: &Host, id: &str) -> Result<SettingsView, String> {
    crate::shell::alcor_runtime::clear_runtime_desk_preset_override();
    let target_id = id.to_owned();
    let unsaved = app.settings().change(move |s| {
        s.ensure_desktop_presets();
        let _ = s.apply_desktop_preset(&target_id);
    });
    app.settings()
        .save(&unsaved)
        .map_err(|e| alcor_core::os_message::io_error(&e))?;
    let updated_alcor = app.settings().get().alcor;
    crate::shell::alcor_runtime::apply_settings(app, &updated_alcor);
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    Ok(settings_view(app))
}

pub fn alcor_export_desk_preset(app: &Host, id: &str, default_name: &str) -> Result<(), String> {
    let settings = app.settings().get();
    let Some(json) = settings.export_desktop_preset_json(id, default_name) else {
        return Err(alcor_core::tr!("host.fileMissing"));
    };
    let suggested_name = settings
        .alcor
        .desktop_presets
        .iter()
        .find(|p| p.id == id)
        .map(|p| {
            let base = if p.name.trim().is_empty() {
                default_name
            } else {
                p.name.trim()
            };
            format!("{}.json", alcor_app::settings::sanitize_folder_name(base))
        })
        .unwrap_or_else(|| "alcor-preset.json".into());
    let title = alcor_core::tr!("components.alcor.presets.exportDialogTitle");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .add_filter("JSON", &["json"])
        .set_file_name(&suggested_name);
    let main = app.hwnd().map_or(0, |h| h.0 as isize);
    if let Some(dest) = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::Save,
    ) {
        std::fs::write(&dest, json).map_err(|e| alcor_core::os_message::io_error(&e))?;
    }
    Ok(())
}

pub fn alcor_import_desk_preset(
    app: &Host,
    default_name: &str,
    fallback_name: &str,
) -> Result<SettingsView, String> {
    let title = alcor_core::tr!("components.alcor.presets.importDialogTitle");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .add_filter("JSON", &["json"]);
    let main = app.hwnd().map_or(0, |h| h.0 as isize);
    let Some(src) = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::File,
    ) else {
        return Ok(settings_view(app));
    };
    let raw = std::fs::read_to_string(&src).map_err(|e| alcor_core::os_message::io_error(&e))?;
    // Pre-validate JSON before mutating settings store.
    serde_json::from_str::<crate::settings::DeskPreset>(&raw)
        .map_err(|_| alcor_core::tr!("components.alcor.presets.importInvalid"))?;
    let def_name = default_name.to_owned();
    let fb_name = fallback_name.to_owned();
    let unsaved = app.settings().change(move |s| {
        s.ensure_desktop_presets();
        let _ = s.import_desktop_preset_json(&raw, &def_name, &fb_name);
    });
    crate::shell::alcor_runtime::clear_runtime_desk_preset_override();
    app.settings()
        .save(&unsaved)
        .map_err(|e| alcor_core::os_message::io_error(&e))?;
    let updated_alcor = app.settings().get().alcor;
    crate::shell::alcor_runtime::apply_settings(app, &updated_alcor);
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    Ok(settings_view(app))
}

/// Exports the active single Desktop or Taskbar Monitor preset as a portable JSON file.
pub fn alcor_export_monitor_preset(
    app: &Host,
    desktop: bool,
    default_name: &str,
) -> Result<(), String> {
    let settings = app.settings().get();
    let (name, json) = if desktop {
        alcor_app::preset_share::export_desktop_preset_json(&settings, default_name)?
    } else {
        alcor_app::preset_share::export_taskbar_preset_json(&settings, default_name)?
    };
    let clean = alcor_app::settings::sanitize_folder_name(&name);
    let suggested = if clean.is_empty() {
        if desktop {
            "alcor-desktop-preset.json".to_string()
        } else {
            "alcor-taskbar-preset.json".to_string()
        }
    } else {
        format!("{clean}.json")
    };
    let title = alcor_core::tr!("components.editor.presetShare.exportDialogTitle");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .add_filter("JSON", &["json"])
        .set_file_name(&suggested);
    let main = app.hwnd().map_or(0, |h| h.0 as isize);
    if let Some(dest) = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::Save,
    ) {
        std::fs::write(&dest, json).map_err(|e| alcor_core::os_message::io_error(&e))?;
        crate::shell::alcor_runtime::show_status_toast(
            app,
            crate::shell::alcor_popups::StatusTone::Success,
            &alcor_core::tr!("components.editor.presetShare.exportedTitle"),
            &alcor_core::tr!("components.editor.presetShare.exportedBody"),
        );
    }
    Ok(())
}

/// Opens a native JSON file picker and returns the raw file text (`None` if cancelled).
pub fn alcor_pick_monitor_preset_file(app: &Host) -> Result<Option<String>, String> {
    let title = alcor_core::tr!("components.editor.presetShare.importDialogTitle");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .add_filter("JSON", &["json"]);
    let main = app.hwnd().map_or(0, |h| h.0 as isize);
    let Some(src) = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::File,
    ) else {
        return Ok(None);
    };
    let raw = std::fs::read_to_string(&src).map_err(|e| alcor_core::os_message::io_error(&e))?;
    Ok(Some(raw))
}

/// Validates and saves a previously picked preset JSON under `custom_name`.
pub fn alcor_apply_imported_preset(
    app: &Host,
    json: &str,
    custom_name: &str,
    apply_now: bool,
    default_name: &str,
) -> Result<SettingsView, String> {
    let parsed = alcor_app::preset_share::parse_preset_json(json)
        .map_err(|_| alcor_core::tr!("components.editor.presetShare.errInvalid"))?;
    let mut check = app.settings().get();
    let saved_name = alcor_app::preset_share::apply_imported_preset(
        &mut check,
        &parsed,
        custom_name,
        apply_now,
        default_name,
    )
    .map_err(|code| match code {
        "empty" => alcor_core::tr!("components.editor.presetShare.errEmpty"),
        "duplicate" => alcor_core::tr!("components.editor.presetShare.errDuplicate"),
        "limit" => alcor_core::tr!("components.editor.presetShare.errLimit"),
        _ => alcor_core::tr!("components.editor.presetShare.errInvalid"),
    })?;
    let name_owned = custom_name.to_owned();
    let def_owned = default_name.to_owned();
    let unsaved = app.settings().change(move |s| {
        let _ = alcor_app::preset_share::apply_imported_preset(
            s,
            &parsed,
            &name_owned,
            apply_now,
            &def_owned,
        );
    });
    crate::shell::alcor_runtime::clear_runtime_desk_preset_override();
    app.settings()
        .save(&unsaved)
        .map_err(|e| alcor_core::os_message::io_error(&e))?;
    let updated_alcor = app.settings().get().alcor;
    crate::shell::alcor_runtime::apply_settings(app, &updated_alcor);
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
    crate::shell::alcor_runtime::show_status_toast(
        app,
        crate::shell::alcor_popups::StatusTone::Success,
        &alcor_core::tr!("components.editor.presetShare.importedTitle"),
        &alcor_core::tr!(
            "components.editor.presetShare.importedBody",
            name = saved_name
        ),
    );
    Ok(settings_view(app))
}

/// Exports all Alcor settings and UI preferences as a single JSON backup bundle.
pub fn alcor_export_full_config(app: &Host) -> Result<(), String> {
    let settings = app.settings().get();
    let prefs_path = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("preferences.json");
    let prefs = alcor_app::preferences::load(&prefs_path).unwrap_or_default();
    let version = env!("CARGO_PKG_VERSION");
    let json = settings
        .export_full_backup_json(&prefs, version)
        .map_err(|e| e.to_string())?;
    let title = alcor_core::tr!("settings.data.backup.exportDialogTitle");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .add_filter("JSON", &["json"])
        .set_file_name("alcor-config-backup.json");
    let main = app.hwnd().map_or(0, |h| h.0 as isize);
    if let Some(dest) = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::Save,
    ) {
        std::fs::write(&dest, json).map_err(|e| alcor_core::os_message::io_error(&e))?;
        crate::shell::alcor_runtime::show_status_toast(
            app,
            crate::shell::alcor_popups::StatusTone::Success,
            &alcor_core::tr!("settings.data.backup.exportedTitle"),
            &alcor_core::tr!("settings.data.backup.exportedBody"),
        );
    }
    Ok(())
}

static PREFS_RELOADED_FROM_IMPORT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn take_prefs_reloaded_from_import() -> bool {
    PREFS_RELOADED_FROM_IMPORT.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Imports a full Alcor configuration backup bundle: validates before mutating,
/// writes a local safety backup (`settings.before-import.json`), applies settings
/// and preferences atomically, and re-syncs runtime services & process rules.
pub fn alcor_import_full_config(app: &Host, state: &AppState) -> Result<SettingsView, String> {
    let title = alcor_core::tr!("settings.data.backup.importDialogTitle");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .add_filter("JSON", &["json"]);
    let main = app.hwnd().map_or(0, |h| h.0 as isize);
    let Some(src) = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::File,
    ) else {
        return Ok(settings_view(app));
    };
    let raw = std::fs::read_to_string(&src).map_err(|e| alcor_core::os_message::io_error(&e))?;
    let (next_settings, next_prefs, fallback_paths) =
        crate::settings::Settings::parse_full_backup_json(&raw).map_err(|code| match code {
            "unsupported_version" => alcor_core::tr!("settings.data.backup.errVersion"),
            _ => alcor_core::tr!("settings.data.backup.errInvalid"),
        })?;

    // Save a local safety snapshot before overwriting so mistakes are always recoverable.
    let config_dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let prefs_path = config_dir.join("preferences.json");
    let current_settings = app.settings().get();
    let current_prefs = alcor_app::preferences::load(&prefs_path).unwrap_or_default();
    if let Ok(snapshot_json) =
        current_settings.export_full_backup_json(&current_prefs, env!("CARGO_PKG_VERSION"))
    {
        let _ = std::fs::write(
            config_dir.join("settings.before-import.json"),
            snapshot_json,
        );
    }

    let next_rules = next_settings.rules.clone();
    let next_alcor = next_settings.alcor.clone();
    let next_lang = next_settings.language;
    let next_theme = next_settings.theme;
    let next_taskbar = next_settings.taskbar_monitor.clone();
    let next_ai = next_settings.ai_access;
    let next_bg = next_settings.background_intervals();
    // Use `update` (write-before-commit) so a save failure never corrupts in-memory settings.
    let saved = app
        .settings()
        .update(move |s| {
            *s = next_settings.clone();
        })
        .map_err(|e| alcor_core::os_message::io_error(&e))?;
    alcor_app::preferences::replace_all(&prefs_path, next_prefs)
        .map_err(|e| alcor_core::os_message::io_error(&e))?;
    PREFS_RELOADED_FROM_IMPORT.store(true, std::sync::atomic::Ordering::Release);

    // Re-apply every runtime subsystem immediately so imported settings take effect without restart.
    crate::catalog::set_locale(next_lang.resolve());
    crate::shell::apply_language(app);
    crate::shell::apply_theme(app, next_theme);
    crate::shell::apply_tray(&saved);
    crate::shell::apply_thresholds(&saved.thresholds);
    crate::shell::apply_thresholds_enabled(saved.alcor.thresholds_enabled);
    crate::shell::apply_taskbar_monitor(app, &next_taskbar);
    crate::automation::apply(app, next_ai);
    state.sampler.send(next_bg);
    state.rules.set_rules(next_rules);
    crate::shell::alcor_runtime::clear_runtime_desk_preset_override();
    crate::shell::alcor_runtime::apply_settings(app, &next_alcor);
    crate::shell::alcor_runtime::sync_theme(app);
    let app_hk = app.clone();
    let _ = app.run_on_main_thread(move || {
        crate::shell::hotkey::resume(&app_hk);
    });
    app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);

    let body = if fallback_paths > 0 {
        alcor_core::tr!(
            "settings.data.backup.importedFallback",
            count = fallback_paths
        )
    } else {
        alcor_core::tr!("settings.data.backup.importedBody")
    };
    crate::shell::alcor_runtime::show_status_toast(
        app,
        crate::shell::alcor_popups::StatusTone::Success,
        &alcor_core::tr!("settings.data.backup.importedTitle"),
        &body,
    );
    Ok(settings_view(app))
}

fn desktop_dir_or_fallback() -> std::path::PathBuf {
    std::env::var_os("USERPROFILE")
        .map(|p| std::path::PathBuf::from(p).join("Desktop"))
        .filter(|p| p.is_dir())
        .unwrap_or_else(alcor_app::settings::portable_data_root)
}

fn compact_local_timestamp() -> String {
    #[cfg(windows)]
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        format!(
            "{:04}{:02}{:02}_{:02}{:02}{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("{secs}")
    }
}

/// Exports a sanitized Fault Trace diagnostic ZIP via native Windows Save As dialog.
/// Silent on success or cancel; returns an error string only on write failure.
pub fn alcor_export_fault_zip(
    host: &Host,
    incident_id: Option<&str>,
    include_samples: bool,
    include_events: bool,
    include_minidump: bool,
    include_config: bool,
) -> Result<(), String> {
    let ts = compact_local_timestamp();
    let suggested = format!("Alcor_FaultTrace_{ts}.zip");
    let title = alcor_core::tr!("system.export.saveFaultTitle");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .set_directory(desktop_dir_or_fallback())
        .add_filter("ZIP", &["zip"])
        .set_file_name(&suggested);
    let main = crate::shell::main_hwnd_raw();
    let Some(dest) = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::Save,
    ) else {
        return Ok(());
    };
    let opts = alcor_app::fault_trace::DiagnosticExportOptions {
        include_telemetry: include_samples,
        include_config,
        include_events,
        include_minidump,
        include_ai_prompt: true,
        include_self_diag: true,
    };
    let active_leaks = host
        .latest()
        .0
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.leaks.clone()))
        .unwrap_or_default();
    alcor_app::fault_trace::export_fault_zip(
        &dest,
        opts,
        incident_id,
        &active_leaks,
        Some(alcor_core::diagnostics::deflate_raw),
    )
    .map(|_| ())
}

/// Exports a sanitized Game Stutter Trace diagnostic ZIP via native Windows Save As dialog.
/// Silent on success or cancel; returns an error string only on write failure.
pub fn alcor_export_stutter_zip(
    host: &Host,
    game_filter: Option<&str>,
    _tag_filter: Option<&str>,
    include_events: bool,
    include_deep_etw: bool,
    include_config: bool,
) -> Result<(), String> {
    let ts = compact_local_timestamp();
    let game_part = game_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(alcor_app::settings::sanitize_folder_name)
        .unwrap_or_else(|| "All".to_owned());
    let suggested = format!("Alcor_StutterTrace_{game_part}_{ts}.zip");
    let title = alcor_core::tr!("system.export.saveStutterTitle");
    let dialog = rfd::FileDialog::new()
        .set_title(&title)
        .set_directory(desktop_dir_or_fallback())
        .add_filter("ZIP", &["zip"])
        .set_file_name(&suggested);
    let main = crate::shell::main_hwnd_raw();
    let Some(dest) = crate::platform::file_picker::show(
        dialog,
        main,
        alcor_core::privilege::is_elevated(),
        crate::platform::file_picker::Pick::Save,
    ) else {
        return Ok(());
    };
    let opts = alcor_app::fault_trace::DiagnosticExportOptions {
        include_telemetry: include_events,
        include_config,
        include_events: include_deep_etw,
        include_minidump: false,
        include_ai_prompt: true,
        include_self_diag: true,
    };
    let active_leaks = host
        .latest()
        .0
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.leaks.clone()))
        .unwrap_or_default();
    alcor_app::stutter_trace::export_stutter_zip(
        &dest,
        opts,
        game_filter,
        &active_leaks,
        Some(alcor_core::diagnostics::deflate_raw),
    )
    .map(|_| ())
}
