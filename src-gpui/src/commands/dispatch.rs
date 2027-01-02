//! Carries out a host command: each `AppCommand` goes to the function that
//! does it, and what that returns becomes its `AppReply`. The commands and
//! replies themselves are in `app_command`, which names nothing here.

use crate::app_command::{
    AppCommand, AppReply, BatchItemResult, BatchItemValue, BatchOperation, BatchReply, CoreReply,
    HostActionError,
};
use crate::commands;
use crate::native_runtime::Host;
use crate::settings::Unsaved;
use crate::shell::hotkey::HotkeyChange;

/// A command carried out on the interface thread
/// (`AppCommand::is_main_thread`), with the save it leaves to do off it.
pub enum OnMain {
    /// Carried out.
    Done(Result<AppReply, HostActionError>),
    /// Answered, with the change in effect; [`commands::save_change`]
    /// saves it.
    Saving {
        reply: Result<AppReply, HostActionError>,
        unsaved: Unsaved,
        command: &'static str,
    },
    /// The hotkey, registered and changed in memory: answered once
    /// `unsaved` is saved and [`commands::finish_hotkey`] has completed it.
    Hotkey(HotkeyChange),
}

/// Carries out a command on the interface thread, leaving what writes the
/// settings to do off it.
pub fn execute_on_main(host: &Host, command: AppCommand) -> OnMain {
    match command {
        AppCommand::SetLanguage { language } => {
            let (view, unsaved) = commands::set_language(host, language);
            OnMain::Saving {
                reply: Ok(AppReply::Settings(view)),
                unsaved,
                command: "set_language",
            }
        }
        AppCommand::SetTheme { theme } => {
            let (view, unsaved) = commands::set_theme(host, theme);
            OnMain::Saving {
                reply: Ok(AppReply::Settings(view)),
                unsaved,
                command: "set_theme",
            }
        }
        AppCommand::SetHotkey { hotkey } => match commands::set_hotkey(host, hotkey) {
            Ok(change) => OnMain::Hotkey(change),
            Err(error) => OnMain::Done(Err(error.into())),
        },
        AppCommand::SetHotkeyEnabled { enabled } => {
            match commands::set_hotkey_enabled(host, enabled) {
                Ok(change) => OnMain::Hotkey(change),
                Err(error) => OnMain::Done(Err(error.into())),
            }
        }
        command => OnMain::Done(execute(host, command)),
    }
}

impl OnMain {
    /// Completes the command on this thread, saves included, for callers
    /// that are not the interface thread.
    fn complete(self, host: &Host) -> Result<AppReply, HostActionError> {
        match self {
            OnMain::Done(reply) => reply,
            OnMain::Saving { reply, unsaved, .. } => {
                host.settings().save(&unsaved).map_err(|error| {
                    HostActionError::Message(alcor_core::os_message::io_error(&error))
                })?;
                reply
            }
            OnMain::Hotkey(change) => {
                let saved = host.settings().save(&change.unsaved);
                let (result, undo) = commands::finish_hotkey(host, change.finish, saved);
                if let Some(undo) = undo {
                    // A failure is logged where the file is written.
                    let _ = host.settings().save(&undo);
                }
                Ok(AppReply::Settings(result?))
            }
        }
    }
}

pub fn execute(host: &Host, command: AppCommand) -> Result<AppReply, HostActionError> {
    let app = host.app();
    match command {
        command @ (AppCommand::SetLanguage { .. }
        | AppCommand::SetTheme { .. }
        | AppCommand::SetHotkey { .. }
        | AppCommand::SetHotkeyEnabled { .. }) => execute_on_main(host, command).complete(host),
        AppCommand::DesktopShell => Ok(AppReply::DesktopShell(commands::desktop_shell())),
        AppCommand::RestartExplorer { pid, create_time } => {
            commands::restart_explorer(pid, create_time)?;
            Ok(AppReply::Unit)
        }
        AppCommand::RunTask(options) => {
            commands::run_task(host, options)?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenUserAccounts => {
            commands::open_user_accounts(host)?;
            Ok(AppReply::Unit)
        }
        AppCommand::SignOutUser {
            user,
            domain,
            sessions,
        } => {
            commands::sign_out_user(app, user, domain, sessions)?;
            Ok(AppReply::Unit)
        }
        AppCommand::TaskManagerStatus => {
            Ok(AppReply::TaskManagerStatus(commands::task_manager_status()?))
        }
        AppCommand::OpenNativeTaskManager => {
            commands::open_native_task_manager()?;
            Ok(AppReply::Unit)
        }
        AppCommand::ManageTaskManager { action } => Ok(AppReply::TaskManagerStatus(
            commands::manage_task_manager(action)?,
        )),
        AppCommand::TaskManagerReady => {
            commands::task_manager_ready(host);
            Ok(AppReply::Unit)
        }
        AppCommand::SetInterval { ms } => {
            commands::set_interval(app, ms);
            Ok(AppReply::Unit)
        }
        AppCommand::SetPaused { paused } => {
            commands::set_paused(app, paused);
            Ok(AppReply::Unit)
        }
        AppCommand::ProcessDetails { pid, path } => Ok(AppReply::ProcessDetails(
            commands::process_details(pid, path),
        )),
        AppCommand::CheckSignature { path } => {
            Ok(AppReply::Signature(commands::check_signature(app, &path)))
        }
        AppCommand::InspectProcess(request) => Ok(AppReply::Inspection(
            alcor_service::inspector::query(request),
        )),
        AppCommand::DiskDetails { index } => Ok(AppReply::DiskDetails(Box::new(
            commands::disk_details(index),
        ))),
        AppCommand::KillProcess {
            pid,
            create_time,
            force,
        } => {
            commands::kill_process(app, pid, create_time, force)?;
            Ok(AppReply::Unit)
        }
        AppCommand::CreateDump { pid, create_time } => Ok(AppReply::Text(commands::create_dump(
            app,
            pid,
            create_time,
        )?)),
        AppCommand::RegisteredDebugger => {
            Ok(AppReply::OptionalText(commands::registered_debugger()))
        }
        AppCommand::DebugProcess { pid, create_time } => {
            commands::debug_process(app, pid, create_time)?;
            Ok(AppReply::Unit)
        }
        AppCommand::ControlProcessWindow {
            pid,
            create_time,
            window,
            action,
        } => {
            commands::control_process_window(app, pid, create_time, window, action)?;
            Ok(AppReply::Unit)
        }
        AppCommand::RevealInExplorer { path } => {
            commands::reveal_in_explorer(path)?;
            Ok(AppReply::Unit)
        }
        AppCommand::GetSettings => Ok(AppReply::Settings(commands::get_settings(host))),
        AppCommand::PrivilegedServiceStatus => Ok(AppReply::PrivilegedServiceStatus(
            commands::privileged_service_status()?,
        )),
        AppCommand::ManagePrivilegedService { action } => Ok(AppReply::PrivilegedServiceStatus(
            commands::manage_privileged_service(app, action)?,
        )),
        AppCommand::AdministratorStatus => Ok(AppReply::AdministratorStatus(
            commands::administrator_status(host),
        )),
        AppCommand::SetAdministratorMode {
            enabled,
            defer,
            repair,
        } => Ok(AppReply::AdministratorStatus(
            commands::set_administrator_mode(host, enabled, defer, repair)?,
        )),
        AppCommand::ApplyAdministratorMode => {
            commands::apply_administrator_mode(host)?;
            Ok(AppReply::Unit)
        }
        AppCommand::CompleteOnboarding { version } => Ok(AppReply::Settings(
            commands::complete_onboarding(host, version)?,
        )),
        AppCommand::SetWhatsNew { enabled } => {
            Ok(AppReply::Settings(commands::set_whats_new(host, enabled)?))
        }
        AppCommand::SetUpdateNotify { enabled } => Ok(AppReply::Settings(
            commands::set_update_notify(host, enabled)?,
        )),
        AppCommand::SetHardwareAcceleration { enabled } => Ok(AppReply::Settings(
            commands::set_hardware_acceleration(host, enabled)?,
        )),
        AppCommand::SetGraphicsAdapter { adapter } => Ok(AppReply::Settings(
            commands::set_graphics_adapter(host, adapter)?,
        )),
        AppCommand::NoteVersionSeen => Ok(AppReply::Settings(commands::note_version_seen(host)?)),
        AppCommand::SetCloseToTray { enabled } => Ok(AppReply::Settings(
            commands::set_close_to_tray(host, enabled)?,
        )),
        AppCommand::SetAiAccess { enabled } => {
            Ok(AppReply::Settings(commands::set_ai_access(host, enabled)?))
        }
        AppCommand::AiAccessStatus => {
            Ok(AppReply::AiAccessStatus(commands::ai_access_status(host)))
        }
        AppCommand::SetTray(patch) => Ok(AppReply::Settings(commands::set_tray(host, patch)?)),
        AppCommand::SetDesktopMonitor(patch) => Ok(AppReply::Settings(
            commands::set_desktop_monitor(host, patch)?,
        )),
        AppCommand::SetTaskbarMonitor(patch) => Ok(AppReply::Settings(
            commands::set_taskbar_monitor(host, patch)?,
        )),
        AppCommand::SetAlcorSettings(alcor) => Ok(AppReply::Settings(
            commands::set_alcor_settings(host, alcor)?,
        )),
        AppCommand::AlcorToggleReplay => {
            Ok(AppReply::Settings(commands::alcor_toggle_replay(host)))
        }
        AppCommand::AlcorSaveReplay => {
            commands::alcor_save_replay(host);
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorToggleRecord => {
            Ok(AppReply::Settings(commands::alcor_toggle_record(host)))
        }
        AppCommand::AlcorToggleRecordPause => {
            commands::alcor_toggle_record_pause(host);
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorTakeScreenshot => {
            commands::alcor_take_screenshot(host);
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorCycleDeskPreset => {
            commands::alcor_cycle_desk_preset(host);
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorPickReplayDir { is_temp } => Ok(AppReply::Settings(
            commands::alcor_pick_replay_dir(host, is_temp)?,
        )),
        AppCommand::AlcorPickScreenshotDir => Ok(AppReply::Settings(
            commands::alcor_pick_screenshot_dir(host)?,
        )),
        AppCommand::AlcorPickRtssExe => {
            Ok(AppReply::Settings(commands::alcor_pick_rtss_exe(host)?))
        }
        AppCommand::AlcorOpenDir { path } => {
            commands::alcor_open_dir(&path)?;
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorApplyDeskPreset { id } => Ok(AppReply::Settings(
            commands::alcor_apply_desk_preset(host, &id)?,
        )),
        AppCommand::AlcorExportDeskPreset { id, default_name } => {
            commands::alcor_export_desk_preset(host, &id, &default_name)?;
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorImportDeskPreset {
            default_name,
            fallback_name,
        } => Ok(AppReply::Settings(commands::alcor_import_desk_preset(
            host,
            &default_name,
            &fallback_name,
        )?)),
        AppCommand::AlcorExportMonitorPreset {
            desktop,
            default_name,
        } => {
            commands::alcor_export_monitor_preset(host, desktop, &default_name)?;
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorPickMonitorPresetFile => Ok(AppReply::OptionalText(
            commands::alcor_pick_monitor_preset_file(host)?,
        )),
        AppCommand::AlcorApplyImportedPreset {
            json,
            custom_name,
            apply_now,
            default_name,
        } => Ok(AppReply::Settings(commands::alcor_apply_imported_preset(
            host,
            &json,
            &custom_name,
            apply_now,
            &default_name,
        )?)),
        AppCommand::AlcorExportFullConfig => {
            commands::alcor_export_full_config(host)?;
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorImportFullConfig => Ok(AppReply::Settings(
            commands::alcor_import_full_config(host, app)?,
        )),
        AppCommand::AlcorExportFaultZip {
            incident_id,
            include_samples,
            include_events,
            include_minidump,
            include_config,
        } => {
            commands::alcor_export_fault_zip(
                host,
                incident_id.as_deref(),
                include_samples,
                include_events,
                include_minidump,
                include_config,
            )?;
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorExportStutterZip {
            game_filter,
            tag_filter,
            include_events,
            include_deep_etw,
            include_config,
        } => {
            commands::alcor_export_stutter_zip(
                host,
                game_filter.as_deref(),
                tag_filter.as_deref(),
                include_events,
                include_deep_etw,
                include_config,
            )?;
            Ok(AppReply::Unit)
        }
        AppCommand::AlcorResizeDesktop {
            left_ratio_pct,
            custom_width,
            custom_height,
        } => Ok(AppReply::Settings(commands::alcor_resize_desktop(
            host,
            left_ratio_pct,
            custom_width,
            custom_height,
        )?)),
        AppCommand::SetThresholds(patch) => {
            Ok(AppReply::Settings(commands::set_thresholds(host, patch)?))
        }
        AppCommand::SetBackgroundIntervals { minimized, tray } => Ok(AppReply::Settings(
            commands::set_background_intervals(host, minimized, tray)?,
        )),
        AppCommand::SuspendHotkey => {
            commands::suspend_hotkey(host);
            Ok(AppReply::Unit)
        }
        AppCommand::ResumeHotkey => Ok(AppReply::Settings(commands::resume_hotkey(host))),
        AppCommand::SetAutostart { enabled } => {
            Ok(AppReply::Settings(commands::set_autostart(host, enabled)?))
        }
        AppCommand::SetRules { rules } => Ok(AppReply::Settings(commands::set_rules(host, rules)?)),
        AppCommand::RuleStats => Ok(AppReply::RuleStats(commands::rule_stats(app))),
        AppCommand::HistoryRange
        | AppCommand::HistoryPoints { .. }
        | AppCommand::HistoryEvents { .. }
        | AppCommand::HistoryChannels { .. }
        | AppCommand::HistoryFrame { .. }
        | AppCommand::HistoryTable { .. }
        | AppCommand::HistoryUsage
        | AppCommand::WatchProcess { .. }
        | AppCommand::WatchPoints { .. }
        | AppCommand::SetHistoryEnabled { .. }
        | AppCommand::SetHistoryOptions { .. }
        | AppCommand::HistoryMove { .. }
        | AppCommand::HistoryResetDir { .. }
        | AppCommand::HistoryOpenDir
        | AppCommand::ClearHistory => Ok(AppReply::Unit),
        AppCommand::SetKernelSensors { enabled, replace } => {
            match commands::set_kernel_sensors(host, enabled, replace) {
                Ok(view) => Ok(AppReply::Settings(view)),
                // The card asks whether to replace it, not only shows it.
                Err(error) if error.replaceable => Ok(AppReply::SensorDriverForeign(error.message)),
                Err(error) => Err(error.message.into()),
            }
        }
        AppCommand::Quit => {
            commands::quit(host);
            Ok(AppReply::Unit)
        }
        AppCommand::UpdateStatus => Ok(AppReply::UpdateStatus(commands::update_status(host))),
        AppCommand::CheckUpdate => Ok(AppReply::UpdateStatus(commands::check_update(host))),
        AppCommand::InstallUpdate => {
            commands::install_update(host)?;
            Ok(AppReply::Unit)
        }
        AppCommand::SetUpdateSettings {
            check,
            channel,
            route,
            proxy,
        } => Ok(AppReply::Settings(commands::set_update_settings(
            host, check, channel, route, proxy,
        )?)),
        AppCommand::OpenReleasePage { version } => {
            commands::open_release_page(version)?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenSensorDriverPage => {
            commands::open_sensor_driver_page()?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenHomepage => {
            commands::open_homepage()?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenRepository => {
            commands::open_repository()?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenDownloadPage => {
            commands::open_download_page()?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenProjectPage { page } => {
            commands::open_project_page(page)?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenLatestRelease => {
            commands::open_latest_release()?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenCommunity => {
            commands::open_community()?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenChannel => {
            commands::open_channel()?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenLogDir => {
            commands::open_log_dir(host)?;
            Ok(AppReply::Unit)
        }
        AppCommand::ListServices => Ok(AppReply::Services(commands::list_services(app)?)),
        AppCommand::ControlService { name, action } => {
            commands::control_service(app, name, action)?;
            Ok(AppReply::Unit)
        }
        AppCommand::SetServiceStartType { name, start_type } => {
            commands::set_service_start_type(app, name, start_type)?;
            Ok(AppReply::Unit)
        }
        AppCommand::DeleteService { name } => Ok(AppReply::ServiceDeletion(
            commands::delete_service(app, name)?,
        )),
        AppCommand::SetServiceStartTypeRegistry { name, start_type } => {
            commands::set_service_start_type_registry(app, name, start_type)?;
            Ok(AppReply::Unit)
        }
        AppCommand::OpenServicesConsole => {
            commands::open_services_console()?;
            Ok(AppReply::Unit)
        }
        AppCommand::ListStartup => Ok(AppReply::Startup(commands::list_startup(app))),
        AppCommand::SetStartupEnabled { id, enabled } => {
            commands::set_startup_enabled(id, enabled)?;
            Ok(AppReply::Unit)
        }
        AppCommand::DeleteStartupItem { id } => {
            commands::delete_startup_item(id)?;
            Ok(AppReply::Unit)
        }
        AppCommand::ListConnections => Ok(AppReply::Connections(commands::list_connections())),
        AppCommand::CloseConnection {
            local_address,
            local_port,
            remote_address,
            remote_port,
        } => {
            commands::close_connection(
                app,
                local_address,
                local_port,
                remote_address,
                remote_port,
            )?;
            Ok(AppReply::Unit)
        }
        AppCommand::FindLockers { paths } => {
            Ok(AppReply::LockReport(commands::find_lockers(paths)?))
        }
        AppCommand::PickPath { folder, task } => Ok(AppReply::OptionalText(commands::pick_path(
            host, folder, task,
        ))),
        AppCommand::SetCores(request) => {
            let results = request
                .edits
                .iter()
                .map(|edit| commands::set_cores(app, edit.pid, edit.create_time, &edit.change))
                .collect();
            Ok(AppReply::Cores(CoreReply { request, results }))
        }
        AppCommand::ProcessBatch(batch) => {
            let command_name = batch.operation.command_name().to_owned();
            let results = batch
                .targets
                .into_iter()
                .map(|target| {
                    let result = match &batch.operation {
                        BatchOperation::KillProcess { force } => {
                            commands::kill_process(app, target.pid, target.create_time, *force)
                                .map(|()| BatchItemValue::Done)
                        }
                        BatchOperation::KillProcessTree => {
                            commands::kill_process_tree(app, target.pid, target.create_time)
                                .map(BatchItemValue::TreeKill)
                        }
                        BatchOperation::SetPriority(priority) => {
                            commands::set_priority(app, target.pid, target.create_time, *priority)
                                .map(BatchItemValue::Priority)
                        }
                        BatchOperation::SetEfficiencyMode(on) => {
                            commands::set_efficiency_mode(app, target.pid, target.create_time, *on)
                                .map(|()| BatchItemValue::Done)
                        }
                        BatchOperation::SetIoPriority(priority) => commands::set_io_priority(
                            app,
                            target.pid,
                            target.create_time,
                            *priority,
                        )
                        .map(|()| BatchItemValue::Done),
                        BatchOperation::SetMemoryPriority(priority) => {
                            commands::set_memory_priority(
                                app,
                                target.pid,
                                target.create_time,
                                *priority,
                            )
                            .map(|()| BatchItemValue::Done)
                        }
                        BatchOperation::SetSuspended(suspend) => {
                            commands::set_suspended(app, target.pid, target.create_time, *suspend)
                                .map(|()| BatchItemValue::Done)
                        }
                    };
                    BatchItemResult {
                        pid: target.pid,
                        result,
                    }
                })
                .collect();
            Ok(AppReply::Batch(BatchReply {
                kind: batch.kind,
                command: command_name,
                name: batch.name,
                priority: batch.priority,
                on: batch.on,
                picked: batch.picked,
                results,
            }))
        }
    }
}
