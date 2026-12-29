//! Read-only answers for Alcor MCP queries from live telemetry and hardware state.
//!
//! Privacy guardrails (strictly omitted across all tools):
//! command lines and environments, window titles, account and domain names,
//! network connections and addresses, adapter MAC/IP addresses, hardware serial
//! numbers, service command lines, and startup item arguments. User folders in
//! paths are redacted to environment variables (`format::path`).
//!
//! Quantities carry their unit in their name (`memoryMiB`, `readKiBps`, `watts`);
//! unknown values are `null`, never `0`.

use std::sync::Arc;

use alcor_core::Snapshot;
use alcor_core::process::ProcessRow;
use alcor_core::services::ServiceInfo;
use alcor_core::startup::StartupItem;
use serde_json::{Value, json};

use super::format::{iso, kibps, mib, path, round1};
use super::protocol::{ProcessSort, Query, Refusal};

/// What answers are made of: live state supplied by the running Alcor host.
pub trait Sources {
    /// The latest sampled system snapshot.
    fn snapshot(&self) -> Option<Arc<Snapshot>>;
    fn services(&self) -> Result<Vec<ServiceInfo>, String>;
    fn startup(&self) -> Vec<StartupItem>;
    /// Unix milliseconds.
    fn now(&self) -> i64;
    /// Seconds east of UTC in local time at that moment.
    fn offset_at(&self, ms: i64) -> i32;
    /// Folders written as their variables in paths, longest first.
    fn folders(&self) -> &[(String, &'static str)];
    /// Live Alcor gaming FPS / RTSS telemetry JSON fragment (optional).
    fn gaming_telemetry(&self) -> Value {
        Value::Null
    }
    /// Static hardware/OS specification summary from Alcor's System page (optional).
    fn system_specs(&self) -> Value {
        Value::Null
    }
    /// Live Alcor hardware Recording & Instant Replay status JSON (optional).
    fn recording_status(&self) -> Value {
        Value::Null
    }
    /// Read-only Fault Trace summary.
    fn fault_trace_summary(&self) -> Value {
        crate::fault_trace::mcp_summary()
    }
    /// Read-only Game Stutter Trace summary.
    fn stutter_trace_summary(&self) -> Value {
        crate::stutter_trace::mcp_summary()
    }
    /// Read-only system health audit (hung windows, leaks, broken startup items, live net bandwidth).
    fn health_audit(&self) -> Value {
        Value::Null
    }
    /// Current Desktop/Minimal/Taskbar monitor layout & presets.
    fn monitor_layout(&self) -> Value {
        Value::Null
    }
    /// Tiered MCP write/control dispatcher (enforces 3-tier opt-in permissions & safety redlines).
    fn execute_control(&self, _query: &Query) -> Result<Value, Refused> {
        Err((
            Refusal::Unavailable,
            "Control tools are not supported in this host.".to_owned(),
        ))
    }
}

pub type Refused = (Refusal, String);

/// The programs that start a bridge for another without being the client.
const LAUNCHERS: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "conhost.exe",
    "bash.exe",
    "sh.exe",
];

/// The AI client that started the bridge `bridge`, as the settings page names
/// it: its parent, past shells that only launched it, by its description or
/// else its name. None while the bridge is not in the sample yet.
pub fn client_of(snapshot: &Snapshot, bridge: u32) -> Option<String> {
    let find = |pid: u32| snapshot.processes.iter().find(|p| p.pid == pid);
    let mut child = find(bridge)?;
    for _ in 0..4 {
        let parent = find(child.ppid)
            .filter(|p| p.pid != child.pid && p.create_time.0 <= child.create_time.0)?;
        if !LAUNCHERS
            .iter()
            .any(|l| l.eq_ignore_ascii_case(&parent.name))
        {
            return parent
                .description
                .as_deref()
                .and_then(client_name)
                .or_else(|| client_name(&parent.name));
        }
        child = parent;
    }
    None
}

fn client_name(value: &str) -> Option<String> {
    let clean: String = value
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let mut name: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        name.pop();
        name.push('…');
    }
    (!name.is_empty()).then_some(name)
}

pub fn answer(query: &Query, sources: &dyn Sources) -> Result<Value, Refused> {
    match query {
        Query::Overview => overview(sources),
        Query::HardwareTelemetry => hardware_telemetry(sources),
        Query::SystemSpecs => system_specs(sources),
        Query::RecordingStatus => Ok(sources.recording_status()),
        Query::Processes {
            sort,
            limit,
            name,
            by_name,
        } => processes(sources, *sort, *limit, name.as_deref(), *by_name),
        Query::Process { pid } => process(sources, *pid),
        Query::Services { state, name, limit } => {
            services(sources, state.as_deref(), name.as_deref(), *limit)
        }
        Query::Startup => Ok(startup(sources)),
        Query::FaultTraceSummary => Ok(sources.fault_trace_summary()),
        Query::StutterTraceSummary => Ok(sources.stutter_trace_summary()),
        Query::HealthAudit => Ok(sources.health_audit()),
        Query::MonitorLayout => Ok(sources.monitor_layout()),
        Query::Connections { exposure, limit } => {
            connections_answer(sources, exposure.as_deref(), *limit)
        }
        Query::NetworkStatus => network_status_answer(sources),
        Query::RecentSystemEvents { days, limit } => {
            Ok(recent_system_events_answer(sources, *days, *limit))
        }
        Query::ConfigureDesktopMonitor { .. }
        | Query::ConfigureTaskbarMonitor { .. }
        | Query::ControlCapture { .. }
        | Query::SetProcessPriority { .. }
        | Query::UpdateGameRules { .. } => sources.execute_control(query),
    }
}

fn unavailable(message: impl Into<String>) -> Refused {
    (Refusal::Unavailable, message.into())
}

fn latest(sources: &dyn Sources) -> Result<Arc<Snapshot>, Refused> {
    sources
        .snapshot()
        .ok_or_else(|| unavailable("Alcor has not taken its first sample yet. Try again shortly."))
}

struct Times<'a>(&'a dyn Sources);

impl Times<'_> {
    fn at(&self, ms: i64) -> String {
        iso(ms, self.0.offset_at(ms))
    }
}

fn round_opt(value: Option<f32>) -> Option<f64> {
    value.map(|v| round1(f64::from(v)))
}

fn battery_watts(rate_mw: Option<i32>) -> Option<f64> {
    rate_mw.map(|mw| round1(f64::from(mw) / 1000.0))
}

fn battery_health_percent(designed: Option<u32>, full: Option<u32>) -> Option<f64> {
    match (designed, full) {
        (Some(d), Some(f)) if d > 0 => Some(round1((f64::from(f) / f64::from(d) * 100.0).min(100.0))),
        _ => None,
    }
}

fn overview(sources: &dyn Sources) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let now = sources.now();
    let system = &snapshot.system;
    let hardware = &snapshot.hardware;
    let sensors = hardware.cpu_sensors.as_ref();
    let busiest = system
        .cores
        .iter()
        .flatten()
        .copied()
        .reduce(f32::max)
        .map(|v| round1(f64::from(v)));
    let used_percent = round1(system.mem_used as f64 / system.mem_total.max(1) as f64 * 100.);
    let disks: Vec<_> = hardware
        .disks
        .iter()
        .map(|d| {
            json!({
                "index": d.info.index,
                "model": d.info.model,
                "volumes": d.info.volumes,
                "ssd": d.info.ssd,
                "sizeGiB": round1(d.info.size as f64 / (1u64 << 30) as f64),
                "activePercent": round_opt(d.active),
                "readKiBps": d.read.map(|v| kibps(v as f64)),
                "writeKiBps": d.write.map(|v| kibps(v as f64)),
                "responseMs": round_opt(d.response_ms),
                "celsius": round_opt(d.temperature),
            })
        })
        .collect();
    let adapters: Vec<_> = hardware
        .nics
        .iter()
        .map(|n| {
            json!({
                "name": n.info.name,
                "description": n.info.description,
                "kind": n.info.kind,
                "linkMbps": n.info.link_speed / 1_000_000,
                "receiveKiBps": kibps(n.rx as f64),
                "sendKiBps": kibps(n.tx as f64),
            })
        })
        .collect();
    let gpus: Vec<_> = hardware
        .gpus
        .iter()
        .enumerate()
        .map(|(index, g)| {
            json!({
                "index": index,
                "name": g.info.name,
                "usagePercent": round1(f64::from(g.util)),
                "dedicatedUsedMiB": mib(g.dedicated_used),
                "dedicatedTotalMiB": mib(g.info.dedicated_total),
                "sharedUsedMiB": mib(g.shared_used),
                "celsius": round_opt(g.temperature),
                "hotspotCelsius": round_opt(g.details.as_deref().and_then(|d| d.hotspot_c)),
                "memoryCelsius": round_opt(g.details.as_deref().and_then(|d| d.memory_c)),
                "clockMHz": round_opt(g.clock_mhz),
                "watts": round_opt(g.board_power.or(g.power)),
                "fanRpm": g.fan_rpm,
            })
        })
        .collect();
    let batteries: Vec<_> = hardware
        .batteries
        .iter()
        .map(|b| {
            json!({
                "percent": round1(f64::from(b.percent)),
                "state": b.state,
                "pluggedIn": b.plugged_in,
                "watts": battery_watts(b.rate),
                "remainingSeconds": b.remaining,
                "healthPercent": battery_health_percent(b.info.designed_capacity, b.info.full_capacity),
            })
        })
        .collect();
    let leaks: Vec<_> = snapshot
        .leaks
        .iter()
        .map(|l| {
            json!({
                "pid": l.pid,
                "name": l.name,
                "kind": l.kind,
                "count": l.count,
                "growth": l.growth,
                "since": time.at(l.since),
            })
        })
        .collect();
    Ok(json!({
        "now": time.at(now),
        "sampledAt": time.at(snapshot.timestamp),
        "sampleAgeSeconds": round1((now - snapshot.timestamp).max(0) as f64 / 1000.),
        "uptimeHours": round1(system.uptime_ms as f64 / 3_600_000.),
        "cpu": {
            "name": hardware.cpu.name,
            "cores": hardware.cpu.cores,
            "logicalProcessors": system.logical_cpus,
            "usagePercent": round1(f64::from(system.cpu)),
            "kernelPercent": round1(f64::from(system.cpu_kernel)),
            "busiestLogicalProcessorPercent": busiest,
            "clockMHz": hardware.cpu_mhz,
            "packageCelsius": round_opt(sensors.and_then(|s| s.package_celsius)),
            "packageWatts": round_opt(hardware.power.package.or(sensors.and_then(|s| s.package_watts))),
            "thermalThrottling": sensors.and_then(|s| s.thermal_throttling),
        },
        "memory": {
            "totalMiB": mib(system.mem_total),
            "usedMiB": mib(system.mem_used),
            "availableMiB": mib(system.mem_available),
            "usedPercent": used_percent,
            "committedMiB": mib(system.commit_used),
            "commitLimitMiB": mib(system.commit_limit),
            "pageFileUsedMiB": system.page_file.as_ref().map(|p| mib(p.in_use)),
            "pageFileTotalMiB": system.page_file.as_ref().map(|p| mib(p.size)),
            "cachedMiB": mib(system.cached),
            "hottestCelsius": round_opt(hardware.memory_sensors.as_deref().and_then(|m| m.hottest_celsius())),
        },
        "disks": disks,
        "networkAdapters": adapters,
        "gpus": gpus,
        "batteries": batteries,
        "processes": {
            "count": system.process_count,
            "threads": system.thread_count,
            "handles": system.handle_count,
        },
        "perProcessNetwork": snapshot.process_network,
        "suspectedLeaks": leaks,
    }))
}

fn hardware_telemetry(sources: &dyn Sources) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let now = sources.now();
    let system = &snapshot.system;
    let hardware = &snapshot.hardware;
    let sensors = hardware.cpu_sensors.as_ref();

    let gpus: Vec<_> = hardware
        .gpus
        .iter()
        .enumerate()
        .map(|(index, g)| {
            let vram_percent = if g.info.dedicated_total > 0 {
                Some(round1(
                    g.dedicated_used as f64 / g.info.dedicated_total as f64 * 100.0,
                ))
            } else {
                None
            };
            json!({
                "index": index,
                "name": g.info.name,
                "usagePercent": round1(f64::from(g.util)),
                "vramPercent": vram_percent,
                "dedicatedUsedMiB": mib(g.dedicated_used),
                "dedicatedTotalMiB": mib(g.info.dedicated_total),
                "sharedUsedMiB": mib(g.shared_used),
                "celsius": round_opt(g.temperature),
                "hotspotCelsius": round_opt(g.details.as_deref().and_then(|d| d.hotspot_c)),
                "memoryCelsius": round_opt(g.details.as_deref().and_then(|d| d.memory_c)),
                "clockMHz": round_opt(g.clock_mhz),
                "watts": round_opt(g.board_power.or(g.power)),
                "powerLimitWatts": round_opt(g.board_power_limit),
                "fanRpm": g.fan_rpm,
                "voltageMv": g.voltage_mv,
                "driverVersion": g.info.driver_version,
            })
        })
        .collect();

    let batteries: Vec<_> = hardware
        .batteries
        .iter()
        .map(|b| {
            json!({
                "percent": round1(f64::from(b.percent)),
                "state": b.state,
                "pluggedIn": b.plugged_in,
                "critical": b.critical,
                "watts": battery_watts(b.rate),
                "remainingSeconds": b.remaining,
                "voltageMv": b.voltage,
                "celsius": round_opt(b.temperature),
                "healthPercent": battery_health_percent(b.info.designed_capacity, b.info.full_capacity),
                "cycleCount": b.info.cycle_count,
            })
        })
        .collect();

    Ok(json!({
        "now": time.at(now),
        "sampledAt": time.at(snapshot.timestamp),
        "cpu": {
            "name": hardware.cpu.name,
            "usagePercent": round1(f64::from(system.cpu)),
            "clockMHz": hardware.cpu_mhz,
            "packageCelsius": round_opt(sensors.and_then(|s| s.package_celsius)),
            "packageWatts": round_opt(hardware.power.package.or(sensors.and_then(|s| s.package_watts))),
            "thermalThrottling": sensors.and_then(|s| s.thermal_throttling),
            "limits": sensors.map(|s| {
                let mut active = Vec::new();
                for core in &s.cores {
                    for lim in &core.limits {
                        if lim.active {
                            let label = lim.reason.as_str();
                            if !active.contains(&label) {
                                active.push(label);
                            }
                        }
                    }
                }
                active
            }),
            "sensorState": sensors.map(|s| s.state.as_str()),
        },
        "memory": {
            "usedPercent": round1(system.mem_used as f64 / system.mem_total.max(1) as f64 * 100.),
            "usedMiB": mib(system.mem_used),
            "totalMiB": mib(system.mem_total),
            "pageFileUsedMiB": system.page_file.as_ref().map(|p| mib(p.in_use)),
            "pageFileTotalMiB": system.page_file.as_ref().map(|p| mib(p.size)),
            "hottestCelsius": round_opt(hardware.memory_sensors.as_deref().and_then(|m| m.hottest_celsius())),
            "temperaturesCelsius": hardware.memory_sensors.as_deref().map(|m| {
                m.temperatures
                    .iter()
                    .map(|t| json!({ "address": format!("0x{:02X}", t.address), "celsius": round1(f64::from(t.celsius)) }))
                    .collect::<Vec<_>>()
            }),
        },
        "boardFans": sensors.map(|s| {
            s.board_fans
                .iter()
                .map(|f| json!({ "channel": f.channel, "rpm": f.rpm.round() as u32 }))
                .collect::<Vec<_>>()
        }),
        "gpus": gpus,
        "batteries": batteries,
        "gaming": sources.gaming_telemetry(),
    }))
}

fn system_specs(sources: &dyn Sources) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let hardware = &snapshot.hardware;
    let host_specs = sources.system_specs();
    let gpus: Vec<_> = hardware
        .gpus
        .iter()
        .enumerate()
        .map(|(index, g)| {
            json!({
                "index": index,
                "name": g.info.name,
                "dedicatedTotalMiB": mib(g.info.dedicated_total),
                "driverVersion": g.info.driver_version,
                "driverDate": g.info.driver_date,
            })
        })
        .collect();
    let disks: Vec<_> = hardware
        .disks
        .iter()
        .map(|d| {
            json!({
                "index": d.info.index,
                "model": d.info.model,
                "ssd": d.info.ssd,
                "sizeGiB": round1(d.info.size as f64 / (1u64 << 30) as f64),
                "volumes": d.info.volumes,
            })
        })
        .collect();
    let batteries: Vec<_> = hardware
        .batteries
        .iter()
        .map(|b| {
            json!({
                "chemistry": b.info.chemistry,
                "designedCapacityMwh": b.info.designed_capacity,
                "fullCapacityMwh": b.info.full_capacity,
                "healthPercent": battery_health_percent(b.info.designed_capacity, b.info.full_capacity),
                "cycleCount": b.info.cycle_count,
            })
        })
        .collect();
    let mem = &hardware.memory;
    let mem_slots: Vec<_> = mem
        .slots
        .iter()
        .filter(|s| s.populated)
        .map(|s| {
            let mut obj = serde_json::Map::new();
            if let Some(loc) = &s.locator {
                obj.insert("locator".into(), json!(loc));
            }
            if let Some(bank) = &s.bank_locator {
                obj.insert("bankLocator".into(), json!(bank));
            }
            if let Some(mfr) = &s.manufacturer {
                obj.insert("manufacturer".into(), json!(mfr));
            }
            if let Some(part) = &s.part_number {
                obj.insert("partNumber".into(), json!(part));
            }
            if let Some(die) = &s.dram_manufacturer {
                obj.insert("dramManufacturer".into(), json!(die));
            }
            if let Some(profile) = &s.xmp_expo {
                obj.insert("xmpExpo".into(), json!(profile));
            }
            if let Some(cap) = s.capacity {
                obj.insert("capacityMiB".into(), json!(mib(cap)));
            }
            if let Some(spd) = s.speed {
                obj.insert("speedMTs".into(), json!(spd));
            }
            if let Some(cspd) = s.configured_speed {
                obj.insert("configuredSpeedMTs".into(), json!(cspd));
            }
            if let Some(ranks) = s.ranks {
                obj.insert("ranks".into(), json!(ranks));
            }
            if let Some(mv) = s.configured_mv {
                obj.insert("configuredMv".into(), json!(mv));
            }
            Value::Object(obj)
        })
        .collect();
    Ok(json!({
        "cpu": {
            "name": hardware.cpu.name,
            "physicalCores": hardware.cpu.cores,
            "logicalProcessors": snapshot.system.logical_cpus,
        },
        "memoryTotalMiB": mib(snapshot.system.mem_total),
        "memory": {
            "installedMiB": mib(mem.installed),
            "kind": mem.kind,
            "formFactor": mem.form_factor,
            "speedMTs": mem.speed,
            "slotsUsed": mem.slots_used,
            "slotsTotal": mem.slots_total,
            "channels": mem.inferred_channels(),
            "slots": mem_slots,
        },
        "gpus": gpus,
        "disks": disks,
        "batteries": batteries,
        "inventory": host_specs,
    }))
}

fn disk_rates(p: &ProcessRow) -> (Option<u64>, Option<u64>) {
    (p.disk_read, p.disk_write)
}

fn network_rates(p: &ProcessRow, network: bool) -> Option<(u64, u64)> {
    (network && p.create_time.is_known()).then_some((p.net_received, p.net_sent))
}

/// What `sort` ranks a process by, or `None` when it is not measured.
fn sort_value(p: &ProcessRow, sort: ProcessSort, network: bool) -> Option<f64> {
    match sort {
        ProcessSort::Cpu => (!p.counters_pending).then(|| f64::from(p.cpu)),
        ProcessSort::Memory => (!p.counters_pending).then_some(p.private_ws as f64),
        ProcessSort::Disk => match disk_rates(p) {
            (None, None) => None,
            (read, write) => Some((read.unwrap_or(0) + write.unwrap_or(0)) as f64),
        },
        ProcessSort::Network => network_rates(p, network).map(|(r, s)| (r + s) as f64),
        ProcessSort::Gpu => (!p.counters_pending).then(|| f64::from(p.gpu)),
    }
}

/// Highest first, and whatever is not measured after everything that is, a
/// measured 0 included.
fn highest_first(a: Option<f64>, b: Option<f64>) -> std::cmp::Ordering {
    b.is_some()
        .cmp(&a.is_some())
        .then_with(|| b.unwrap_or_default().total_cmp(&a.unwrap_or_default()))
}

fn matches(p: &ProcessRow, name: Option<&str>) -> bool {
    let Some(name) = name.map(str::to_lowercase).filter(|n| !n.is_empty()) else {
        return true;
    };
    p.name.to_lowercase().contains(&name)
        || p.description
            .as_deref()
            .is_some_and(|d| d.to_lowercase().contains(&name))
}

fn process_row(p: &ProcessRow, network: bool, time: &Times<'_>) -> Value {
    let (read, write) = disk_rates(p);
    let mut flags = Vec::new();
    if p.suspended {
        flags.push("suspended");
    }
    if p.efficiency {
        flags.push("efficiencyMode");
    }
    if p.facts.elevated == Some(true) {
        flags.push("elevated");
    }
    let mut row = json!({
        "pid": p.pid,
        "name": p.name,
        "description": p.description,
        "startedAt": (p.create_time.0 > 0).then(|| time.at(p.create_time.0)),
        "cpuPercent": (!p.counters_pending).then(|| round1(f64::from(p.cpu))),
        "memoryMiB": (!p.counters_pending).then(|| mib(p.private_ws)),
        "diskReadKiBps": read.map(|v| kibps(v as f64)),
        "diskWriteKiBps": write.map(|v| kibps(v as f64)),
        "networkKiBps": network_rates(p, network).map(|(r, s)| kibps((r + s) as f64)),
        "gpuPercent": (!p.counters_pending).then(|| round1(f64::from(p.gpu))),
        "gpuMemoryMiB": p.gpu_dedicated.filter(|_| !p.counters_pending).map(mib),
    });
    if !flags.is_empty() {
        row["flags"] = json!(flags);
    }
    row
}

fn processes(
    sources: &dyn Sources,
    sort: ProcessSort,
    limit: usize,
    name: Option<&str>,
    by_name: bool,
) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let network = snapshot.process_network;
    let mut rows: Vec<&ProcessRow> = snapshot
        .processes
        .iter()
        .filter(|p| matches(p, name))
        .collect();
    let matched = rows.len();
    let mut out = json!({
        "sampledAt": time.at(snapshot.timestamp),
        "sortedBy": sort,
        "matched": matched,
    });
    if by_name {
        // Keep the first spelling for display and group by the same key as search.
        let mut groups: Vec<(String, Vec<&ProcessRow>)> = Vec::new();
        rows.sort_by_cached_key(|p| p.name.to_lowercase());
        let mut previous = None;
        for p in rows {
            let key = p.name.to_lowercase();
            if let Some((_, members)) = groups.last_mut()
                && previous.as_ref() == Some(&key)
            {
                members.push(p);
            } else {
                previous = Some(key);
                groups.push((p.name.to_string(), vec![p]));
            }
        }
        let total = |members: &[&ProcessRow], f: &dyn Fn(&ProcessRow) -> Option<f64>| {
            members.iter().filter_map(|p| f(p)).reduce(|a, b| a + b)
        };
        groups.sort_by(|a, b| {
            let key = |m: &[&ProcessRow]| total(m, &|p| sort_value(p, sort, network));
            highest_first(key(&a.1), key(&b.1))
        });
        let programs: Vec<_> = groups
            .iter()
            .take(limit)
            .map(|(name, members)| {
                let sum_opt = |f: &dyn Fn(&ProcessRow) -> Option<u64>| {
                    let known: Vec<u64> = members.iter().filter_map(|p| f(p)).collect();
                    (!known.is_empty()).then(|| known.iter().sum::<u64>())
                };
                json!({
                    "name": name,
                    "processes": members.len(),
                    "cpuPercent": total(members, &|p| sort_value(p, ProcessSort::Cpu, network)).map(round1),
                    "memoryMiB": sum_opt(&|p| (!p.counters_pending).then_some(p.private_ws)).map(mib),
                    "diskReadKiBps": sum_opt(&|p| p.disk_read).map(|v| kibps(v as f64)),
                    "diskWriteKiBps": sum_opt(&|p| p.disk_write).map(|v| kibps(v as f64)),
                    "networkKiBps": total(members, &|p| sort_value(p, ProcessSort::Network, network)).map(kibps),
                    "gpuPercent": total(members, &|p| sort_value(p, ProcessSort::Gpu, network)).map(round1),
                    "gpuMemoryMiB": sum_opt(&|p| p.gpu_dedicated.filter(|_| !p.counters_pending)).map(mib),
                })
            })
            .collect();
        out["groups"] = json!(groups.len());
        out["shown"] = json!(programs.len());
        out["programs"] = json!(programs);
    } else {
        let key = |p: &ProcessRow| sort_value(p, sort, network);
        rows.sort_by(|a, b| highest_first(key(a), key(b)));
        let shown: Vec<_> = rows
            .iter()
            .take(limit)
            .map(|p| process_row(p, network, &time))
            .collect();
        out["shown"] = json!(shown.len());
        out["processes"] = json!(shown);
    }
    if !network {
        out["note"] = json!(
            "Per-process network traffic is not measured: it needs administrator rights or the Alcor privileged service."
        );
    }
    Ok(out)
}

fn process(sources: &dyn Sources, pid: u32) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let folders = sources.folders();
    let Some(p) = snapshot.processes.iter().find(|p| p.pid == pid) else {
        return Err(unavailable(format!(
            "No process {pid} was running at the latest sample."
        )));
    };
    let network = snapshot.process_network;
    let parent = snapshot
        .processes
        .iter()
        .find(|q| q.pid == p.ppid && q.create_time.0 <= p.create_time.0)
        .map(|q| json!({"pid": q.pid, "name": q.name}));
    let children: Vec<&ProcessRow> = snapshot
        .processes
        .iter()
        .filter(|q| q.ppid == p.pid && q.create_time.0 >= p.create_time.0 && q.pid != p.pid)
        .collect();
    let mut child_names: Vec<&str> = children.iter().map(|q| &*q.name).collect();
    child_names.sort_by_cached_key(|n| n.to_lowercase());
    child_names.dedup_by(|a, b| a.to_lowercase() == b.to_lowercase());
    child_names.truncate(10);
    let (read, write) = disk_rates(p);
    let leak = snapshot
        .leaks
        .iter()
        .find(|l| l.pid == p.pid)
        .map(|l| json!({"kind": l.kind, "count": l.count, "growth": l.growth, "since": time.at(l.since)}));
    Ok(json!({
        "sampledAt": time.at(snapshot.timestamp),
        "pid": p.pid,
        "name": p.name,
        "description": p.description,
        "company": p.company,
        "version": p.version,
        "path": p.path.as_deref().map(|v| path(v, folders)),
        "startedAt": (p.create_time.0 > 0).then(|| time.at(p.create_time.0)),
        "parent": parent,
        "children": {"count": children.len(), "names": child_names},
        "session": (!p.counters_pending).then_some(if p.session_id == 0 { "services" } else { "user" }),
        "architecture": p.facts.architecture,
        "elevated": p.facts.elevated,
        "signature": p.signature.as_deref().map(|s| s.state),
        "signer": p.signature.as_deref().filter(|s| s.state.verified()).and_then(|s| s.signer.as_deref()),
        "ownsWindow": p.app_window,
        "notResponding": snapshot.windows.iter().any(|w| w.pid == p.pid && w.hung_since.is_some()),
        "windowsComponent": (p.windows_process || !p.counters_pending).then_some(p.windows_process),
        "suspended": (!p.counters_pending).then_some(p.suspended),
        "efficiencyMode": (!p.counters_pending).then_some(p.efficiency),
        "basePriority": (!p.counters_pending).then_some(p.base_priority),
        "cpuPercent": (!p.counters_pending).then(|| round1(f64::from(p.cpu))),
        "cpuTimeSeconds": (!p.counters_pending).then(|| round1(p.cpu_time as f64 / 1000.)),
        "privateMemoryMiB": (!p.counters_pending).then(|| mib(p.private_ws)),
        "workingSetMiB": (!p.counters_pending).then(|| mib(p.working_set)),
        "commitMiB": (!p.counters_pending).then(|| mib(p.commit)),
        "ioReadKiBps": (!p.counters_pending).then(|| kibps(p.io_read as f64)),
        "ioWriteKiBps": (!p.counters_pending).then(|| kibps(p.io_write as f64)),
        "diskReadKiBps": read.map(|v| kibps(v as f64)),
        "diskWriteKiBps": write.map(|v| kibps(v as f64)),
        "networkReceiveKiBps": network_rates(p, network).map(|(received, _)| kibps(received as f64)),
        "networkSendKiBps": network_rates(p, network).map(|(_, sent)| kibps(sent as f64)),
        "gpuPercent": (!p.counters_pending).then(|| round1(f64::from(p.gpu))),
        "gpuEngine": p.gpu_engine,
        "gpuDedicatedMiB": p.gpu_dedicated.filter(|_| !p.counters_pending).map(mib),
        "gpuSharedMiB": p.gpu_shared.filter(|_| !p.counters_pending).map(mib),
        "threads": (!p.counters_pending).then_some(p.threads),
        "handles": (!p.counters_pending).then_some(p.handles),
        "suspectedLeak": leak,
    }))
}

fn services(
    sources: &dyn Sources,
    state: Option<&str>,
    name: Option<&str>,
    limit: usize,
) -> Result<Value, Refused> {
    let all = sources.services().map_err(unavailable)?;
    let name = name.map(str::to_lowercase).filter(|n| !n.is_empty());
    let chosen: Vec<&ServiceInfo> = all
        .iter()
        .filter(|s| match state {
            Some("running") => s.state == "running",
            Some("stopped") => s.state == "stopped",
            _ => true,
        })
        .filter(|s| {
            name.as_ref().is_none_or(|n| {
                s.name.to_lowercase().contains(n) || s.display_name.to_lowercase().contains(n)
            })
        })
        .collect();
    let running = all.iter().filter(|s| s.state == "running").count();
    Ok(json!({
        "total": all.len(),
        "running": running,
        "matched": chosen.len(),
        "services": chosen.iter().take(limit).map(|s| json!({
            "name": s.name,
            "displayName": s.display_name,
            "state": s.state,
            "startType": s.start_type,
            "pid": (s.pid != 0).then_some(s.pid),
            "sharedProcess": s.shared,
        })).collect::<Vec<_>>(),
    }))
}

fn startup(sources: &dyn Sources) -> Value {
    const MAX_STARTUP_ITEMS: usize = 300;
    let folders = sources.folders();
    let items = sources.startup();
    let total = items.len();
    let truncated = total > MAX_STARTUP_ITEMS;
    json!({
        "total": total,
        "truncated": truncated,
        "items": items.iter().take(MAX_STARTUP_ITEMS).map(|i| json!({
            "name": i.name,
            "publisher": i.publisher,
            "enabled": i.enabled,
            "location": i.location,
            "triggers": i.triggers,
            "needsAdmin": i.machine,
            "programExists": i.exists,
            "program": i.path.as_deref().map(|p| path(p, folders)),
        })).collect::<Vec<_>>(),
    })
}

fn connections_answer(
    sources: &dyn Sources,
    exposure_filter: Option<&str>,
    limit: usize,
) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let pid_map: std::collections::HashMap<u32, (&str, Option<&str>)> = snapshot
        .processes
        .iter()
        .map(|p| (p.pid, (&*p.name, p.path.as_deref())))
        .collect();
    let blocked_keys: std::collections::HashSet<String> =
        alcor_core::firewall::list_blocked_apps()
            .unwrap_or_default()
            .into_iter()
            .map(|b| alcor_core::firewall::exe_path_key(&b.path))
            .collect();

    let all = alcor_core::connections::list();
    let mut rows = Vec::new();
    for c in &all {
        let exp = c.exposure();
        match exposure_filter {
            Some("listen") if exp.is_none() => continue,
            Some("external") if exp != Some(alcor_core::connections::PortExposure::External) => {
                continue;
            }
            _ => {}
        }
        let (proc_name, proc_path) = pid_map.get(&c.pid).copied().unwrap_or(("", None));
        let blocked = proc_path
            .is_some_and(|p| blocked_keys.contains(&alcor_core::firewall::exe_path_key(p)));
        rows.push(json!({
            "protocol": c.protocol,
            "ipv6": c.ipv6,
            "localPort": c.local_port,
            "remotePort": c.remote_port,
            "state": c.state,
            "exposure": exp,
            "pid": c.pid,
            "processName": if proc_name.is_empty() { Value::Null } else { json!(proc_name) },
            "blocked": blocked,
        }));
        if rows.len() >= limit {
            break;
        }
    }
    Ok(json!({
        "now": time.at(sources.now()),
        "totalCount": all.len(),
        "blockedAppCount": blocked_keys.len(),
        "returnedCount": rows.len(),
        "connections": rows,
    }))
}

fn network_status_answer(sources: &dyn Sources) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let adapters: Vec<_> = snapshot
        .hardware
        .nics
        .iter()
        .map(|n| {
            json!({
                "name": n.info.name,
                "description": n.info.description,
                "kind": n.info.kind,
                "linkMbps": n.info.link_speed / 1_000_000,
                "receiveKiBps": kibps(n.rx as f64),
                "sendKiBps": kibps(n.tx as f64),
                "wifi": n.wifi,
            })
        })
        .collect();
    let ping = alcor_core::hardware::ping::latest_ping().unwrap_or_else(|| {
        alcor_core::hardware::ping::probe_once(&alcor_core::hardware::PingTargetMode::Gateway)
    });
    Ok(json!({
        "now": time.at(sources.now()),
        "adapters": adapters,
        "ping": {
            "rttMs": ping.rtt_ms.map(|v| round1(f64::from(v))),
            "isGateway": ping.is_gateway,
            "timeout": ping.timeout,
        },
    }))
}

fn recent_system_events_answer(sources: &dyn Sources, days: u32, limit: usize) -> Value {
    let time = Times(sources);
    let cutoff_ms = sources
        .now()
        .saturating_sub(i64::from(days).saturating_mul(86_400_000));
    let mut summary = sources.fault_trace_summary();
    if let Some(obj) = summary.as_object_mut() {
        obj.insert("now".into(), json!(time.at(sources.now())));
        obj.insert("windowDays".into(), json!(days));
        let fresh_events = crate::fault_trace::query_recent_windows_fault_events_limited(
            cutoff_ms,
            limit,
        );
        if !fresh_events.is_empty() {
            obj.insert("recentWindowsFaultEvents".into(), json!(fresh_events));
        } else {
            let key = if obj.contains_key("recentWindowsFaultEvents") {
                Some("recentWindowsFaultEvents")
            } else if obj.contains_key("recentEvents") {
                Some("recentEvents")
            } else {
                None
            };
            if let Some(arr) = key
                .and_then(|k| obj.get_mut(k))
                .and_then(Value::as_array_mut)
            {
                arr.retain(|entry| {
                    let ts = entry
                        .get("tsMs")
                        .or_else(|| entry.get("timestampMs"))
                        .or_else(|| entry.get("timestamp_ms"))
                        .or_else(|| entry.get("timeMs"))
                        .and_then(Value::as_i64);
                    ts.is_none_or(|t| t >= cutoff_ms)
                });
                arr.truncate(limit);
            }
        }
    }
    summary
}

#[cfg(test)]
#[path = "answers_tests.rs"]
mod tests;
