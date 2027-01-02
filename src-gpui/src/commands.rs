//! Host command adapters: wires [`alcor_app::commands`] to GPUI/Win32 ports
//! (`HostShellPort`, `ServicePrivilegeRouter`, `HostGraphicsPort`) and keeps
//! host-only operations (hotkeys, autostart, updater, admin/taskmgr bridges).

mod dispatch;
mod process;
mod services;
mod settings;
mod updates;

use crate::native_runtime::Host;
use crate::settings::{Settings, TaskbarMonitor, Theme};

use alcor_app::commands as app_commands;
use alcor_app::ports::{
    PrivilegeRouter, PrivilegedOperation, PrivilegedReply, PrivilegedRoute, ShellPort,
};
use alcor_core::actions::ActionError;
use alcor_core::handles::HandleReport;
use alcor_core::{os_message, tr};
use alcor_service::{Operation, Reply, Routed};

pub use dispatch::{OnMain, execute, execute_on_main};
pub use process::{
    app_info, control_process_window, create_dump, debug_process, desktop_shell, disk_details,
    kill_process, kill_process_tree, manage_task_manager, open_native_task_manager,
    open_user_accounts, process_details, registered_debugger, restart_explorer, reveal_in_explorer,
    run_task, set_cores, set_efficiency_mode, set_interval, set_io_priority, set_memory_priority,
    set_paused, set_priority, set_suspended, sign_out_user, task_manager_ready,
    task_manager_status,
};
pub(crate) use process::{
    check_signature, set_extra_counters, set_process_user_names, set_signature_checks,
};
pub use services::{
    close_connection, control_service, delete_service, delete_startup_item, find_lockers,
    list_connections, list_services, list_startup, open_services_console, set_service_start_type,
    set_service_start_type_registry, set_startup_enabled,
};
pub use settings::{
    administrator_status, ai_access_status, alcor_apply_desk_preset, alcor_apply_imported_preset,
    alcor_cycle_desk_preset, alcor_export_desk_preset, alcor_export_fault_zip,
    alcor_export_full_config, alcor_export_monitor_preset, alcor_export_stutter_zip,
    alcor_import_desk_preset, alcor_import_full_config, alcor_open_dir,
    alcor_pick_monitor_preset_file, alcor_pick_replay_dir, alcor_pick_rtss_exe,
    alcor_pick_screenshot_dir, alcor_resize_desktop, alcor_save_replay, alcor_take_screenshot,
    alcor_toggle_record, alcor_toggle_record_pause, alcor_toggle_replay, apply_administrator_mode,
    complete_onboarding, finish_hotkey, get_settings, manage_privileged_service, note_version_seen,
    privileged_service_status, resume_hotkey, rule_stats, save_change, set_administrator_mode,
    set_ai_access, set_alcor_settings, set_autostart, set_background_intervals, set_close_to_tray,
    set_desktop_monitor, set_graphics_adapter, set_hardware_acceleration, set_hotkey,
    set_hotkey_enabled, set_kernel_sensors, set_language, set_rules, set_taskbar_monitor,
    set_theme, set_thresholds, set_tray, set_update_notify, set_whats_new, suspend_hotkey,
    take_prefs_reloaded_from_import,
};
pub use updates::{
    check_update, install_update, open_channel, open_community, open_download_page, open_homepage,
    open_latest_release, open_project_page, open_release_page, open_repository,
    open_sensor_driver_page, set_update_settings, update_status,
};

use crate::shell;

pub(super) struct HostShellPort<'a>(pub(super) Option<&'a Host>);

impl ShellPort for HostShellPort<'_> {
    fn open_url(&self, url: &str) -> Result<(), String> {
        crate::shell::open_url(url)
    }

    fn open_folder(&self, dir: &std::path::Path) -> Result<(), String> {
        open_folder(dir)
    }

    fn reveal_in_explorer(&self, path: &str) -> Result<(), String> {
        if !std::path::Path::new(path).exists() {
            return Err(tr!("host.fileMissing"));
        }
        // In the file manager that opens folders, File Explorer or a replacement.
        alcor_app::reveal::reveal(path).map_err(|e| os_message::io_error(&e))
    }

    fn open_services_console(&self) -> Result<(), String> {
        std::process::Command::new("mmc.exe")
            .arg("services.msc")
            .spawn()
            .map(|_| ())
            .map_err(|e| os_message::io_error(&e))
    }

    fn pick_path(&self, folder: bool, task: Option<bool>) -> Option<String> {
        let dialog = rfd::FileDialog::new().set_title(if folder {
            tr!("host.pickFolder")
        } else if task.unwrap_or(false) {
            tr!("host.pickTask")
        } else {
            tr!("host.pickFile")
        });
        use crate::platform::file_picker::{Pick, show};
        let pick = if folder { Pick::Folder } else { Pick::File };
        let main = self
            .0
            .and_then(|host| host.get_window("main"))
            .and_then(|win| win.hwnd().ok())
            .map_or(0, |hwnd| hwnd.0 as isize);
        show(dialog, main, alcor_core::privilege::is_elevated(), pick)
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn apply_language(&self) {
        if let Some(app) = self.0 {
            shell::apply_language(app);
        }
    }

    fn apply_theme(&self, theme: Theme) {
        if let Some(app) = self.0 {
            shell::apply_theme(app, theme);
        }
    }

    fn apply_tray(&self, settings: &Settings) {
        shell::apply_tray(settings);
    }

    fn apply_taskbar_monitor(&self, monitor: &TaskbarMonitor) {
        if let Some(app) = self.0 {
            shell::apply_taskbar_monitor(app, monitor);
        }
    }

    fn show_main(&self) {
        if let Some(app) = self.0 {
            shell::show_main(app);
        }
    }

    fn quit(&self) {
        if let Some(app) = self.0 {
            app.exit(0);
        }
    }

    fn windows_system_pointer_ignored(&self) -> bool {
        gpui_kit::gpui::windows_system_pointer_ignored()
    }
}

/// Native Win32 STA folder picker initialized with `COINIT_DISABLE_OLE1DDE` so
/// clicking directory buttons never blocks on DDE broadcasts or cross-thread modal loops.
pub(crate) fn pick_folder_win32(title: &str) -> Option<String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
        IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetForegroundWindow, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct OwnerGuard(HWND);
    impl Drop for OwnerGuard {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let _guard = ComGuard(hr.is_ok());

        // Same-thread hidden owner guarantees IFileOpenDialog always surfaces cleanly in front
        // of Alcor without any cross-thread AttachThreadInput deadlock.
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let owner = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("Static"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        let _owner_guard = OwnerGuard(owner);
        if !owner.0.is_null() {
            let _ = SetForegroundWindow(owner);
        }

        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        let _ = dialog.SetOptions(
            opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_PATHMUSTEXIST,
        );
        let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));
        let show_parent = (!owner.0.is_null()).then_some(owner);
        if dialog.Show(show_parent).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.as_ptr().cast()));
        path
    }
}

pub(super) struct ServicePrivilegeRouter;

fn to_service_operation(op: &PrivilegedOperation) -> Operation {
    match op {
        PrivilegedOperation::Terminate { pid, create_time } => Operation::Terminate {
            pid: *pid,
            create_time: *create_time,
        },
        PrivilegedOperation::Priority {
            pid,
            create_time,
            priority,
        } => Operation::Priority {
            pid: *pid,
            create_time: *create_time,
            priority: *priority,
        },
        PrivilegedOperation::Efficiency {
            pid,
            create_time,
            on,
        } => Operation::Efficiency {
            pid: *pid,
            create_time: *create_time,
            on: *on,
        },
        PrivilegedOperation::IoPriority {
            pid,
            create_time,
            priority,
        } => Operation::IoPriority {
            pid: *pid,
            create_time: *create_time,
            priority: *priority,
        },
        PrivilegedOperation::MemoryPriority {
            pid,
            create_time,
            priority,
        } => Operation::MemoryPriority {
            pid: *pid,
            create_time: *create_time,
            priority: *priority,
        },
        PrivilegedOperation::Suspend {
            pid,
            create_time,
            suspend,
        } => Operation::Suspend {
            pid: *pid,
            create_time: *create_time,
            suspend: *suspend,
        },
        PrivilegedOperation::Cores {
            pid,
            create_time,
            change,
        } => Operation::Cores {
            pid: *pid,
            create_time: *create_time,
            change: change.clone(),
        },
        PrivilegedOperation::ControlService { name, action } => Operation::ControlService {
            name: name.clone(),
            action: *action,
        },
        PrivilegedOperation::ServiceStartType { name, start_type } => Operation::ServiceStartType {
            name: name.clone(),
            start_type: *start_type,
        },
        PrivilegedOperation::DeleteService { name } => {
            Operation::DeleteService { name: name.clone() }
        }
        PrivilegedOperation::ServiceStartTypeRegistry { name, start_type } => {
            Operation::ServiceStartTypeRegistry {
                name: name.clone(),
                start_type: *start_type,
            }
        }
        PrivilegedOperation::CloseConnection {
            local_address,
            local_port,
            remote_address,
            remote_port,
        } => Operation::CloseConnection {
            local_address: local_address.clone(),
            local_port: *local_port,
            remote_address: remote_address.clone(),
            remote_port: *remote_port,
        },
    }
}

impl PrivilegeRouter for ServicePrivilegeRouter {
    fn is_own_service(&self, name: &str) -> bool {
        alcor_service::is_own_service(name)
    }

    fn validate_operation(&self, op: &PrivilegedOperation) -> Result<(), ActionError> {
        to_service_operation(op).validate()
    }

    fn route(&self, op: &PrivilegedOperation) -> Result<PrivilegedRoute, String> {
        let routed = alcor_service::route(to_service_operation(op))
            .map_err(|issue| crate::errors::format_service_issue(&issue))?;
        Ok(match routed {
            Routed::Absent => PrivilegedRoute::Absent,
            Routed::Outdated => PrivilegedRoute::Outdated,
            Routed::Replied(reply) => PrivilegedRoute::Replied(Box::new(match *reply {
                Reply::Done => PrivilegedReply::Done,
                Reply::Priority(p) => PrivilegedReply::Priority(p),
                Reply::Cores(outcome) => PrivilegedReply::Cores(outcome),
                Reply::Error(e) => PrivilegedReply::Error(e),
                _ => PrivilegedReply::Error(ActionError::UnexpectedReply),
            })),
        })
    }

    fn ensure_kernel_sensors_ready(
        &self,
        replace: bool,
    ) -> Result<(), alcor_app::ports::KernelSensorError> {
        alcor_service::driver::ensure_ready(replace).map_err(|error| {
            alcor_app::ports::KernelSensorError {
                message: crate::errors::format_driver_error(&error),
                replaceable: error.replaceable(),
            }
        })
    }

    fn kernel_sensors_diagnostic_status(&self) -> String {
        alcor_service::driver::diagnostic_status()
    }

    fn find_handle_lockers(&self, paths: Vec<String>) -> HandleReport {
        alcor_service::find_handle_lockers(paths)
    }
}

fn open_folder(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| os_message::io_error(&e))?;
    open_existing_folder(dir)
}

/// Opens an existing directory (such as a Windows system log folder) in File Explorer
/// at normal user integrity without attempting to create protected OS directories.
pub(crate) fn open_existing_folder(dir: &std::path::Path) -> Result<(), String> {
    if !dir.exists() {
        return Err(tr!("host.dirMissing", path = dir.display().to_string()));
    }
    let explorer = alcor_app::explorer::system_explorer().map_err(|_| tr!("host.fileMissing"))?;
    let quote = alcor_app::tasks::quote;
    let command = format!(
        "{} {}",
        quote(&explorer),
        quote(dir.to_str().ok_or_else(|| tr!("host.fileMissing"))?)
    );
    alcor_app::tasks::launch(0, command, false)
        .map_err(|e| os_message::io_error(&std::io::Error::from_raw_os_error(e.code as i32)))
}

pub fn quit(app: &Host) {
    app_commands::quit(&HostShellPort(Some(app)));
}

/// Opens the folder with `alcor.log`, for attaching to bug reports.
pub fn open_log_dir(app: &Host) -> Result<(), String> {
    let dir = app
        .path()
        .app_log_dir()
        .map_err(|_| tr!("host.noLogFolder"))?;
    app_commands::open_log_dir(&HostShellPort(None), &dir)
}

/// Native file or folder picker, kept above the main window (`platform::file_picker`).
pub fn pick_path(app: &Host, folder: bool, task: Option<bool>) -> Option<String> {
    app_commands::pick_path(&HostShellPort(Some(app)), folder, task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_command::{AppCommand, AppReply, HostActionError};
    use crate::native_runtime::Host;
    use crate::settings::SettingsView;
    use crate::{AppState, updater};
    use alcor_core::history as core_history;
    use std::time::Duration;

    fn unwrap_settings(reply: AppReply) -> SettingsView {
        match reply {
            AppReply::Settings(settings) => settings,
            _ => panic!("expected Settings reply"),
        }
    }

    /// A deletion that fails comes back with its cause, which the log keeps
    /// too, with the stage that failed but not the entry's name.
    #[test]
    fn a_failed_deletion_is_logged_with_its_cause() {
        alcor_core::diagnostics::capture_helper_failures();
        let name = format!("Alcor missing entry {}", std::process::id());
        let result = delete_startup_item(format!("hklmRun|{name}"));
        let log = alcor_core::diagnostics::take_helper_failures();
        // Nothing of that name is there, so nothing is deleted either way:
        // without administrator rights the key does not open.
        if alcor_core::privilege::is_elevated() {
            assert!(matches!(
                result,
                Err(HostActionError::Action(ActionError::NotFound))
            ));
        } else {
            assert!(matches!(
                result,
                Err(HostActionError::Action(ActionError::AccessDenied))
            ));
            assert!(
                log.iter()
                    .any(|line| line.contains("startup delete RegOpenKeyExW: ")
                        && line.contains("(0x80070005)")),
                "{log:#?}"
            );
        }
        assert!(
            log.iter()
                .any(|line| line.contains("delete startup item: source=local; ")),
            "{log:#?}"
        );
        assert!(log.iter().all(|line| !line.contains(&name)));
    }

    #[test]
    fn the_download_page_follows_the_interface_language() {
        use alcor_core::i18n::Locale;
        assert_eq!(
            app_commands::website_page("https://alcortask.com", Locale::ZhCn, "/download/"),
            "https://alcortask.com/download/"
        );
        assert_eq!(
            app_commands::website_page("https://alcortask.com/", Locale::EnUs, "/download/"),
            "https://alcortask.com/en/download/"
        );
    }

    #[test]
    fn the_link_cards_open_only_their_own_pages() {
        use alcor_core::i18n::Locale;
        let page = |locale, name| {
            app_commands::project_page("https://alcortask.com/", updater::REPO, locale, name)
        };
        assert_eq!(
            page(Locale::EnUs, "changelog").as_deref(),
            Some("https://alcortask.com/en/changelog/")
        );
        assert_eq!(
            page(Locale::ZhCn, "download").as_deref(),
            Some("https://alcortask.com/download/")
        );
        assert_eq!(page(Locale::EnUs, "guide"), page(Locale::ZhCn, "guide"));
        assert_eq!(
            page(Locale::ZhCn, "guide").as_deref(),
            Some("https://alcortask.com/docs/guide/")
        );
        for name in ["issues", "discussions", "releases"] {
            let address = page(Locale::EnUs, name).expect("repository page");
            assert!(
                address.starts_with(&format!("{}/", updater::REPO)),
                "{address}"
            );
        }
        assert_eq!(page(Locale::ZhCn, "https://example.com"), None);
        assert_eq!(page(Locale::ZhCn, ""), None);
    }

    /// The saved settings cannot be read at start: what they decide is held
    /// back for the run, and the settings say why (`unread`). Nothing is
    /// watched, not even asked about of the sampler; the history folder
    /// standing in neither moves nor is cleared; the hotkey does not change;
    /// no update is looked for; and the file is left as it was. With
    /// settings that read, the same requests go through.
    #[cfg(windows)]
    #[test]
    fn settings_unread_at_start_hold_back_what_they_decide() {
        use crate::settings::SettingsStore;
        use std::os::windows::fs::OpenOptionsExt;

        let root = std::env::temp_dir().join(format!(
            "alcor-settings-unread-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let history = root.join("history");
        let moved = root.join("moved");
        core_history::prepare_directory(&history, None).unwrap();
        let file = root.join("settings.json");
        let configured = root.join("configured");
        core_history::prepare_directory(&history, Some(&configured)).unwrap();
        let day = "2026-01-01.hist";
        std::fs::write(history.join(day), b"default").unwrap();
        std::fs::write(configured.join(day), b"configured").unwrap();
        let before = serde_json::to_vec(&serde_json::json!({
            "theme": "light", "hotkeyEnabled": false, "historyDir": configured, "historyKeepDays": 365
        })).unwrap();
        std::fs::write(&file, &before).unwrap();
        let host = |store: SettingsStore| {
            let unread = store.unread();
            let active = store.get().history_dir.unwrap_or_else(|| history.clone());
            let (updates, update_worker) =
                updater::init_updates("dev.alcor.taskmanager.test.settings-unread", unread);
            if unread {
                assert!(!update_worker);
            }
            Host::new(
                "dev.alcor.taskmanager.test.settings-unread".into(),
                AppState {
                    sampler: crate::sampler::Sampler::inactive(),
                    elevated: false,
                    task_manager_start: false,
                    meta: alcor_core::meta::MetaStore::inactive(),
                    signatures: alcor_core::signatures::SignatureStore::inactive(),
                    signature_checks: false,
                    services: alcor_core::services::ServiceCatalog::default(),
                    rules: std::sync::Arc::new(alcor_service::RuleRunner::inactive()),
                },
                store,
                crate::hotkey::HotkeyState::default(),
                crate::Latest::default(),
                crate::HistoryDir {
                    path: std::sync::RwLock::new(active),
                    default: history.clone(),
                    recording_allowed: false,
                },
                updates,
            )
        };
        let watch = |host: &Host, action| execute(host, AppCommand::WatchProcess { action });
        let move_history = |host: &Host| {
            execute(
                host,
                AppCommand::HistoryMove {
                    dir: moved.display().to_string(),
                    move_records: true,
                },
            )
        };

        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let unread = host(SettingsStore::load_waiting(file.clone(), Duration::ZERO));
        let view = unwrap_settings(execute(&unread, AppCommand::GetSettings).unwrap());
        assert!(view.unread);
        assert!(
            !view.history,
            "the settings page reports that history is recording"
        );
        assert!(
            !view.hotkey_enabled,
            "the settings page reports an active global hotkey"
        );
        assert!(
            !view.update_check,
            "the settings page reports automatic checks are enabled"
        );
        assert!(!moved.exists());
        assert!(matches!(
            crate::shell::hotkey::set(&unread, "Ctrl+Alt+KeyK"),
            Err(crate::hotkey::HotkeyError::SaveFailed)
        ));
        crate::async_runtime::block_on(updater::check(&unread));
        let status = updater::status(&unread);
        assert!(matches!(status.state, updater::UpdatePhase::Disabled));
        assert!(status.checked_at.is_none());
        drop(held);
        let _ = (watch, move_history);
        assert_eq!(std::fs::read(history.join(day)).unwrap(), b"default");
        assert_eq!(std::fs::read(configured.join(day)).unwrap(), b"configured");
        assert_eq!(std::fs::read(&file).unwrap(), before);

        let read = host(SettingsStore::load(file.clone()));
        let view = unwrap_settings(execute(&read, AppCommand::GetSettings).unwrap());
        assert!(!view.unread && !view.hotkey_enabled);
        assert_eq!(view.theme, crate::settings::Theme::Light);
        assert_eq!(view.history_keep_days, Some(365));
        assert_eq!(view.history_dir.as_ref(), Some(&configured));
        std::fs::remove_dir_all(root).unwrap();
    }
}
