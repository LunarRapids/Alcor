//! Lightweight Battery Health Degradation Tracking & AC Power-Deficit Detection.
//!
//! - Completely silent (zero file writes, zero background threads) on desktops without a battery.
//! - Records at most 1 compact JSON entry per local calendar day (`data/battery-health.json`,
//!   capped at 365 days) via a lock-free `LAST_RECORDED_DAY` atomic guard.
//! - Detects sustained net battery discharge while plugged into AC power (>= 15 s continuous)
//!   to surface a gentle non-intrusive notice in `性能 → 电池 → 概览`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::settings::portable_data_root;

const MAX_HEALTH_POINTS: usize = 365;
static LAST_RECORDED_DAY: AtomicU32 = AtomicU32::new(0);
static IO_LOCK: Mutex<()> = Mutex::new(());
static HISTORY_CACHE: Mutex<Option<Vec<BatteryHealthPoint>>> = Mutex::new(None);
static AC_DEFICIT_SINCE: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryHealthPoint {
    /// Local calendar date `"YYYY-MM-DD"`.
    pub date: String,
    pub design_mwh: u32,
    pub full_mwh: u32,
    pub health_pct: f32,
    pub cycle_count: Option<u32>,
}

fn health_file_path() -> PathBuf {
    portable_data_root().join("battery-health.json")
}

fn today_ymd() -> (u32, u32, u32, u32) {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    if let Ok(utc) = time::OffsetDateTime::from_unix_timestamp(now_secs) {
        let offset = time::UtcOffset::local_offset_at(utc).unwrap_or(time::UtcOffset::UTC);
        let local = utc.to_offset(offset);
        let y = local.year() as u32;
        let m = u8::from(local.month()) as u32;
        let d = local.day() as u32;
        return (y * 10_000 + m * 100 + d, y, m, d);
    }
    (19700101, 1970, 1, 1)
}

fn read_history_from_disk() -> Vec<BatteryHealthPoint> {
    let Ok(raw) = fs::read_to_string(health_file_path()) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Loads all recorded daily battery health points from an in-memory cache (read from disk once,
/// zero file I/O per UI frame; empty on desktops without batteries).
pub fn load_history() -> Vec<BatteryHealthPoint> {
    if let Ok(mut guard) = HISTORY_CACHE.lock() {
        if let Some(ref cached) = *guard {
            return cached.clone();
        }
        let fresh = read_history_from_disk();
        *guard = Some(fresh.clone());
        return fresh;
    }
    read_history_from_disk()
}

fn upsert_point(
    points: &mut Vec<BatteryHealthPoint>,
    date: String,
    design_mwh: u32,
    full_mwh: u32,
    cycle_count: Option<u32>,
) -> bool {
    if design_mwh == 0 || full_mwh == 0 {
        return false;
    }
    let health_pct = (((full_mwh as f64 / design_mwh as f64) * 100.0).clamp(1.0, 120.0) * 10.0)
        .round() as f32
        / 10.0;
    let pt = BatteryHealthPoint {
        date: date.clone(),
        design_mwh,
        full_mwh,
        health_pct,
        cycle_count,
    };
    if let Some(existing) = points.iter_mut().find(|p| p.date == date) {
        if *existing == pt {
            return false;
        }
        *existing = pt;
    } else {
        points.push(pt);
        points.sort_by(|a, b| a.date.cmp(&b.date));
        if points.len() > MAX_HEALTH_POINTS {
            let trim = points.len() - MAX_HEALTH_POINTS;
            points.drain(0..trim);
        }
    }
    true
}

/// Records today's battery full-charge capacity snapshot at most once per calendar day.
/// Fast-path costs a single atomic load and zero heap allocations when already recorded today.
pub fn maybe_record_daily(
    design_mwh: Option<u32>,
    full_mwh: Option<u32>,
    cycle_count: Option<u32>,
) {
    let (Some(design), Some(full)) = (design_mwh, full_mwh) else {
        return;
    };
    if design == 0 || full == 0 {
        return;
    }
    let (day_key, y, m, d) = today_ymd();
    if LAST_RECORDED_DAY.load(Ordering::Acquire) == day_key {
        return;
    }
    let Ok(_io) = IO_LOCK.try_lock() else {
        return;
    };
    if LAST_RECORDED_DAY.load(Ordering::Acquire) == day_key {
        return;
    }
    let date_str = format!("{y:04}-{m:02}-{d:02}");
    let mut points = read_history_from_disk();
    let changed = upsert_point(&mut points, date_str, design, full, cycle_count);
    LAST_RECORDED_DAY.store(day_key, Ordering::Release);
    if let Ok(mut cache) = HISTORY_CACHE.lock() {
        *cache = Some(points.clone());
    }
    if !changed {
        return;
    }
    let path = health_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&points) {
        let tmp = path.with_file_name(format!("battery-health.{}.tmp", std::process::id()));
        if fs::write(&tmp, json).is_ok() {
            if fs::rename(&tmp, &path).is_err() {
                let _ = fs::remove_file(&tmp);
            }
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}

/// Returns `true` when the laptop is plugged into AC power yet the battery has been
/// continuously net-discharging for at least 15 seconds (e.g. undersized USB-C PD adapter).
pub fn evaluate_ac_power_deficit(
    ac_plugged: bool,
    battery_state: &str,
    rate_mw: Option<i32>,
) -> bool {
    let draining_on_ac = ac_plugged
        && (battery_state == "discharging" || rate_mw.is_some_and(|mw| mw < -500));
    let Ok(mut guard) = AC_DEFICIT_SINCE.lock() else {
        return false;
    };
    if !draining_on_ac {
        *guard = None;
        return false;
    }
    let start = *guard.get_or_insert_with(Instant::now);
    start.elapsed().as_secs() >= 15
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_deduplicates_day_and_caps_history() {
        let mut pts = Vec::new();
        assert!(upsert_point(&mut pts, "2026-12-29".into(), 60_000, 56_400, Some(42)));
        assert!(!upsert_point(&mut pts, "2026-12-29".into(), 60_000, 56_400, Some(42)));
        assert_eq!(pts.len(), 1);
        assert!((pts[0].health_pct - 94.0).abs() < 0.05);

        assert!(upsert_point(&mut pts, "2026-12-30".into(), 60_000, 56_100, Some(43)));
        assert_eq!(pts.len(), 2);
        assert!((pts[1].health_pct - 93.5).abs() < 0.05);
    }

    #[test]
    fn ac_deficit_requires_plugged_and_sustained_discharge() {
        assert!(!evaluate_ac_power_deficit(false, "discharging", Some(-15_000)));
        assert!(!evaluate_ac_power_deficit(true, "charging", Some(30_000)));
        // Initial tick starts timer, does not immediately trigger before 15s.
        assert!(!evaluate_ac_power_deficit(true, "discharging", Some(-8_000)));
    }
}
