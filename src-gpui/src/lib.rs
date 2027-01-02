// Superseded upstream Argus stage/history compatibility items and test-only
// helpers remain intact; keep unused_imports/unused_variables/unused_mut active.
#![allow(dead_code)]

mod activation;
mod admin;
mod app_command;
mod async_runtime;
mod automation;
mod autostart;
mod catalog;
mod commands;

mod diagnostics;
mod disk_reads;
mod errors;
mod explorer;
mod frontend;
mod hotkey;
mod installer;
mod instance;
mod leftovers;
mod logging;
mod memory_pressure;
mod native_runtime;
mod packaging;
mod platform;
mod regional;
mod sampler;
mod settings;
mod shell;
mod subclass;
#[cfg(target_os = "windows")]
mod system_fonts;
mod tasks;
mod tray_anchor;
mod update_check;
mod update_signature;
mod update_state;
mod update_transport;
mod updater;
mod window_motion;
mod window_picker;
mod window_state;

include!(concat!(env!("OUT_DIR"), "/taskmgr-assets.rs"));

use alcor_core::signatures::SignatureStore;
use alcor_core::{Collector, MetaStore, Snapshot, services::ServiceCatalog};
use alcor_service::RuleRunner;
use native_runtime::{Channel, Host};
use sampler::{Control, Sampler};
use settings::SettingsStore;
use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};
static TASKMGR_COMPLETED: AtomicBool = AtomicBool::new(false);
static NETWORK_OWNED: AtomicBool = AtomicBool::new(false);
static NETWORK_SESSION: OnceLock<String> = OnceLock::new();
pub(crate) fn stop_network_session() {
    if NETWORK_OWNED.swap(false, Ordering::AcqRel)
        && let Some(session) = NETWORK_SESSION.get()
    {
        alcor_core::net_process::stop_session(session);
    }
}
pub struct HistoryDir {
    path: RwLock<PathBuf>,
    default: PathBuf,
    recording_allowed: bool,
}
impl HistoryDir {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, PathBuf> {
        self.path.read().unwrap_or_else(|e| e.into_inner())
    }
}
pub struct AppState {
    sampler: Sampler,
    elevated: bool,
    task_manager_start: bool,
    meta: Arc<MetaStore>,
    signatures: Arc<SignatureStore>,
    /// Whether signatures may be checked in the background: not in a test
    /// instance, which would read the desktop's programs beside every check.
    signature_checks: bool,
    services: ServiceCatalog,
    rules: Arc<RuleRunner>,
}
#[derive(Default)]
pub struct Latest(pub RwLock<Option<Arc<Snapshot>>>);
#[derive(Clone)]
pub struct Options {
    pub hidden: bool,
    pub identifier: String,
    pub fixture: Option<PathBuf>,
    pub page: String,
    pub stop_after: Option<u64>,
    pub test: bool,
    pub control_stdin: bool,
    pub width: f32,
    pub height: f32,
}
impl Options {
    fn parse() -> Self {
        let args: Vec<_> = std::env::args().collect();
        let value = |name: &str| {
            args.iter()
                .position(|s| s == name)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        let fixture = value("--fixture").map(PathBuf::from);
        let identifier = value("--identifier").unwrap_or_else(default_identifier);
        let window = &alcor_app::config::manifest()["window"];
        Self {
            hidden: args.iter().any(|s| s == "--hidden"),
            test: args.iter().any(|s| s == "--test") || fixture.is_some(),
            control_stdin: args.iter().any(|s| s == "--control-stdin"),
            identifier,
            fixture,
            page: value("--page").unwrap_or_default(),
            stop_after: value("--stop-after").and_then(|s| s.parse().ok()),
            width: value("--width")
                .and_then(|s| s.parse().ok())
                .unwrap_or(window["width"].as_f64().expect("configured window width") as f32),
            height: value("--height")
                .and_then(|s| s.parse().ok())
                .unwrap_or(window["height"].as_f64().expect("configured window height") as f32),
        }
    }
}

/// The identifier this program has without `--identifier`.
pub(crate) fn default_identifier() -> String {
    if cfg!(debug_assertions) {
        alcor_app::config::development_identifier(env!("CARGO_MANIFEST_DIR"))
    } else {
        alcor_app::config::identifier().into()
    }
}

pub fn run() -> anyhow::Result<()> {
    // Development builds never install the per-account administrator grant.
    alcor_service::admin::configure_support(!cfg!(debug_assertions));
    for mode in [
        updater::run_mode,
        update_check::run_mode,
        packaging::run_mode,
        installer::run_mode,
        explorer::run_mode,
        tasks::run_mode,
        alcor_app::reveal::run_mode,
    ] {
        if let Some(code) = mode() {
            std::process::exit(code);
        }
    }
    if let Some(code) = alcor_service::taskmgr::run_mode(ASSETS) {
        std::process::exit(code);
    }
    if let Some(code) = alcor_service::run_mode() {
        std::process::exit(code);
    }
    let mut options = Options::parse();
    anyhow::ensure!(
        !options.test
            || (!options
                .identifier
                .eq_ignore_ascii_case(alcor_app::config::identifier())
                && !options.identifier.eq_ignore_ascii_case(
                    &alcor_app::config::development_identifier(env!("CARGO_MANIFEST_DIR"))
                )),
        "tests require an isolated identifier"
    );
    anyhow::ensure!(
        alcor_app::config::valid_identifier(&options.identifier),
        "invalid application identifier"
    );
    anyhow::ensure!(
        options.width.is_finite()
            && options.height.is_finite()
            && options.width > 0.
            && options.height > 0.,
        "invalid window dimensions"
    );
    // An AI client's bridge: before the administrator start, which would
    // elevate it, and before the single instance, which it is not.
    if let Some(code) = automation::run_mode(&options.identifier) {
        std::process::exit(code);
    }
    let _ = NETWORK_SESSION.set(format!(
        "{} Network ({})",
        alcor_app::config::product_name(),
        options.identifier
    ));
    if let Some(code) = alcor_service::admin::run_mode(&options.identifier) {
        std::process::exit(code);
    }
    let paths = native_runtime::Paths::new(options.identifier.clone());
    if !options.test {
        if let Ok(data_dir) = paths.app_local_data_dir() {
            alcor_app::settings::set_portable_data_dir(data_dir);
        }
    }
    if std::env::args().any(|a| leftovers::is_close_arg(&a)) {
        leftovers::close_copies(&options.identifier);
        return Ok(());
    }
    let launch_args = std::env::args().collect::<Vec<_>>();
    let is_taskmgr_entry = launch_args
        .iter()
        .any(|a| a == alcor_service::taskmgr::ready::ARG);
    // When Alcor is already running and Ctrl+Shift+Esc launches the Task Manager
    // interface copy, hand off directly via WM_COPYDATA before invoking the
    // scheduled-task administrator detour.
    let _owner = if is_taskmgr_entry && instance::running(&options.identifier) {
        match instance::acquire(&options.identifier, &launch_args) {
            Ok(Some(owner)) => owner,
            Ok(None) => return Ok(()),
            Err(error) => {
                error.report();
                return Err(anyhow::anyhow!(
                    "single-instance startup failed: HRESULT={:#x}",
                    error.code().0
                ));
            }
        }
    } else {
        if admin::route(&options.identifier, &launch_args) {
            return Ok(());
        }
        match instance::acquire(&options.identifier, &launch_args) {
            Ok(Some(owner)) => owner,
            Ok(None) => return Ok(()),
            Err(error) => {
                error.report();
                return Err(anyhow::anyhow!(
                    "single-instance startup failed: HRESULT={:#x}",
                    error.code().0
                ));
            }
        }
    };
    alcor_core::qos::apply_process_low_power_policy();
    catalog::register();
    platform::register_view_providers();
    // A start that shows no window waits longer for a file another program
    // holds: mostly the start at sign-in, which no one waits for.
    let settings = SettingsStore::load_waiting(
        paths.app_config_dir()?.join("settings.json"),
        SettingsStore::read_patience(options.hidden),
    );
    let initial_settings = settings.get();
    catalog::set_locale(initial_settings.language.resolve());
    // Before the event loop creates the graphics device.
    settings::apply_graphics_settings(&initial_settings);
    // A test instance answers its test controls alone: the pointer of whoever
    // uses the desktop neither hovers, clicks, scrolls nor activates it.
    gpui_kit::gpui::set_windows_system_pointer_ignored(options.test);
    logging::init(
        paths.app_log_dir()?.join("diagnostics"),
        std::env::args().any(|arg| arg == "--startup-trace"),
    )?;
    // Read before the log opened, the failure was not logged then.
    if let Some(failure) = settings.start_failure() {
        alcor_core::diagnostics::warn("read settings", failure);
        log::warn!("settings: not read at start; this run uses the defaults and saves nothing");
    }
    log::info!(
        "Alcor {} started; renderer=GPUI; hardware_acceleration={}; graphics_adapter={}; hidden={}; isolated_test={}",
        env!("ALCOR_VERSION"),
        initial_settings.hardware_acceleration,
        settings::graphics_adapter_log(&initial_settings.graphics_adapter),
        options.hidden,
        options.test
    );
    let elevated = alcor_core::privilege::is_elevated();
    diagnostics::log_environment(elevated);
    if let Err(session) = platform::require_interactive_desktop() {
        log::error!(
            "cannot start desktop interface: window station is not interactive; session={}; station_flags={}",
            session.session_label(),
            session.station_flags_label(),
        );
        log::logger().flush();
        return Err(anyhow::anyhow!("{session}"));
    }
    if !options.test {
        diagnostics::log_privileged_state();
        alcor_core::privilege::raise_self_priority();
        if elevated {
            alcor_core::privilege::enable_debug_privilege();
        }
        admin::follow_layout_once(&options.identifier, elevated);
    }
    let local_data = paths.app_local_data_dir()?;
    let meta = alcor_core::diagnostics::startup_phase("host.metadata", MetaStore::new);
    // A fixture's programs are made up: there is nothing to check.
    let signatures = if options.fixture.is_some() {
        SignatureStore::inactive()
    } else {
        SignatureStore::new(Some(local_data.join("signatures.json")))
    };
    let signature_checks =
        !options.test || std::env::var_os("ALCOR_TEST_SIGNATURES").is_some_and(|v| v == "1");
    let rules = Arc::new(RuleRunner::spawn(elevated));
    let sampler = if options.fixture.is_some() {
        log::info!(target: "alcor_startup", "phase=host.sampler; fixture=true; native_collection=false");
        Sampler::inactive()
    } else {
        Sampler::spawn(
            {
                let meta = meta.clone();
                let signatures = signatures.clone();
                let test = options.test;
                move || {
                    let mut collector =
                        alcor_core::diagnostics::startup_phase("collector.construct", || {
                            Collector::new(meta)
                        });
                    collector.set_signatures(signatures);
                    if !test {
                        let owned = collector.enable_process_network(
                            NETWORK_SESSION.get().expect("network identity initialized"),
                        );
                        NETWORK_OWNED.store(owned, Ordering::Release);
                    }
                    collector
                }
            },
            rules.clone(),
        )
    };
    let task_manager_start =
        alcor_service::taskmgr::ready::queue(&std::env::args().collect::<Vec<_>>());
    options.hidden |= task_manager_start;
    let app_state = AppState {
        sampler,
        elevated,
        task_manager_start,
        meta,
        signatures,
        signature_checks,
        services: ServiceCatalog::default(),
        rules,
    };
    let saved = settings.get();
    let unread = settings.unread();
    // Before the interface restores a disk's details page and reads for it.
    disk_reads::install(&local_data);
    let history_path = local_data.join("history");
    let history_dir = HistoryDir {
        path: RwLock::new(history_path.clone()),
        default: history_path,
        recording_allowed: false,
    };
    let (updates, update_worker) = updater::init_updates(&options.identifier, unread);
    let host = Host::new(
        options.identifier.clone(),
        app_state,
        settings,
        hotkey::HotkeyState::default(),
        Latest::default(),
        history_dir,
        updates,
    );
    let state = host.app();
    if !options.test {
        state.rules.set_rules(saved.rules.clone());
        if platform::KERNEL_SENSORS_SUPPORTED {
            state
                .sampler
                .send(Control::SetKernelSensors(saved.kernel_sensors));
        }
    }
    state.sampler.send(saved.background_intervals());
    state.sampler.send(Control::Subscribe(Channel::new({
        let host = host.clone();
        let test = options.test;
        move |snapshot: Snapshot| {
            diagnostics::log_hardware_once(&snapshot);
            if !test || shell::test_tray_delay().is_some() {
                shell::set_tray_reading(&snapshot);
            }
            *host.latest().0.write().unwrap() = Some(Arc::new(snapshot));
            host.wake();
            Ok(())
        }
    })));
    if !options.test {
        automation::apply(&host, saved.ai_access);
    }
    if task_manager_start && !options.test {
        let host = host.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(15));
            if !TASKMGR_COMPLETED.load(Ordering::Acquire) {
                log::error!("task manager launch timed out before first frame");
                host.exit(1);
            }
        });
    }
    if update_worker && !options.test {
        updater::start(&host);
    }
    options.hidden |= updater::take_relaunch_hidden(&host);
    if let Some(seconds) = options.stop_after {
        let host = host.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            host.exit(0);
        });
    }
    let output = alcor_core::diagnostics::startup_phase("graphics.event-loop", || {
        frontend::run(host.clone(), options)
    });
    shutdown_all(&host);
    stop_network_session();
    output
}

/// Writes the settings changed on the interface thread and not yet saved
/// (they are saved in the background), waiting for a save in progress.
/// Every exit comes here: the quit handlers, the end of `run`, `exit_now`.
pub(crate) fn flush_settings(host: &native_runtime::HostServices) {
    // A failure is logged where the file is written.
    let _ = host.settings().flush();
}

/// Leaves the process at once. `std::process::exit` skips the handlers of an
/// ordinary quit, so what they write and stop is written and stopped here.
pub(crate) fn exit_now(host: &Host) -> ! {
    window_state::flush();
    disk_reads::finish();
    shutdown_all(host);
    stop_network_session();
    frontend::flush_preferences();
    log::logger().flush();
    std::process::exit(0)
}

pub fn shutdown_all(host: &native_runtime::HostServices) {
    automation::shutdown();
    flush_settings(host);
    host.app().sampler.shutdown();
    shell::shutdown(host);
    instance::shutdown(host);
}
