//! On-demand Windows Sleep Drain & Wake-Source Diagnostics (`睡眠与唤醒`).
//!
//! Zero background polling or threads: reads Windows `System` event logs only when
//! the user opens `系统 → 睡眠与唤醒` or `性能 → 电池 → 详情` or clicks Refresh.
//! Supports both Windows Modern Standby (`Kernel-Power` 506 / 507) and classic S3
//! sleep (`Kernel-Power` 42 / 107 + `Power-Troubleshooter` 1).

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fault_trace::{extract_attr_pub, extract_tag_text_pub, parse_iso_utc_ms_pub, query_system_event_xmls};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SleepKind {
    ModernStandby,
    ClassicSleep,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepSessionRecord {
    pub sleep_ms: u64,
    pub wake_ms: u64,
    pub duration_secs: u64,
    pub kind: SleepKind,
    pub battery_start_pct: Option<u8>,
    pub battery_end_pct: Option<u8>,
    pub drain_pct: Option<i16>,
    pub drain_pct_per_hour: Option<f32>,
    pub wake_source: String,
}

#[derive(Debug, Clone)]
enum RawPowerEvent {
    ModernEnter {
        ts_ms: u64,
        battery_pct: Option<u8>,
    },
    ModernExit {
        ts_ms: u64,
        battery_pct: Option<u8>,
        reason: String,
    },
    S3Enter {
        ts_ms: u64,
    },
    TroubleshooterResume {
        sleep_ms: u64,
        wake_ms: u64,
        wake_source: String,
    },
}

fn extract_event_data(xml: &str, name: &str) -> Option<String> {
    let single = format!("Name='{name}'");
    let double = format!("Name=\"{name}\"");
    let pos = xml.find(&single).or_else(|| xml.find(&double))?;
    let after = &xml[pos..];
    let gt_idx = after.find('>')?;
    // Ignore self-closing empty tags like `<Data Name='WakeSourceText'/>`.
    if after[..gt_idx].trim_end().ends_with('/') {
        return None;
    }
    let gt = gt_idx + 1;
    let close = after[gt..].find("</Data>")?;
    let val = after[gt..gt + close].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

fn pct_from_capacity(rem: Option<u64>, full: Option<u64>) -> Option<u8> {
    let (r, f) = (rem?, full?);
    if f == 0 {
        return None;
    }
    let pct = ((r as f64 / f as f64) * 100.0).round().clamp(0.0, 100.0) as u8;
    Some(pct)
}

fn map_modern_exit_reason(code: u32) -> String {
    let key = match code {
        1 => "sleepDiag.wakePowerButton",
        4 => "sleepDiag.wakeLid",
        5 => "sleepDiag.wakeInput",
        7 => "sleepDiag.wakePowerChange",
        15 => "sleepDiag.wakeMaintenance",
        16 => "sleepDiag.wakeNetwork",
        21 => "sleepDiag.wakeUpdate",
        25 => "sleepDiag.wakeRtc",
        32 => "sleepDiag.wakeUsb",
        37 => "sleepDiag.wakeBattery",
        50 => "sleepDiag.wakeSensor",
        _ => "sleepDiag.wakeSystem",
    };
    alcor_core::i18n::text(key)
}

fn map_wake_source_type(code: u32) -> String {
    let key = match code {
        1 => "sleepDiag.wakePowerButton",
        3 => "sleepDiag.wakeFixedHardware",
        5 => "sleepDiag.wakeDevice",
        6 => "sleepDiag.wakeTimer",
        7 => "sleepDiag.wakeHibernate",
        _ => "sleepDiag.wakeUnknown",
    };
    alcor_core::i18n::text(key)
}

fn parse_raw_power_event(xml: &str) -> Option<RawPowerEvent> {
    let provider = extract_attr_pub(xml, "Provider Name='")
        .or_else(|| extract_attr_pub(xml, "Provider Name=\""))
        .unwrap_or_default();
    let event_id: u32 = extract_tag_text_pub(xml, "EventID")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let time_str = extract_attr_pub(xml, "SystemTime='")
        .or_else(|| extract_attr_pub(xml, "SystemTime=\""))
        .unwrap_or_default();
    let ts_ms = parse_iso_utc_ms_pub(&time_str)?;

    if provider.contains("Power-Troubleshooter") && event_id == 1 {
        let sleep_ms = extract_event_data(xml, "SleepTime")
            .and_then(|s| parse_iso_utc_ms_pub(&s))
            .unwrap_or(ts_ms);
        let wake_ms = extract_event_data(xml, "WakeTime")
            .and_then(|s| parse_iso_utc_ms_pub(&s))
            .unwrap_or(ts_ms);
        let text = extract_event_data(xml, "WakeSourceText")
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"));
        let wake_source = match text {
            Some(t) => t,
            None => {
                let code = extract_event_data(xml, "WakeSourceType")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                map_wake_source_type(code)
            }
        };
        return Some(RawPowerEvent::TroubleshooterResume {
            sleep_ms,
            wake_ms,
            wake_source,
        });
    }

    if provider.contains("Kernel-Power") {
        match event_id {
            506 => {
                let rem = extract_event_data(xml, "BatteryRemainingCapacityAtEnter")
                    .and_then(|s| s.parse::<u64>().ok());
                let full = extract_event_data(xml, "BatteryFullChargedCapacityAtEnter")
                    .and_then(|s| s.parse::<u64>().ok());
                let pct = pct_from_capacity(rem, full).or_else(|| {
                    extract_event_data(xml, "BatteryPercentage")
                        .and_then(|s| s.parse::<u8>().ok())
                        .map(|v| v.min(100))
                });
                return Some(RawPowerEvent::ModernEnter {
                    ts_ms,
                    battery_pct: pct,
                });
            }
            507 => {
                let rem = extract_event_data(xml, "BatteryRemainingCapacityAtExit")
                    .and_then(|s| s.parse::<u64>().ok());
                let full = extract_event_data(xml, "BatteryFullChargedCapacityAtExit")
                    .and_then(|s| s.parse::<u64>().ok());
                let pct = pct_from_capacity(rem, full).or_else(|| {
                    extract_event_data(xml, "BatteryPercentage")
                        .and_then(|s| s.parse::<u8>().ok())
                        .map(|v| v.min(100))
                });
                let reason_code = extract_event_data(xml, "Reason")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let reason = map_modern_exit_reason(reason_code).to_string();
                return Some(RawPowerEvent::ModernExit {
                    ts_ms,
                    battery_pct: pct,
                    reason,
                });
            }
            42 => return Some(RawPowerEvent::S3Enter { ts_ms }),
            _ => {}
        }
    }
    None
}

fn assemble_sessions(mut events: Vec<RawPowerEvent>, cutoff_ms: u64) -> Vec<SleepSessionRecord> {
    events.sort_by_key(|e| match e {
        RawPowerEvent::ModernEnter { ts_ms, .. }
        | RawPowerEvent::ModernExit { ts_ms, .. }
        | RawPowerEvent::S3Enter { ts_ms } => *ts_ms,
        RawPowerEvent::TroubleshooterResume { wake_ms, .. } => *wake_ms,
    });

    let mut sessions = Vec::new();
    let mut open_modern: Option<(u64, Option<u8>)> = None;
    let mut open_s3: Option<u64> = None;

    for ev in events {
        match ev {
            RawPowerEvent::ModernEnter { ts_ms, battery_pct } => {
                open_modern = Some((ts_ms, battery_pct));
            }
            RawPowerEvent::ModernExit {
                ts_ms,
                battery_pct,
                reason,
            } => {
                if let Some((enter_ms, start_pct)) = open_modern.take()
                    && ts_ms > enter_ms
                    && ts_ms >= cutoff_ms
                {
                    let duration_secs = (ts_ms - enter_ms) / 1000;
                    if duration_secs >= 30 {
                        let (drain_pct, drain_rate) = match (start_pct, battery_pct) {
                            (Some(s), Some(e)) => {
                                let d = i16::from(s) - i16::from(e);
                                let hours = (duration_secs as f32) / 3600.0;
                                let rate = if hours >= 0.05 {
                                    Some(((d as f32 / hours) * 10.0).round() / 10.0)
                                } else {
                                    None
                                };
                                (Some(d), rate)
                            }
                            _ => (None, None),
                        };
                        sessions.push(SleepSessionRecord {
                            sleep_ms: enter_ms,
                            wake_ms: ts_ms,
                            duration_secs,
                            kind: SleepKind::ModernStandby,
                            battery_start_pct: start_pct,
                            battery_end_pct: battery_pct,
                            drain_pct,
                            drain_pct_per_hour: drain_rate,
                            wake_source: reason,
                        });
                    }
                }
            }
            RawPowerEvent::S3Enter { ts_ms } => {
                open_s3 = Some(ts_ms);
            }
            RawPowerEvent::TroubleshooterResume {
                sleep_ms,
                wake_ms,
                wake_source,
            } => {
                // Trust Power-Troubleshooter's recorded SleepTime; only pair Kernel-Power 42 if close.
                let start = match open_s3.take() {
                    Some(s3) if s3.abs_diff(sleep_ms) <= 60_000 => s3.min(sleep_ms),
                    _ => sleep_ms,
                };
                if wake_ms > start && wake_ms >= cutoff_ms {
                    let duration_secs = (wake_ms - start) / 1000;
                    if duration_secs >= 30 {
                        sessions.push(SleepSessionRecord {
                            sleep_ms: start,
                            wake_ms,
                            duration_secs,
                            kind: SleepKind::ClassicSleep,
                            battery_start_pct: None,
                            battery_end_pct: None,
                            drain_pct: None,
                            drain_pct_per_hour: None,
                            wake_source,
                        });
                    }
                }
            }
        }
    }

    sessions.sort_by(|a, b| b.wake_ms.cmp(&a.wake_ms));
    sessions.truncate(30);
    sessions
}

/// Queries Windows `System` event log on demand for sleep & wake records over the past `days` days.
pub fn query_recent_sleep_sessions(days: u32) -> Vec<SleepSessionRecord> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let cutoff_ms = now_ms.saturating_sub(u64::from(days.clamp(1, 30)) * 86_400_000);
    let xpath = "*[System[(Provider[@Name='Microsoft-Windows-Kernel-Power'] and (EventID=42 or EventID=506 or EventID=507)) or (Provider[@Name='Microsoft-Windows-Power-Troubleshooter'] and EventID=1)]]";
    let xmls = query_system_event_xmls(xpath, 120);
    let raw: Vec<RawPowerEvent> = xmls
        .iter()
        .filter_map(|xml| parse_raw_power_event(xml))
        .collect();
    assemble_sessions(raw, cutoff_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_standby_and_troubleshooter_sessions() {
        let enter_xml = r#"<Event><System><Provider Name='Microsoft-Windows-Kernel-Power'/><EventID>506</EventID><TimeCreated SystemTime='2026-12-30T01:00:00.000Z'/></System><EventData><Data Name='BatteryRemainingCapacityAtEnter'>45000</Data><Data Name='BatteryFullChargedCapacityAtEnter'>50000</Data></EventData></Event>"#;
        let exit_xml = r#"<Event><System><Provider Name='Microsoft-Windows-Kernel-Power'/><EventID>507</EventID><TimeCreated SystemTime='2026-12-30T05:00:00.000Z'/></System><EventData><Data Name='BatteryRemainingCapacityAtExit'>43000</Data><Data Name='BatteryFullChargedCapacityAtExit'>50000</Data><Data Name='Reason'>4</Data></EventData></Event>"#;
        let ts_xml = r#"<Event><System><Provider Name='Microsoft-Windows-Power-Troubleshooter'/><EventID>1</EventID><TimeCreated SystemTime='2026-12-30T08:00:00.000Z'/></System><EventData><Data Name='SleepTime'>2026-12-30T06:00:00.000Z</Data><Data Name='WakeTime'>2026-12-30T08:00:00.000Z</Data><Data Name='WakeSourceText'>Intel(R) Ethernet Controller</Data></EventData></Event>"#;

        let raw: Vec<RawPowerEvent> = [enter_xml, exit_xml, ts_xml]
            .iter()
            .filter_map(|x| parse_raw_power_event(x))
            .collect();
        let sessions = assemble_sessions(raw, 0);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].kind, SleepKind::ClassicSleep);
        assert_eq!(sessions[0].wake_source, "Intel(R) Ethernet Controller");
        assert_eq!(sessions[0].duration_secs, 7200);

        assert_eq!(sessions[1].kind, SleepKind::ModernStandby);
        assert_eq!(sessions[1].battery_start_pct, Some(90));
        assert_eq!(sessions[1].battery_end_pct, Some(86));
        assert_eq!(sessions[1].drain_pct, Some(4));
        assert_eq!(sessions[1].drain_pct_per_hour, Some(1.0));
    }
}
