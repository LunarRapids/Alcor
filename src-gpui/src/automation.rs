//! AI access on Windows: the pipe this instance answers AI clients on while
//! the setting is on, what it answers from, the state the settings page
//! shows, and the bridge an AI client starts (`alcor --mcp`). The questions,
//! answers and MCP itself are `alcor_app::automation`'s; the pipe is
//! `alcor_service::user_pipe`.
//!
//! The pipe exists only while AI access is on. Answering reads the latest
//! sample and the history files: it never samples again, wakes the interface
//! or touches a disk's details.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use alcor_app::automation::answers::{self, Sources};
use alcor_app::automation::format::{local_offset, now_ms};
use alcor_app::automation::protocol::{self, PROTOCOL, Query, Request};
use alcor_app::automation::{AccessStatus, LastAccess, Refusal, Reply, mcp};
use alcor_core::services::ServiceInfo;
use alcor_core::startup::StartupItem;
use alcor_core::{BirthTime, ProcessBirthMs, Snapshot};
use alcor_service::user_pipe;
use serde_json::{Value, json};

use crate::native_runtime::Host;

/// How long a bridge waits while the instance answers another client.
const BUSY_WAIT: Duration = Duration::from_secs(10);
/// How long a bridge waits for an answer: a year of history takes seconds.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

struct Server {
    stopper: user_pipe::Stopper,
    thread: JoinHandle<()>,
}

struct State {
    server: Option<Server>,
    /// Why the pipe could not be opened or stopped answering.
    failure: Option<u32>,
    last: Option<LastAccess>,
}

static STATE: Mutex<State> = Mutex::new(State {
    server: None,
    failure: None,
    last: None,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Opens the pipe or closes it, as the setting says. Opening again after a
/// failure tries again.
pub fn apply(host: &Host, on: bool) {
    let mut state = state();
    if on {
        if state
            .server
            .as_ref()
            .is_some_and(|server| !server.thread.is_finished())
        {
            return;
        }
        match start(host) {
            Ok(server) => {
                state.server = Some(server);
                state.failure = None;
                log::info!("AI access: listening");
            }
            Err(code) => {
                state.server = None;
                state.failure = Some(code);
                log::warn!("AI access: the pipe could not be opened; error={code}");
            }
        }
    } else {
        state.failure = None;
        let Some(server) = state.server.take() else {
            return;
        };
        server.stopper.stop();
        // The thread notes its last answer under the same lock.
        drop(state);
        let _ = server.thread.join();
        log::info!("AI access: stopped");
    }
}

/// Stops answering at exit, without waiting for an answer in progress.
pub fn shutdown() {
    if let Some(server) = state().server.as_ref() {
        server.stopper.stop();
    }
}

/// What the settings page shows.
pub fn status(host: &Host) -> AccessStatus {
    let state = state();
    let (program, args) = command(&host.config().identifier);
    AccessStatus {
        listening: state
            .server
            .as_ref()
            .is_some_and(|server| !server.thread.is_finished()),
        failure: state.failure,
        program: program.to_string_lossy().into_owned(),
        args,
        last: state.last.clone(),
    }
}

/// What an AI client is to start: `program` for the running image, with
/// `--mcp`, and the identifier where it is not the program's own.
fn command(identifier: &str) -> (PathBuf, Vec<String>) {
    let exe = std::env::current_exe().unwrap_or_default();
    let running = if alcor_service::admin::is_copy(&exe, identifier) {
        Running::AdminCopy
    } else if alcor_service::taskmgr::is_interface_copy(&exe) {
        Running::InterfaceCopy
    } else {
        Running::Program
    };
    let program = program(
        exe,
        running,
        || alcor_service::admin::source(identifier),
        || crate::autostart::installed(alcor_app::config::product_name()),
    );
    let mut args = vec!["--mcp".to_owned()];
    if identifier != crate::default_identifier() {
        args.extend(["--identifier".to_owned(), identifier.to_owned()]);
    }
    (program, args)
}

/// What the running image is.
#[derive(Clone, Copy)]
enum Running {
    Program,
    /// An administrator copy, which updates replace.
    AdminCopy,
    /// The Task Manager replacement's interface copy, which is removed once
    /// the replacement is restored.
    InterfaceCopy,
}

/// The program an AI client is to start for the running image `exe`: a
/// copy's original, which lasts (an administrator copy's `source`, the
/// `installed` alcor.exe for an interface copy), or `exe` itself, as well
/// where the original is not known.
fn program(
    exe: PathBuf,
    running: Running,
    source: impl FnOnce() -> Option<PathBuf>,
    installed: impl FnOnce() -> Option<PathBuf>,
) -> PathBuf {
    match running {
        Running::Program => None,
        Running::AdminCopy => source(),
        Running::InterfaceCopy => installed(),
    }
    .unwrap_or(exe)
}

fn start(host: &Host) -> Result<Server, u32> {
    let name = user_pipe::name(&host.config().identifier)?;
    let listener = user_pipe::Listener::open(&name)?;
    let stopper = listener.stopper();
    let sources = HostSources {
        host: host.clone(),
        folders: user_folders(),
        client: Mutex::new(None),
    };
    let thread = std::thread::Builder::new()
        .name("alcor-ai-access".into())
        .spawn(move || {
            let served = listener.serve(protocol::MAX_REQUEST, |request, bridge| {
                respond(&sources, request, bridge)
            });
            if let Err(code) = served {
                log::warn!("AI access: the pipe stopped answering; error={code}");
                state().failure = Some(code);
            }
        })
        .map_err(|_| 8u32)?;
    Ok(Server { stopper, thread })
}

fn respond(sources: &HostSources, request: &[u8], bridge: user_pipe::Client) -> Vec<u8> {
    let reply = match protocol::read_request(request) {
        Err(reply) => reply,
        Ok(request) => {
            let reply = match answers::answer(&request.query, sources) {
                Ok(answer) => Reply::Answer(answer),
                Err((reason, message)) => Reply::refused(reason, message),
            };
            let client = sources.client(bridge);
            state().last = Some(LastAccess {
                at: now_ms(),
                client,
            });
            reply
        }
    };
    match serde_json::to_vec(&reply) {
        Ok(bytes) if bytes.len() <= protocol::MAX_REPLY => bytes,
        _ => serde_json::to_vec(&Reply::refused(
            Refusal::Invalid,
            "The answer is too long. Ask for fewer rows or a shorter range.",
        ))
        .unwrap_or_default(),
    }
}

/// The folders whose names give the user's account away, longest first.
fn user_folders() -> Vec<(String, &'static str)> {
    let mut folders: Vec<(String, &'static str)> = ["LOCALAPPDATA", "APPDATA", "USERPROFILE"]
        .into_iter()
        .filter_map(|variable| {
            let folder = std::env::var(variable).ok()?;
            (!folder.trim().is_empty()).then_some((folder, variable))
        })
        .collect();
    folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.len()));
    folders
}

struct HostSources {
    host: Host,
    folders: Vec<(String, &'static str)>,
    /// The bridge last asking and the client that started it.
    client: Mutex<Option<(u32, ProcessBirthMs, String)>>,
}

impl HostSources {
    fn client(&self, bridge: user_pipe::Client) -> Option<String> {
        let snapshot = self.snapshot()?;
        let mut known = self.client.lock().unwrap_or_else(|e| e.into_inner());
        cached_client(&mut known, &snapshot, bridge.pid, bridge.started)
    }
}

/// The client that started the bridge `bridge`, which started at `started`
/// as it connected. None, for the settings page's general name, unless the
/// cache or the sample holds that very process: either may still hold an
/// earlier one of the same PID.
fn cached_client(
    known: &mut Option<(u32, ProcessBirthMs, String)>,
    snapshot: &Snapshot,
    bridge: u32,
    started: Option<ProcessBirthMs>,
) -> Option<String> {
    let started = started.filter(|at| matches!(at.birth(), BirthTime::Verified(_)))?;
    if let Some((pid, birth, name)) = known.as_ref()
        && (*pid, *birth) == (bridge, started)
    {
        return Some(name.clone());
    }
    let listed = snapshot.processes.iter().find(|p| p.pid == bridge)?;
    if listed.create_time != started {
        return None;
    }
    let name = answers::client_of(snapshot, bridge)?;
    *known = Some((bridge, started, name.clone()));
    Some(name)
}

impl Sources for HostSources {
    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.host
            .latest()
            .0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn services(&self) -> Result<Vec<ServiceInfo>, String> {
        alcor_app::commands::list_services(&self.host.app().services)
            .map_err(|_| "The list of Windows services could not be read.".to_owned())
    }

    fn startup(&self) -> Vec<StartupItem> {
        alcor_app::commands::list_startup(&self.host.app().meta)
    }

    fn now(&self) -> i64 {
        now_ms()
    }

    fn offset_at(&self, ms: i64) -> i32 {
        local_offset(ms)
    }

    fn folders(&self) -> &[(String, &'static str)] {
        &self.folders
    }

    fn gaming_telemetry(&self) -> Value {
        let settings = self.host.settings().get();
        if !settings.alcor.game_features_enabled {
            return json!({ "source": "disabled" });
        }
        let (etw_snap, cached_rtss) = crate::shell::alcor_telemetry::latest_fps_for_telemetry();
        let rtss_snap = cached_rtss.or_else(|| {
            if settings.alcor.rtss.enabled {
                crate::shell::alcor_rtss::poll_sample(&settings.alcor.rtss)
            } else {
                None
            }
        });
        let r1 = |v: f32| (v > 0.0 && v.is_finite()).then(|| (v * 10.0).round() / 10.0);
        let r2 = |v: f32| (v > 0.0 && v.is_finite()).then(|| (v * 100.0).round() / 100.0);
        if let Some(r) = rtss_snap {
            return json!({
                "source": "rtss",
                "fps": r1(r.fps),
                "frametimeMs": r2(r.frametime_ms),
                "low1Fps": r1(r.low_1_fps),
                "low01Fps": r1(r.low_01_fps),
                "avgFps": r1(r.avg_fps),
                "graphicsApi": r.api,
            });
        }
        if let Some(f) = etw_snap.filter(|f| f.active) {
            return json!({
                "source": "etw",
                "fps": r1(f.fps),
                "low1Fps": r1(f.fps_1_percent_low),
                "frametimeMs": r2(f.frametime_ms),
                "processName": if f.process_name.is_empty() { None } else { Some(f.process_name) },
            });
        }
        json!({ "source": "idle", "fps": null })
    }

    fn system_specs(&self) -> Value {
        static CACHED_INV: std::sync::OnceLock<alcor_core::hardware::HardwareInventory> =
            std::sync::OnceLock::new();
        let inv = CACHED_INV.get_or_init(alcor_core::hardware::collect_hardware_inventory);
        json!({
            "boardManufacturer": inv.board_manufacturer,
            "boardProduct": inv.board_product,
            "osName": inv.os_name,
            "osDetail": inv.os_detail,
            "memoryModules": inv.memory_modules,
            "monitors": inv.monitors,
            "audioDevices": inv.audio_devices,
        })
    }

    fn recording_status(&self) -> Value {
        crate::shell::alcor_runtime::mcp_recording_status(&self.host)
    }

    fn health_audit(&self) -> Value {
        let hung = crate::shell::alcor_window_ctrl::scan_hung_pids();
        let startup_missing: Vec<Value> = self
            .startup()
            .into_iter()
            .filter(|s| !s.exists)
            .map(|s| {
                json!({
                    "name": s.name,
                    "location": s.location,
                    "enabled": s.enabled,
                })
            })
            .collect();
        let (leaks, top_net): (Value, Vec<Value>) = if let Some(snap) = self.snapshot() {
            let mut net_rows: Vec<_> = snap
                .processes
                .iter()
                .filter(|p| p.net_received.saturating_add(p.net_sent) > 0)
                .collect();
            net_rows.sort_by(|a, b| {
                b.net_received
                    .saturating_add(b.net_sent)
                    .cmp(&a.net_received.saturating_add(a.net_sent))
            });
            let top: Vec<Value> = net_rows
                .into_iter()
                .take(10)
                .map(|p| {
                    json!({
                        "pid": p.pid,
                        "name": p.name.as_ref(),
                        "rxKiBps": (p.net_received as f64 / 1024.0 * 10.0).round() / 10.0,
                        "txKiBps": (p.net_sent as f64 / 1024.0 * 10.0).round() / 10.0,
                    })
                })
                .collect();
            let leaks_val = serde_json::to_value(&snap.leaks).unwrap_or(Value::Array(vec![]));
            (leaks_val, top)
        } else {
            (Value::Array(vec![]), vec![])
        };
        json!({
            "hungWindows": hung.into_iter().map(|(pid, _)| json!({ "pid": pid })).collect::<Vec<_>>(),
            "missingStartupItems": startup_missing,
            "leaks": leaks,
            "topNetworkProcesses": top_net,
        })
    }

    fn monitor_layout(&self) -> Value {
        let s = self.host.settings().get();
        let default_name = alcor_core::tr!("components.alcor.presets.defaultName");
        let display_name = |name: &str| {
            if name.trim().is_empty() {
                default_name.clone()
            } else {
                name.to_owned()
            }
        };
        json!({
            "desktopMonitor": {
                "enabled": s.desktop_monitor.enabled,
                "autoOpenedByGame": crate::shell::alcor_runtime::is_game_auto_open_desk_active(),
                "minimalMode": s.alcor.desktop_minimal_mode,
                "minimalForm": s.alcor.desktop_minimal_form,
                "activePresetId": s.alcor.desktop_active_preset_id,
                "minimalActivePresetId": s.alcor.active_minimal_preset_id(s.alcor.desktop_minimal_form),
                "minimalGridActivePresetId": s.alcor.desktop_minimal_grid_active_preset_id,
                "minimalStripActivePresetId": s.alcor.desktop_minimal_strip_active_preset_id,
                "presets": s.alcor.desktop_presets.iter().map(|p| json!({ "id": p.id, "name": display_name(&p.name) })).collect::<Vec<_>>(),
                "minimalPresets": s.alcor.desktop_minimal_presets.iter().map(|p| json!({ "id": p.id, "name": display_name(&p.name), "form": p.form })).collect::<Vec<_>>(),
                "minimalStripGroups": s.alcor.desktop_minimal_strip_groups,
                "minimalStripSeparator": s.alcor.desktop_minimal_strip_separator,
                "opacity": s.desktop_monitor.opacity,
                "minimalOpacity": s.alcor.minimal_opacity(s.alcor.desktop_minimal_form),
            },
            "taskbarMonitor": {
                "enabled": s.taskbar_monitor.enabled,
                "style": s.taskbar_monitor.style,
                "place": s.taskbar_monitor.place,
                "opacity": s.taskbar_monitor.opacity,
                "display": s.taskbar_monitor.display,
            },
            "taskbarMedia": {
                "enabled": s.alcor.media.enabled,
                "place": s.alcor.media.place,
                "display": s.alcor.media.display,
            },
        })
    }

    fn execute_control(&self, query: &Query) -> Result<Value, answers::Refused> {
        let settings = self.host.settings().get();
        match query {
            Query::ConfigureDesktopMonitor { payload } => {
                if !settings.alcor.mcp_allow_components {
                    return Err((
                        Refusal::Unavailable,
                        "Permission denied: enable 'Components & capture control' in Alcor Settings -> Permissions & system -> AI access (MCP).".to_owned(),
                    ));
                }
                if let Some(form) = payload.get("minimalForm").and_then(Value::as_str)
                    && !matches!(form, "grid" | "strip")
                {
                    return Err((
                        Refusal::Invalid,
                        format!("Unsupported minimalForm '{form}' (expected 'grid' or 'strip')."),
                    ));
                }
                let parsed_strip_groups = if let Some(raw_groups) = payload.get("stripGroups") {
                    let groups = serde_json::from_value::<
                        Vec<alcor_app::settings::MinimalStripGroup>,
                    >(raw_groups.clone())
                    .map_err(|_| {
                        (
                            Refusal::Invalid,
                            "Invalid `stripGroups` array format.".to_owned(),
                        )
                    })?;
                    if groups.is_empty() {
                        return Err((
                            Refusal::Invalid,
                            "`stripGroups` must contain at least one group.".to_owned(),
                        ));
                    }
                    Some(groups)
                } else {
                    None
                };
                // Validate presetId before persisting so nonexistent IDs return an explicit error.
                let target_minimal = payload
                    .get("minimalMode")
                    .and_then(Value::as_bool)
                    .unwrap_or(settings.alcor.desktop_minimal_mode);
                if let Some(pid) = payload.get("presetId").and_then(Value::as_str) {
                    let exists = if target_minimal {
                        settings
                            .alcor
                            .desktop_minimal_presets
                            .iter()
                            .any(|p| p.id == pid)
                    } else {
                        settings.alcor.desktop_presets.iter().any(|p| p.id == pid)
                    };
                    if !exists {
                        return Err((
                            Refusal::Invalid,
                            format!("Unknown desktop monitor presetId '{pid}'."),
                        ));
                    }
                }
                let enabled_override = payload.get("enabled").and_then(Value::as_bool);
                let updated = self
                    .host
                    .settings()
                    .update(|s| {
                        if let Some(v) = enabled_override {
                            s.desktop_monitor.enabled = v;
                        }
                        if let Some(v) = payload.get("minimalMode").and_then(Value::as_bool) {
                            s.alcor.desktop_minimal_mode = v;
                        }
                        if let Some(form) = payload.get("minimalForm").and_then(Value::as_str) {
                            s.alcor.desktop_minimal_form = match form {
                                "strip" => alcor_app::settings::MinimalLayoutForm::Strip,
                                _ => alcor_app::settings::MinimalLayoutForm::Grid,
                            };
                        }
                        if let Some(pid) = payload.get("presetId").and_then(Value::as_str) {
                            if s.alcor.desktop_minimal_mode {
                                s.apply_minimal_desktop_preset(pid);
                            } else {
                                s.apply_desktop_preset(pid);
                            }
                        }
                        if let Some(v) = payload.get("opacity").and_then(Value::as_u64) {
                            let op = v.clamp(5, 100) as u8;
                            if s.alcor.desktop_minimal_mode {
                                let form = s.alcor.desktop_minimal_form;
                                s.alcor.set_minimal_opacity(form, op);
                            } else {
                                s.desktop_monitor.opacity = op;
                            }
                        }
                        if let Some(v) = payload.get("transparent").and_then(Value::as_bool) {
                            if s.alcor.desktop_minimal_mode {
                                let form = s.alcor.desktop_minimal_form;
                                s.alcor.set_minimal_transparent(form, v);
                            } else {
                                s.alcor.desktop_transparent = v;
                            }
                        }
                        if let Some(v) = payload.get("fontScalePct").and_then(Value::as_u64) {
                            let sc = v.clamp(65, 180) as u8;
                            if s.alcor.desktop_minimal_mode {
                                let form = s.alcor.desktop_minimal_form;
                                s.alcor.set_minimal_font_scale_pct(form, sc);
                            } else {
                                s.alcor.desktop_font_scale_pct = sc;
                            }
                        }
                        if let Some(v) = payload.get("sectionGap").and_then(Value::as_u64) {
                            let gap = v.min(24) as u8;
                            if s.alcor.desktop_minimal_mode {
                                let form = s.alcor.desktop_minimal_form;
                                s.alcor.set_minimal_section_gap(form, gap);
                            } else {
                                s.alcor.desktop_section_gap = gap;
                            }
                        }
                        if let Some(v) = payload.get("stripSeparator").and_then(Value::as_bool) {
                            s.alcor.desktop_minimal_strip_separator = v;
                        }
                        if let Some(groups) = parsed_strip_groups.clone() {
                            s.alcor.desktop_minimal_strip_groups = groups;
                        }
                        if s.alcor.desktop_minimal_mode {
                            s.sync_active_minimal_preset_from_live();
                        } else {
                            s.sync_active_desk_preset_from_live();
                        }
                    })
                    .map_err(|e| (Refusal::Unavailable, format!("{e:?}")))?;
                if let Some(v) = enabled_override {
                    crate::shell::alcor_runtime::on_manual_desk_toggle(v);
                }
                crate::shell::alcor_runtime::clear_runtime_desk_preset_override();
                crate::shell::alcor_runtime::apply_settings(&self.host, &updated.alcor);
                self.host
                    .emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                Ok(json!({ "ok": true, "layout": self.monitor_layout() }))
            }
            Query::ConfigureTaskbarMonitor { payload } => {
                if !settings.alcor.mcp_allow_components {
                    return Err((
                        Refusal::Unavailable,
                        "Permission denied: enable 'Allow component layout & capture control' in Alcor Settings -> Permissions & system -> AI access (MCP).".to_owned(),
                    ));
                }
                if let Some(st) = payload.get("style").and_then(Value::as_str)
                    && !matches!(st, "labels" | "curves" | "capsules" | "figures" | "graphs")
                {
                    return Err((
                        Refusal::Invalid,
                        format!(
                            "Unsupported taskbar monitor style '{st}' (expected 'labels', 'curves', 'capsules', 'figures', or 'graphs')."
                        ),
                    ));
                }
                if let Some(pl) = payload.get("place").and_then(Value::as_str)
                    && !matches!(pl, "tray" | "start")
                {
                    return Err((
                        Refusal::Invalid,
                        format!(
                            "Unsupported taskbar monitor place '{pl}' (expected 'tray' or 'start')."
                        ),
                    ));
                }
                let updated = self
                    .host
                    .settings()
                    .update(|s| {
                        if let Some(v) = payload.get("enabled").and_then(Value::as_bool) {
                            s.taskbar_monitor.enabled = v;
                        }
                        if let Some(st) = payload.get("style").and_then(Value::as_str) {
                            s.taskbar_monitor.style =
                                alcor_app::settings::TaskbarStyle::from(st.to_string());
                        }
                        if let Some(pl) = payload.get("place").and_then(Value::as_str) {
                            s.taskbar_monitor.place =
                                serde_json::from_value(Value::String(pl.to_string())).ok();
                        }
                        if let Some(op) = payload.get("opacity").and_then(Value::as_u64) {
                            s.taskbar_monitor.opacity = op.min(100) as u8;
                        }
                        // Enforce left/right opposite coupling with Taskbar Media Player on the same display.
                        let monitor_place = s.taskbar_monitor.place.unwrap_or_else(|| {
                            crate::shell::taskbar_usual_place(&s.taskbar_monitor.display)
                        });
                        if alcor_app::settings::same_taskbar_display(
                            &s.taskbar_monitor.display,
                            &s.alcor.media.display,
                        ) && s.alcor.media.place == monitor_place
                        {
                            s.alcor.media.place =
                                alcor_app::settings::opposite_taskbar_place(monitor_place);
                        }
                    })
                    .map_err(|e| (Refusal::Unavailable, format!("{e:?}")))?;
                crate::shell::apply_taskbar_monitor(&self.host, &updated.taskbar_monitor);
                crate::shell::alcor_runtime::apply_settings(&self.host, &updated.alcor);
                self.host
                    .emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                Ok(json!({ "ok": true, "layout": self.monitor_layout() }))
            }
            Query::ControlCapture { action } => {
                if !settings.alcor.mcp_allow_components {
                    return Err((
                        Refusal::Unavailable,
                        "Permission denied: enable 'Components & capture control' in Alcor Settings -> Permissions & system -> AI access (MCP).".to_owned(),
                    ));
                }
                if !matches!(
                    action.as_str(),
                    "startRecord"
                        | "stopRecord"
                        | "pauseRecord"
                        | "toggleReplay"
                        | "saveReplay"
                        | "screenshot"
                ) {
                    return Err((
                        Refusal::Invalid,
                        format!(
                            "Unsupported capture action '{action}' (expected one of: startRecord, stopRecord, pauseRecord, toggleReplay, saveReplay, screenshot)."
                        ),
                    ));
                }
                let host = self.host.clone();
                let act = action.clone();
                std::thread::spawn(move || match act.as_str() {
                    "startRecord" => {
                        if !crate::shell::alcor_runtime::is_recording() {
                            crate::shell::alcor_runtime::toggle_record(&host);
                        }
                    }
                    "stopRecord" => {
                        if crate::shell::alcor_runtime::is_recording() {
                            crate::shell::alcor_runtime::toggle_record(&host);
                        }
                    }
                    "pauseRecord" => crate::shell::alcor_runtime::toggle_record_pause(&host),
                    "toggleReplay" => crate::shell::alcor_runtime::toggle_replay(&host),
                    "saveReplay" => crate::shell::alcor_runtime::save_replay(&host),
                    "screenshot" => crate::shell::alcor_runtime::take_screenshot(&host),
                    _ => {}
                });
                Ok(json!({ "ok": true, "dispatched": action }))
            }
            Query::SetProcessPriority {
                pid,
                priority,
                efficiency_mode,
            } => {
                if !settings.alcor.mcp_allow_processes {
                    return Err((
                        Refusal::Unavailable,
                        "Permission denied: enable 'Process scheduling & rules' in Alcor Settings -> Permissions & system -> AI access (MCP).".to_owned(),
                    ));
                }
                let snap = self
                    .snapshot()
                    .ok_or_else(|| (Refusal::Unavailable, "No snapshot yet.".to_owned()))?;
                let proc_row = snap
                    .processes
                    .iter()
                    .find(|p| p.pid == *pid)
                    .ok_or_else(|| (Refusal::Invalid, format!("Process PID {pid} not found.")))?;
                if protocol::is_mcp_protected_process(*pid, &proc_row.name) {
                    return Err((
                        Refusal::Invalid,
                        format!(
                            "Blocked by Alcor safety policy: '{}' (PID {pid}) is a protected Windows core or Alcor process.",
                            proc_row.name
                        ),
                    ));
                }
                if let Some(pr) = priority {
                    let level = match pr.as_str() {
                        "idle" => alcor_core::actions::Priority::Idle,
                        "belowNormal" => alcor_core::actions::Priority::BelowNormal,
                        "normal" => alcor_core::actions::Priority::Normal,
                        "aboveNormal" => alcor_core::actions::Priority::AboveNormal,
                        "high" => alcor_core::actions::Priority::High,
                        _ => {
                            return Err((
                                Refusal::Invalid,
                                "Unsupported priority level.".to_owned(),
                            ));
                        }
                    };
                    alcor_core::actions::set_priority(*pid, proc_row.create_time, level)
                        .map_err(|e| (Refusal::Unavailable, format!("{e:?}")))?;
                }
                if let Some(eco) = efficiency_mode {
                    alcor_core::actions::set_efficiency_mode(*pid, proc_row.create_time, *eco)
                        .map_err(|e| (Refusal::Unavailable, format!("{e:?}")))?;
                }
                Ok(json!({ "ok": true, "pid": pid }))
            }
            Query::UpdateGameRules {
                add_whitelist,
                remove_whitelist,
                add_blacklist,
                remove_blacklist,
            } => {
                if !settings.alcor.mcp_allow_processes {
                    return Err((
                        Refusal::Unavailable,
                        "Permission denied: enable 'Process scheduling & rules' in Alcor Settings -> Permissions & system -> AI access (MCP).".to_owned(),
                    ));
                }
                let validate_rule_exe = |raw: &str,
                                         check_protected: bool|
                 -> Result<String, answers::Refused> {
                    let clean = raw.trim();
                    if clean.is_empty()
                        || clean.len() > 128
                        || clean.contains(['\\', '/', '\0', '\r', '\n', ',', ';', '"', ':'])
                    {
                        return Err((
                            Refusal::Invalid,
                            format!("Invalid executable name '{raw}'."),
                        ));
                    }
                    let normalized =
                        alcor_core::game_detect::normalize_exe_list(&[clean.to_string()]);
                    if normalized.is_empty() {
                        return Err((
                            Refusal::Invalid,
                            format!("Invalid executable name '{raw}'."),
                        ));
                    }
                    if check_protected
                        && (protocol::is_mcp_protected_process(u32::MAX, clean)
                            || normalized
                                .iter()
                                .any(|item| protocol::is_mcp_protected_process(u32::MAX, item)))
                    {
                        return Err((
                            Refusal::Invalid,
                            format!(
                                "Blocked by Alcor safety policy: '{clean}' is a protected Windows core or Alcor process."
                            ),
                        ));
                    }
                    Ok(normalized
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| clean.to_string()))
                };
                let add_wl = add_whitelist
                    .as_deref()
                    .map(|s| validate_rule_exe(s, true))
                    .transpose()?;
                let rem_wl = remove_whitelist
                    .as_deref()
                    .map(|s| validate_rule_exe(s, false))
                    .transpose()?;
                let add_bl = add_blacklist
                    .as_deref()
                    .map(|s| validate_rule_exe(s, true))
                    .transpose()?;
                let rem_bl = remove_blacklist
                    .as_deref()
                    .map(|s| validate_rule_exe(s, false))
                    .transpose()?;

                let updated = self
                    .host
                    .settings()
                    .update(|s| {
                        if let Some(ref exe) = add_wl {
                            s.alcor
                                .game_rules
                                .blacklist
                                .retain(|x| !x.eq_ignore_ascii_case(exe));
                            if !s
                                .alcor
                                .game_rules
                                .whitelist
                                .iter()
                                .any(|x| x.eq_ignore_ascii_case(exe))
                            {
                                s.alcor.game_rules.whitelist.push(exe.clone());
                            }
                        }
                        if let Some(ref exe) = rem_wl {
                            s.alcor
                                .game_rules
                                .whitelist
                                .retain(|x| !x.eq_ignore_ascii_case(exe));
                        }
                        if let Some(ref exe) = add_bl {
                            s.alcor
                                .game_rules
                                .whitelist
                                .retain(|x| !x.eq_ignore_ascii_case(exe));
                            if !s
                                .alcor
                                .game_rules
                                .blacklist
                                .iter()
                                .any(|x| x.eq_ignore_ascii_case(exe))
                            {
                                s.alcor.game_rules.blacklist.push(exe.clone());
                            }
                        }
                        if let Some(ref exe) = rem_bl {
                            s.alcor
                                .game_rules
                                .blacklist
                                .retain(|x| !x.eq_ignore_ascii_case(exe));
                        }
                    })
                    .map_err(|e| (Refusal::Unavailable, format!("{e:?}")))?;
                crate::shell::alcor_runtime::apply_settings(&self.host, &updated.alcor);
                self.host
                    .emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                Ok(json!({ "ok": true, "gameRules": updated.alcor.game_rules }))
            }
            _ => Err((Refusal::Invalid, "Not a control query.".to_owned())),
        }
    }
}

/// `alcor --mcp`: the bridge an AI client starts, speaking MCP on standard
/// input and output and asking the running Alcor. It neither elevates nor
/// becomes an instance, and writes nothing but MCP to standard output.
pub fn run_mode(identifier: &str) -> Option<i32> {
    if !std::env::args().skip(1).any(|arg| arg == "--mcp") {
        return None;
    }
    let name = match user_pipe::name(identifier) {
        Ok(name) => name,
        Err(code) => {
            eprintln!("alcor --mcp: the pipe could not be named (error {code})");
            return Some(1);
        }
    };
    let mut bridge = Bridge {
        identifier: identifier.to_owned(),
        name,
    };
    let input = std::io::stdin().lock();
    let output = std::io::stdout().lock();
    Some(match mcp::serve(input, output, &mut bridge) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{}", bridge_failure(&error));
            1
        }
    })
}

fn bridge_failure(error: &std::io::Error) -> String {
    format!("alcor --mcp: stdio: {}", alcor_core::diagnostics::io(error))
}

struct Bridge {
    identifier: String,
    name: String,
}

impl mcp::Backend for Bridge {
    fn ask(&mut self, query: &Query) -> Result<Value, String> {
        let request = serde_json::to_vec(&Request {
            protocol: PROTOCOL,
            query: query.clone(),
        })
        .map_err(|e| e.to_string())?;
        let reply = user_pipe::ask(
            &self.name,
            &request,
            protocol::MAX_REPLY,
            BUSY_WAIT,
            ANSWER_TIMEOUT,
        )
        .map_err(|code| unreachable_reason(&self.identifier, code))?;
        match serde_json::from_slice(&reply) {
            Ok(Reply::Answer(answer)) => Ok(answer),
            Ok(Reply::Refused { message, .. }) => Err(message),
            Err(_) => Err(
                "Alcor answered in a form this program cannot read: the two are different versions. Restart Alcor."
                    .to_owned(),
            ),
        }
    }

    fn now(&self) -> i64 {
        now_ms()
    }

    fn offset_at(&self, ms: i64) -> i32 {
        local_offset(ms)
    }
}

/// Why the instance could not be asked, for the model to tell the user.
fn unreachable_reason(identifier: &str, code: u32) -> String {
    match code {
        2 if crate::instance::running(identifier) => {
            "AI access (MCP) is turned off in Alcor. Turn it on under Settings > Permissions & system, then try again.".to_owned()
        }
        2 => "Alcor is not running. Start Alcor, then try again.".to_owned(),
        121 | 231 | 1460 => "Alcor is busy answering another request. Try again.".to_owned(),
        5 | 109 | 232 | 233 => "Alcor did not answer: it answers only programs of the same Windows user that are not sandboxed. Start the AI client as that user, outside any sandbox.".to_owned(),
        code => format!("Alcor could not be reached (system error {code})."),
    }
}

#[cfg(test)]
mod tests {
    use super::{Running, bridge_failure, cached_client, program};
    use alcor_core::process::ProcessRow;
    use alcor_core::{ProcessBirthMs, Snapshot};
    use std::path::PathBuf;

    #[test]
    fn a_copy_names_the_program_it_was_made_from() {
        let installed = PathBuf::from(r"C:\Program Files\Alcor\alcor.exe");
        let portable = PathBuf::from(r"D:\Contoso\Alcor\alcor.exe");
        let interface = PathBuf::from(r"C:\Program Files\Alcor Privileged\alcor-taskmgr-ui.exe");
        let admin = PathBuf::from(r"D:\Contoso\Copies\alcor-admin.exe");
        let found = |path: &PathBuf| {
            let path = path.clone();
            move || Some(path)
        };
        // The copy the Task Manager replacement starts is removed once the
        // replacement is restored; an administrator copy is replaced on updates.
        assert_eq!(
            program(
                interface.clone(),
                Running::InterfaceCopy,
                || None,
                found(&installed)
            ),
            installed
        );
        assert_eq!(
            program(admin.clone(), Running::AdminCopy, found(&portable), || None),
            portable
        );
        // Where the original is not known, the copy itself.
        assert_eq!(
            program(interface.clone(), Running::InterfaceCopy, || None, || None),
            interface
        );
        assert_eq!(
            program(
                admin.clone(),
                Running::AdminCopy,
                || None,
                found(&installed)
            ),
            admin
        );
        // A program, installed or portable, names itself.
        assert_eq!(
            program(
                portable.clone(),
                Running::Program,
                found(&installed),
                found(&installed)
            ),
            portable
        );
    }

    #[test]
    fn a_client_is_named_only_for_the_bridge_that_asks() {
        let row = |pid, ppid, started, name: &str| ProcessRow {
            pid,
            ppid,
            create_time: ProcessBirthMs(started),
            name: name.into(),
            ..Default::default()
        };
        let sample = |processes| Snapshot {
            processes,
            ..Default::default()
        };
        let at = |ms| Some(ProcessBirthMs(ms));
        let earlier = sample(vec![
            row(10, 0, 1, "Contoso.exe"),
            row(20, 10, 2, "alcor.exe"),
        ]);
        let mut cache = None;
        assert_eq!(
            cached_client(&mut cache, &earlier, 20, at(2)).as_deref(),
            Some("Contoso.exe")
        );
        // Another bridge of the PID, before a sample shows it: neither the
        // cache nor the earlier sample names its client.
        assert_eq!(cached_client(&mut cache, &earlier, 20, at(4)), None);
        // Nor any bridge whose start could not be read.
        assert_eq!(cached_client(&mut cache, &earlier, 20, None), None);
        let later = sample(vec![
            row(11, 0, 3, "Contoso2.exe"),
            row(20, 11, 4, "alcor.exe"),
        ]);
        assert_eq!(
            cached_client(&mut cache, &later, 20, at(4)).as_deref(),
            Some("Contoso2.exe")
        );
        // The bridge the cache holds is named whatever the sample shows.
        assert_eq!(
            cached_client(&mut cache, &sample(Vec::new()), 20, at(4)).as_deref(),
            Some("Contoso2.exe")
        );
    }

    #[test]
    fn bridge_failure_omits_io_payloads() {
        let error = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "ContosoPrivate");
        let detail = bridge_failure(&error);
        assert!(!detail.contains("ContosoPrivate"));
        assert!(detail.contains(&alcor_core::diagnostics::io(&error)));
    }
}
