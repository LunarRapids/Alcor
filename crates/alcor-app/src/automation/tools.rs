//! The read-only Alcor MCP tools and argument validation into `Query`.
//!
//! Descriptions and messages are written for the model, in English, like log
//! text: they are not interface text and do not go through `locales/`.

use serde_json::{Map, Value, json};

use super::protocol::{ProcessSort, Query};

struct Tool {
    name: &'static str,
    description: &'static str,
    /// Each argument: name, JSON Schema.
    arguments: fn() -> Vec<(&'static str, Value)>,
    required: &'static [&'static str],
}

fn limit_argument(default: usize, max: usize) -> Value {
    json!({
        "type": "integer",
        "minimum": 1,
        "maximum": max,
        "description": format!("How many to return; {default} when left out."),
    })
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "get_overview",
        description: "Current live overview of this Windows computer as Alcor measures it: CPU, memory, disks, network adapters, GPUs (in Windows Task Manager order), batteries (charge, signed power watts, remaining time), process counts, and suspected handle or process leaks.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_hardware_telemetry",
        description: "Detailed real-time Alcor hardware and gaming telemetry: CPU kernel temperature/power/throttling, every GPU with full Windows Task Manager model name, usage, VRAM, temperature, clock, power and fan speed, battery power and estimated remaining runtime, plus active foreground game and dual-engine FPS / 1% Low / 0.1% Low / frame time / graphics API.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_system_specs",
        description: "Static hardware and OS specification summary from Alcor's System page: operating system, motherboard, CPU, memory modules, GPUs, displays, storage drives, audio devices, and battery design/full-charge health.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_recording_status",
        description: "Current status of Alcor's hardware Recording & Instant Replay engine: whether manual recording is active/paused/duration, whether Instant Replay is active, detected GPU hardware encoder (NVENC/AMF/QSV & codec), target monitor, and quality settings.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "list_processes",
        description: "Running processes from Alcor's latest sample, sorted by the use of one resource, highest first. CPU is percent of the whole machine; memory is the private working set. byName adds up the processes of each program (for example every chrome.exe). null means not measured, as for a process that has just started.",
        arguments: || {
            vec![
                (
                    "sortBy",
                    json!({"type": "string", "enum": ["cpu", "memory", "disk", "network", "gpu"], "description": "The resource to sort by; cpu when left out."}),
                ),
                ("limit", limit_argument(15, 100)),
                (
                    "nameContains",
                    json!({"type": "string", "description": "Only processes whose executable name or description contains this text, ignoring case."}),
                ),
                (
                    "byName",
                    json!({"type": "boolean", "description": "One row per executable name, adding up its processes; false when left out."}),
                ),
            ]
        },
        required: &[],
    },
    Tool {
        name: "get_process",
        description: "Details of one running process by its PID: path, publisher, version and digital signature, parent and children, CPU, memory, disk, network and GPU use, threads, handles, and whether it is elevated, not responding, suspended or in efficiency mode. null means not known or not measured, as for a process that has just started.",
        arguments: || {
            vec![(
                "pid",
                json!({"type": "integer", "minimum": 0, "description": "Process ID, as list_processes gives it."}),
            )]
        },
        required: &["pid"],
    },
    Tool {
        name: "list_services",
        description: "Windows services with their state, start type and process ID.",
        arguments: || {
            vec![
                (
                    "state",
                    json!({"type": "string", "enum": ["running", "stopped", "all"], "description": "Which services; all when left out."}),
                ),
                (
                    "nameContains",
                    json!({"type": "string", "description": "Only services whose name or display name contains this text, ignoring case."}),
                ),
                ("limit", limit_argument(50, 300)),
            ]
        },
        required: &[],
    },
    Tool {
        name: "list_startup_items",
        description: "Programs set to start at sign-in or boot, and scheduled tasks that run at set times: whether each is enabled, what starts a scheduled task (triggers: boot, logon, time, daily, weekly, monthly), whether the target executable still exists, and whether changing it requires administrator rights (needsAdmin).",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_fault_trace_summary",
        description: "Read-only summary from Alcor's System Fault Trace: locked abnormal shutdown/crash/freeze incidents, boot hardware/driver/power configuration diffs, recent Windows fault events (Kernel-Power, WHEA, TDR), and Minidump index.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_stutter_trace_summary",
        description: "Read-only summary from Alcor's Game Stutter Trace: active tracked game, detected fixed-time periodic stutter patterns across runs, and recent frametime spike events with hardware and background process culprits.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_health_audit",
        description: "Read-only system health audit: unresponsive (hung) application windows, suspected handle/process leaks, broken startup entries whose target file no longer exists, and top live network bandwidth processes.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_monitor_layout",
        description: "Current Desktop Monitor configuration (Standard & Minimal Grid/Strip modes, saved presets, active mode/form, opacity, font scale) and Taskbar Monitor / Media Player layout settings.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "list_connections",
        description: "Read-only snapshot of active TCP/UDP network connections and listening ports with owning process, local exposure classification (loopback vs external), and whether the application is currently blocked by Alcor's Windows Firewall rules.",
        arguments: || {
            vec![
                (
                    "exposure",
                    json!({"type": "string", "enum": ["all", "listen", "external"], "description": "Filter sockets: all, listen (listening/bound only), or external (non-loopback listening/bound only); all when omitted."}),
                ),
                ("limit", limit_argument(60, 300)),
            ]
        },
        required: &[],
    },
    Tool {
        name: "get_network_status",
        description: "Read-only real-time network adapter status including Wi-Fi signal quality, RSSI (dBm), frequency band, channel, Wi-Fi generation, negotiated link speed, throughput, and live/one-shot gateway ICMP Ping latency.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_recent_system_events",
        description: "Read-only sanitized summary of recent critical Windows system events (Kernel-Power abnormal shutdowns, BSOD/BugCheck, WHEA hardware errors, GPU TDR resets, and minidump index) over the past N days.",
        arguments: || {
            vec![
                (
                    "days",
                    json!({"type": "integer", "minimum": 1, "maximum": 30, "description": "How many days back to inspect; 7 when omitted."}),
                ),
                ("limit", limit_argument(25, 100)),
            ]
        },
        required: &[],
    },
    Tool {
        name: "configure_desktop_monitor",
        description: "Requires 'Components & capture control' permission. Configure Alcor's Desktop Monitor: toggle enabled, switch Standard vs Minimal mode, switch Minimal Grid vs Single-Row Strip, apply a preset, adjust opacity/transparent/fontScalePct/sectionGap, or design Minimal Strip groups.",
        arguments: || {
            vec![
                ("enabled", json!({"type": "boolean"})),
                ("minimalMode", json!({"type": "boolean"})),
                ("minimalForm", json!({"type": "string", "enum": ["grid", "strip"]})),
                ("presetId", json!({"type": "string"})),
                ("opacity", json!({"type": "integer", "minimum": 5, "maximum": 100})),
                ("transparent", json!({"type": "boolean"})),
                ("fontScalePct", json!({"type": "integer", "minimum": 65, "maximum": 180})),
                ("sectionGap", json!({"type": "integer", "minimum": 0, "maximum": 24})),
                ("stripSeparator", json!({"type": "boolean"})),
                ("stripGroups", json!({"type": "array", "items": {"type": "object"}})),
            ]
        },
        required: &[],
    },
    Tool {
        name: "configure_taskbar_monitor",
        description: "Requires 'Components & capture control' permission. Configure Alcor's Taskbar Monitor: enabled, style (labels/curves/capsules/figures), place (start/tray), and background opacity (0..100).",
        arguments: || {
            vec![
                ("enabled", json!({"type": "boolean"})),
                ("style", json!({"type": "string", "enum": ["labels", "curves", "capsules", "figures"]})),
                ("place", json!({"type": "string", "enum": ["start", "tray"]})),
                ("opacity", json!({"type": "integer", "minimum": 0, "maximum": 100})),
            ]
        },
        required: &[],
    },
    Tool {
        name: "control_capture",
        description: "Requires 'Components & capture control' permission. Trigger Alcor screen recording, pause/resume, Instant Replay toggle/save, or quick screenshot.",
        arguments: || {
            vec![(
                "action",
                json!({"type": "string", "enum": ["startRecord", "stopRecord", "pauseRecord", "toggleReplay", "saveReplay", "screenshot"]}),
            )]
        },
        required: &["action"],
    },
    Tool {
        name: "set_process_priority",
        description: "Requires 'Process scheduling & rules' permission. Adjust priority or EcoQoS efficiency mode of a non-system, non-Alcor process by PID.",
        arguments: || {
            vec![
                ("pid", json!({"type": "integer", "minimum": 5})),
                ("priority", json!({"type": "string", "enum": ["idle", "belowNormal", "normal", "aboveNormal", "high"]})),
                ("efficiencyMode", json!({"type": "boolean"})),
            ]
        },
        required: &["pid"],
    },
    Tool {
        name: "update_game_rules",
        description: "Requires 'Process scheduling & rules' permission. Add or remove an executable filename in Alcor's custom game whitelist or blacklist.",
        arguments: || {
            vec![
                ("addWhitelist", json!({"type": "string"})),
                ("removeWhitelist", json!({"type": "string"})),
                ("addBlacklist", json!({"type": "string"})),
                ("removeBlacklist", json!({"type": "string"})),
            ]
        },
        required: &[],
    },
];

/// The `tools/list` result.
pub fn list() -> Value {
    let tools: Vec<Value> = TOOLS
        .iter()
        .map(|tool| {
            let properties: Map<String, Value> = (tool.arguments)()
                .into_iter()
                .map(|(name, schema)| (name.to_owned(), schema))
                .collect();
            let is_write = matches!(
                tool.name,
                "configure_desktop_monitor"
                    | "configure_taskbar_monitor"
                    | "control_capture"
                    | "set_process_priority"
                    | "update_game_rules"
            );
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": {
                    "type": "object",
                    "properties": properties,
                    "required": tool.required,
                    "additionalProperties": false,
                },
                "annotations": {
                    "readOnlyHint": !is_write,
                    "destructiveHint": false,
                    "idempotentHint": !is_write,
                    "openWorldHint": false,
                },
            })
        })
        .collect();
    json!({ "tools": tools })
}

#[derive(Debug, PartialEq)]
pub enum CallError {
    /// No such tool: a protocol error.
    Unknown,
    /// The arguments are wrong: told to the model as the tool's result.
    Arguments(String),
}

/// Validates arguments and constructs the `Query` for a tool call.
pub fn query(
    name: &str,
    arguments: &Value,
    _now: i64,
    _offset_at: &dyn Fn(i64) -> i32,
) -> Result<Query, CallError> {
    let tool = TOOLS
        .iter()
        .find(|t| t.name == name)
        .ok_or(CallError::Unknown)?;
    let empty = Map::new();
    let given = match arguments {
        Value::Object(map) => map,
        Value::Null => &empty,
        _ => return Err(bad("The arguments are a JSON object.")),
    };
    let known: Vec<&str> = (tool.arguments)().into_iter().map(|(n, _)| n).collect();
    if let Some(unknown) = given.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(bad(format!(
            "{name} takes no argument `{unknown}`; it takes {}.",
            if known.is_empty() {
                "none".to_owned()
            } else {
                known.join(", ")
            }
        )));
    }
    for required in tool.required {
        if given.get(*required).is_none_or(Value::is_null) {
            return Err(bad(format!("`{required}` is required.")));
        }
    }
    let args = Args { given };
    Ok(match name {
        "get_overview" => Query::Overview,
        "get_hardware_telemetry" => Query::HardwareTelemetry,
        "get_system_specs" => Query::SystemSpecs,
        "get_recording_status" => Query::RecordingStatus,
        "list_processes" => Query::Processes {
            sort: args.choice(
                "sortBy",
                ProcessSort::Cpu,
                &[
                    ("cpu", ProcessSort::Cpu),
                    ("memory", ProcessSort::Memory),
                    ("disk", ProcessSort::Disk),
                    ("network", ProcessSort::Network),
                    ("gpu", ProcessSort::Gpu),
                ],
            )?,
            limit: args.limit(15, 100)?,
            name: args.text("nameContains")?,
            by_name: args.flag("byName")?,
        },
        "get_process" => Query::Process {
            pid: u32::try_from(args.integer("pid")?.unwrap_or(-1))
                .map_err(|_| bad("`pid` is a process ID."))?,
        },
        "list_services" => Query::Services {
            state: match args.text("state")?.as_deref() {
                None | Some("all") => None,
                Some(state @ ("running" | "stopped")) => Some(state.to_owned()),
                Some(_) => return Err(bad("`state` is running, stopped or all.")),
            },
            name: args.text("nameContains")?,
            limit: args.limit(50, 300)?,
        },
        "list_startup_items" => Query::Startup,
        "get_fault_trace_summary" => Query::FaultTraceSummary,
        "get_stutter_trace_summary" => Query::StutterTraceSummary,
        "get_health_audit" => Query::HealthAudit,
        "get_monitor_layout" => Query::MonitorLayout,
        "list_connections" => Query::Connections {
            exposure: match args.text("exposure")?.as_deref() {
                None | Some("all") => None,
                Some(mode @ ("listen" | "external")) => Some(mode.to_owned()),
                Some(_) => return Err(bad("`exposure` is all, listen or external.")),
            },
            limit: args.limit(60, 300)?,
        },
        "get_network_status" => Query::NetworkStatus,
        "get_recent_system_events" => Query::RecentSystemEvents {
            days: args.count("days", 7, 30)? as u32,
            limit: args.limit(25, 100)?,
        },
        "configure_desktop_monitor" => {
            if let Some(groups) = given.get("stripGroups").and_then(Value::as_array) {
                if groups.len() > 24 {
                    return Err(bad("`stripGroups` accepts at most 24 groups."));
                }
                for g in groups {
                    if let Some(metrics) = g.get("metrics").and_then(Value::as_array)
                        && metrics.len() > 24
                    {
                        return Err(bad("Each group in `stripGroups` accepts at most 24 metrics."));
                    }
                }
            }
            Query::ConfigureDesktopMonitor {
                payload: Value::Object(given.clone()),
            }
        }
        "configure_taskbar_monitor" => Query::ConfigureTaskbarMonitor {
            payload: Value::Object(given.clone()),
        },
        "control_capture" => {
            let action = args.text("action")?.unwrap_or_default();
            if !matches!(
                action.as_str(),
                "startRecord"
                    | "stopRecord"
                    | "pauseRecord"
                    | "toggleReplay"
                    | "saveReplay"
                    | "screenshot"
            ) {
                return Err(bad(
                    "`action` must be one of startRecord, stopRecord, pauseRecord, toggleReplay, saveReplay, screenshot.",
                ));
            }
            Query::ControlCapture { action }
        }
        "set_process_priority" => {
            let pid = u32::try_from(args.integer("pid")?.unwrap_or(-1))
                .ok()
                .filter(|&p| p >= 5)
                .ok_or_else(|| bad("`pid` must be a valid user process ID (>= 5)."))?;
            let priority = args.text("priority")?;
            if let Some(ref p) = priority
                && !matches!(
                    p.as_str(),
                    "idle" | "belowNormal" | "normal" | "aboveNormal" | "high"
                )
            {
                return Err(bad(
                    "`priority` must be idle, belowNormal, normal, aboveNormal, or high.",
                ));
            }
            let efficiency_mode = match args.get("efficiencyMode") {
                None => None,
                Some(v) => Some(
                    v.as_bool()
                        .ok_or_else(|| bad("`efficiencyMode` is true or false."))?,
                ),
            };
            if priority.is_none() && efficiency_mode.is_none() {
                return Err(bad(
                    "Provide at least one of `priority` or `efficiencyMode`.",
                ));
            }
            Query::SetProcessPriority {
                pid,
                priority,
                efficiency_mode,
            }
        }
        "update_game_rules" => Query::UpdateGameRules {
            add_whitelist: args.text("addWhitelist")?,
            remove_whitelist: args.text("removeWhitelist")?,
            add_blacklist: args.text("addBlacklist")?,
            remove_blacklist: args.text("removeBlacklist")?,
        },
        _ => return Err(CallError::Unknown),
    })
}

fn bad(message: impl Into<String>) -> CallError {
    CallError::Arguments(message.into())
}

struct Args<'a> {
    given: &'a Map<String, Value>,
}

impl Args<'_> {
    fn get(&self, name: &str) -> Option<&Value> {
        self.given.get(name).filter(|v| !v.is_null())
    }

    fn text(&self, name: &str) -> Result<Option<String>, CallError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(bad(format!("`{name}` is text."))),
        }
    }

    fn flag(&self, name: &str) -> Result<bool, CallError> {
        match self.get(name) {
            None => Ok(false),
            Some(Value::Bool(on)) => Ok(*on),
            Some(_) => Err(bad(format!("`{name}` is true or false."))),
        }
    }

    fn integer(&self, name: &str) -> Result<Option<i64>, CallError> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value
                .as_i64()
                .or_else(|| {
                    value
                        .as_f64()
                        .filter(|v| {
                            v.is_finite()
                                && v.fract() == 0.0
                                && *v >= -9_007_199_254_740_992.0
                                && *v <= 9_007_199_254_740_992.0
                        })
                        .map(|v| v as i64)
                })
                .map(Some)
                .ok_or_else(|| bad(format!("`{name}` is a whole number."))),
        }
    }

    fn count(&self, name: &str, default: usize, max: usize) -> Result<usize, CallError> {
        match self.integer(name)? {
            None => Ok(default),
            Some(n) if n >= 1 && n as usize <= max => Ok(n as usize),
            Some(_) => Err(bad(format!("`{name}` is 1 to {max}."))),
        }
    }

    fn limit(&self, default: usize, max: usize) -> Result<usize, CallError> {
        self.count("limit", default, max)
    }

    fn choice<T: Copy>(
        &self,
        name: &str,
        default: T,
        choices: &[(&str, T)],
    ) -> Result<T, CallError> {
        match self.text(name)? {
            None => Ok(default),
            Some(text) => choices
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(&text))
                .map(|(_, value)| *value)
                .ok_or_else(|| {
                    bad(format!(
                        "`{name}` is one of {}.",
                        choices
                            .iter()
                            .map(|(k, _)| *k)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_365_925_000;

    fn ask(name: &str, arguments: Value) -> Result<Query, CallError> {
        query(name, &arguments, NOW, &|_| 8 * 3600)
    }

    #[test]
    fn every_tool_is_read_only_and_its_schema_names_its_arguments() {
        let listed = list();
        let tools = listed["tools"].as_array().unwrap();
        assert_eq!(tools.len(), TOOLS.len());
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            let is_write = matches!(
                name,
                "configure_desktop_monitor"
                    | "configure_taskbar_monitor"
                    | "control_capture"
                    | "set_process_priority"
                    | "update_game_rules"
            );
            assert_eq!(tool["annotations"]["readOnlyHint"], !is_write, "{name}");
            assert_eq!(tool["annotations"]["destructiveHint"], false, "{name}");
            assert_eq!(tool["inputSchema"]["type"], "object");
            for required in tool["inputSchema"]["required"].as_array().unwrap() {
                let required = required.as_str().unwrap();
                assert!(
                    tool["inputSchema"]["properties"].get(required).is_some(),
                    "{required}"
                );
            }
            assert!(tool.get("title").is_none());
        }
    }

    #[test]
    fn every_tool_is_answered_with_its_defaults() {
        for tool in TOOLS {
            let arguments = match tool.name {
                "get_process" => json!({"pid": 4}),
                "control_capture" => json!({"action": "screenshot"}),
                "set_process_priority" => json!({"pid": 1234, "priority": "normal"}),
                _ => json!({}),
            };
            assert!(ask(tool.name, arguments).is_ok(), "{}", tool.name);
        }
    }

    #[test]
    fn arguments_are_read_into_the_query() {
        assert_eq!(
            ask(
                "list_processes",
                json!({"sortBy": "memory", "limit": 5, "nameContains": "chrome", "byName": true})
            ),
            Ok(Query::Processes {
                sort: ProcessSort::Memory,
                limit: 5,
                name: Some("chrome".into()),
                by_name: true
            })
        );
        assert_eq!(
            ask("get_hardware_telemetry", json!({})),
            Ok(Query::HardwareTelemetry)
        );
        assert_eq!(ask("get_system_specs", json!({})), Ok(Query::SystemSpecs));
        assert_eq!(
            ask("get_recording_status", json!({})),
            Ok(Query::RecordingStatus)
        );
    }

    #[test]
    fn wrong_arguments_are_told_to_the_model() {
        for (name, arguments) in [
            ("list_processes", json!({"sort": "cpu"})),
            ("list_processes", json!({"sortBy": "temperature"})),
            ("list_processes", json!({"limit": 0})),
            ("list_processes", json!({"limit": 101})),
            ("get_process", json!({})),
            ("get_process", json!({"pid": -1})),
            ("list_services", json!({"state": "paused"})),
            ("get_overview", json!([1])),
        ] {
            assert!(
                matches!(ask(name, arguments.clone()), Err(CallError::Arguments(_))),
                "{name} {arguments}"
            );
        }
        assert_eq!(
            ask("kill_process", json!({"pid": 4})),
            Err(CallError::Unknown)
        );
        assert_eq!(
            ask("find_history_events", json!({})),
            Err(CallError::Unknown)
        );
    }
}
