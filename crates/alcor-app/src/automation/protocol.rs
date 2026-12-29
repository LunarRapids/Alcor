//! What the bridge asks the running Alcor over the local pipe, and what it
//! is told. One request and one reply per connection, each a JSON message.
//!
//! Both ends are normally the same build; a bridge and an instance of
//! different versions meet after an update the instance has not restarted
//! for, or when a portable copy and an installed one share an identifier.
//! `PROTOCOL` changes whenever a query or an answer changes shape (at most
//! once between releases), and an instance refuses a request of another
//! protocol before reading it, so that neither side misreads the other.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL: u32 = 3;
/// The longest request the instance reads.
pub const MAX_REQUEST: usize = 64 * 1024;
/// The longest reply the bridge reads.
pub const MAX_REPLY: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub protocol: u32,
    pub query: Query,
}

/// What a tool call asks. Times are Unix milliseconds; the bridge has read
/// them from the client's words already.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Query {
    Overview,
    HardwareTelemetry,
    SystemSpecs,
    RecordingStatus,
    Processes {
        sort: ProcessSort,
        limit: usize,
        /// Only processes whose name contains this, ignoring case.
        name: Option<String>,
        /// One row per executable name, adding up its processes.
        by_name: bool,
    },
    Process {
        pid: u32,
    },
    Services {
        /// `running` or `stopped`; every state without it.
        state: Option<String>,
        name: Option<String>,
        limit: usize,
    },
    Startup,
    FaultTraceSummary,
    StutterTraceSummary,
    HealthAudit,
    MonitorLayout,
    Connections {
        /// `all` | `listen` | `external`
        exposure: Option<String>,
        limit: usize,
    },
    NetworkStatus,
    RecentSystemEvents {
        days: u32,
        limit: usize,
    },
    ConfigureDesktopMonitor {
        payload: Value,
    },
    ConfigureTaskbarMonitor {
        payload: Value,
    },
    ControlCapture {
        action: String,
    },
    SetProcessPriority {
        pid: u32,
        priority: Option<String>,
        efficiency_mode: Option<bool>,
    },
    UpdateGameRules {
        add_whitelist: Option<String>,
        remove_whitelist: Option<String>,
        add_blacklist: Option<String>,
        remove_blacklist: Option<String>,
    },
}

/// Hardcoded backend safety redline: processes that MCP AI clients are NEVER allowed
/// to modify, reprioritize, or terminate, regardless of enabled permission tiers.
pub fn is_mcp_protected_process(pid: u32, name: &str) -> bool {
    if pid <= 4 || pid == std::process::id() {
        return true;
    }
    // Reject delimiter-smuggling or multi-entry payloads immediately.
    if name.contains(',') || name.contains(';') {
        return true;
    }
    let stripped = name
        .trim()
        .trim_matches('"')
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("");
    let no_ads = stripped.split(':').next().unwrap_or(stripped);
    let clean = no_ads.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    let check_one = |s: &str| {
        matches!(
            s,
            "" | "system"
                | "system idle process"
                | "registry"
                | "memory compression"
                | "secure system"
                | "smss.exe"
                | "csrss.exe"
                | "wininit.exe"
                | "winlogon.exe"
                | "services.exe"
                | "lsass.exe"
                | "lsaiso.exe"
                | "svchost.exe"
                | "dwm.exe"
                | "fontdrvhost.exe"
                | "sihost.exe"
                | "explorer.exe"
                | "ntoskrnl.exe"
                | "lockapp.exe"
                | "logonui.exe"
                | "taskmgr.exe"
                | "msmpeng.exe"
                | "mpdefendercoreservice.exe"
                | "nissrv.exe"
                | "securityhealthservice.exe"
                | "trustedinstaller.exe"
                | "werfault.exe"
                | "alcor.exe"
                | "alcor-admin.exe"
                | "alcor-service.exe"
                | "alcor-taskmgr-ui.exe"
                | "argus.exe"
                | "argus-admin.exe"
                | "argus-service.exe"
                | "argus-taskmgr-ui.exe"
        )
    };
    check_one(&clean) || (!clean.ends_with(".exe") && check_one(&format!("{clean}.exe")))
}

/// Hardcoded backend safety redline: Windows core & Alcor services that MCP AI clients
/// are NEVER allowed to stop or modify.
#[allow(dead_code)]
pub fn is_mcp_protected_service(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "" | "alcorservice"
            | "argusservice"
            | "rpcss"
            | "rpceptmapper"
            | "dcomlaunch"
            | "lsm"
            | "eventlog"
            | "windefend"
            | "mpssvc"
            | "bfe"
            | "plugplay"
            | "power"
            | "samss"
            | "schedule"
            | "dhcp"
            | "dnscache"
            | "nsi"
            | "netprofm"
            | "lanmanworkstation"
            | "lanmanserver"
            | "cryptsvc"
            | "trustedinstaller"
            | "wuauserv"
            | "brokerinfrastructure"
            | "systemeventsbroker"
            | "coremessagingregistrar"
            | "audiosrv"
            | "audioendpointbuilder"
            | "winmgmt"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProcessSort {
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
}

/// The instance's reply: the answer, or why there is none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Answer(Value),
    Refused { reason: Refusal, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// The query does not make sense (an unknown metric, a reversed range).
    Invalid,
    /// What the query reads is not there: no sample yet, no history.
    Unavailable,
    /// The bridge speaks another protocol: the two are different versions.
    Protocol,
}

impl Reply {
    pub fn refused(reason: Refusal, message: impl Into<String>) -> Self {
        Self::Refused {
            reason,
            message: message.into(),
        }
    }
}

/// Reads a request, refusing one of another protocol before its query: a
/// newer bridge may ask what this instance cannot parse.
pub fn read_request(bytes: &[u8]) -> Result<Request, Reply> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| Reply::refused(Refusal::Invalid, "The request is not JSON."))?;
    match value.get("protocol").and_then(Value::as_u64) {
        Some(protocol) if protocol == u64::from(PROTOCOL) => {}
        _ => {
            return Err(Reply::refused(
                Refusal::Protocol,
                format!(
                    "This Alcor speaks protocol {PROTOCOL}; the program the AI client started is another version. Restart Alcor, or point the client at the Alcor that is running."
                ),
            ));
        }
    }
    serde_json::from_value(value)
        .map_err(|e| Reply::refused(Refusal::Invalid, format!("Unreadable request: {e}")))
}

/// The state of AI access the settings page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AccessStatus {
    /// The pipe is open for AI clients.
    pub listening: bool,
    /// Why it could not be opened: the system's error code.
    pub failure: Option<u32>,
    /// What an AI client starts: this program with these arguments.
    pub program: String,
    pub args: Vec<String>,
    /// The latest request answered since Alcor started.
    pub last: Option<LastAccess>,
}

impl AccessStatus {
    /// The command as a command line: the program quoted where it has a
    /// space, as a client's "command" box or a shell takes it.
    pub fn command_line(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(|part| {
                if part.is_empty() || part.contains([' ', '\t']) {
                    format!("\"{part}\"")
                } else {
                    part.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The entry most clients' configuration files take (`mcpServers`, a
    /// command started over standard input and output).
    pub fn client_config(&self) -> String {
        let config = serde_json::json!({
            "mcpServers": {
                "alcor": {
                    "command": self.program,
                    "args": self.args,
                }
            }
        });
        serde_json::to_string_pretty(&config).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LastAccess {
    /// Unix milliseconds.
    pub at: i64,
    /// The program that started the bridge, as Alcor names it; None when
    /// it could not be told.
    pub client: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_of_another_protocol_is_refused_before_its_query_is_read() {
        let bytes =
            serde_json::to_vec(&json!({"protocol": 99, "query": {"kind": "teleport"}})).unwrap();
        let Err(Reply::Refused { reason, .. }) = read_request(&bytes) else {
            panic!("accepted");
        };
        assert_eq!(reason, Refusal::Protocol);
    }

    #[test]
    fn a_request_round_trips() {
        let request = Request {
            protocol: PROTOCOL,
            query: Query::Processes {
                sort: ProcessSort::Memory,
                limit: 5,
                name: Some("chrome".into()),
                by_name: true,
            },
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        assert_eq!(read_request(&bytes).unwrap(), request);
    }

    #[test]
    fn a_client_is_told_the_program_and_its_arguments() {
        let status = AccessStatus {
            program: r"C:\Program Files\Alcor\alcor.exe".into(),
            args: vec!["--mcp".into()],
            ..Default::default()
        };
        assert_eq!(
            status.command_line(),
            r#""C:\Program Files\Alcor\alcor.exe" --mcp"#
        );
        let config: Value = serde_json::from_str(&status.client_config()).unwrap();
        assert_eq!(
            config,
            json!({"mcpServers": {"alcor": {"command": r"C:\Program Files\Alcor\alcor.exe", "args": ["--mcp"]}}})
        );
    }

    #[test]
    fn unknown_fields_and_queries_are_invalid() {
        for value in [
            json!({"protocol": PROTOCOL, "query": {"kind": "overview"}, "extra": 1}),
            json!({"protocol": PROTOCOL, "query": {"kind": "killProcess", "pid": 4}}),
        ] {
            let bytes = serde_json::to_vec(&value).unwrap();
            let Err(Reply::Refused { reason, .. }) = read_request(&bytes) else {
                panic!("accepted {value}");
            };
            assert_eq!(reason, Refusal::Invalid);
        }
    }
}
