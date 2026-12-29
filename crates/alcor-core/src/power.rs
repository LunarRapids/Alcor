//! Estimated power usage of each process, for the "Power usage" and "Power
//! usage trend" columns that Windows Task Manager also has.
//!
//! Like Task Manager's, the estimate weighs a process's CPU, GPU and disk
//! activity. Windows publishes neither its weights nor where its levels
//! begin, so these are Alcor's own: the unit is one logical processor kept
//! busy, a fully busy GPU engine counts as `GPU_WEIGHT` of them and disk
//! transfers as one per `DISK_RATE`. The levels split that scale between an
//! idle process, light background work, an app in use, a process keeping a
//! core busy and a heavy load (`BOUNDS`). They are relative levels, not
//! watts: no per-process energy reading exists without a driver.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::Instant;

use crate::identity::ProcessBirthMs;
use crate::process::ProcessRow;

/// The levels from lowest to highest; `processes.power.<level>` names them.
pub const LEVELS: [&str; 5] = ["veryLow", "low", "moderate", "high", "veryHigh"];

/// Where each level above the lowest begins, in busy logical processors.
const BOUNDS: [f64; 4] = [0.1, 0.3, 0.8, 2.0];

/// A fully busy GPU engine draws about as much as this many busy logical
/// processors: more for a discrete card, less for an integrated one.
const GPU_WEIGHT: f64 = 4.0;

/// Disk transfers at this many bytes a second weigh as much as one busy
/// logical processor.
const DISK_RATE: f64 = 512.0 * 1024.0 * 1024.0;

/// A drive at full speed draws about as much as one or two busy logical
/// processors: faster figures add no more. A process's disk counters can
/// report tens of gigabytes a second over an interval, which no drive moves.
const DISK_LIMIT: f64 = 1.5;

/// The trend averages about the last two minutes in buckets this long; the
/// one filling now counts too, so the window spans 110 to 120 seconds.
const BUCKET_SECS: f64 = 10.0;
const BUCKETS: usize = 12;

/// A trend shows once this many seconds of a process have been averaged.
const TREND_MIN_SECS: f32 = 10.0;

/// One sample stands for at most this long. Past the slowest background
/// cadence (30 s); a longer gap, such as sleep, adds no more weight.
const MAX_SAMPLE_SECS: f64 = 35.0;

/// The index in `LEVELS` of an estimate.
pub fn level(estimate: f64) -> usize {
    BOUNDS
        .iter()
        .take_while(|bound| estimate >= **bound)
        .count()
}

/// A process's estimate from its share of the machine's CPU and of its
/// busiest GPU engine (both percent) and the disk bytes it moves a second.
pub fn estimate(cpu: f32, logical_cpus: u32, gpu: f32, disk_bytes: u64) -> f64 {
    let cpu_clean = if cpu.is_finite() {
        cpu.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let gpu_clean = if gpu.is_finite() {
        gpu.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let cpu = f64::from(cpu_clean) / 100.0 * f64::from(logical_cpus.max(1));
    let gpu = f64::from(gpu_clean) / 100.0 * GPU_WEIGHT;
    cpu + gpu + (disk_bytes as f64 / DISK_RATE).min(DISK_LIMIT)
}

/// The estimates of one process instance over the trend's window.
struct Trend {
    /// Estimate times seconds, and seconds, per bucket at its number modulo
    /// `BUCKETS`.
    buckets: [(f32, f32); BUCKETS],
    /// The number of the latest bucket.
    latest: u64,
    /// The pass that last listed the process.
    seen: u64,
}

impl Trend {
    fn new(bucket: u64) -> Self {
        Self {
            buckets: [(0.0, 0.0); BUCKETS],
            latest: bucket,
            seen: 0,
        }
    }

    /// Empties the buckets that have left the window by `bucket`.
    fn advance(&mut self, bucket: u64) {
        let passed = bucket.saturating_sub(self.latest).min(BUCKETS as u64);
        for step in 1..=passed {
            self.buckets[((self.latest + step) % BUCKETS as u64) as usize] = (0.0, 0.0);
        }
        self.latest = self.latest.max(bucket);
    }

    fn add(&mut self, bucket: u64, estimate: f64, secs: f64) {
        self.advance(bucket);
        let slot = &mut self.buckets[(bucket % BUCKETS as u64) as usize];
        slot.0 += (estimate * secs) as f32;
        slot.1 += secs as f32;
    }

    fn average(&self) -> Option<f32> {
        let (sum, secs) = self
            .buckets
            .iter()
            .fold((0.0, 0.0), |(sum, secs), (s, t)| (sum + s, secs + t));
        (secs >= TREND_MIN_SECS).then(|| sum / secs)
    }
}

/// Fills in each snapshot's estimates and keeps their trends. It runs after
/// the host has added the disk rates the service measures.
#[derive(Default)]
pub struct PowerTracker {
    epoch: Option<Instant>,
    last: Option<Instant>,
    trends: HashMap<(u32, ProcessBirthMs), Trend>,
    pass: u64,
}

impl PowerTracker {
    pub fn apply(&mut self, processes: &mut [ProcessRow], logical_cpus: u32, now: Instant) {
        let epoch = *self.epoch.get_or_insert(now);
        let bucket = (now.saturating_duration_since(epoch).as_secs_f64() / BUCKET_SECS) as u64;
        let secs = self
            .last
            .map(|last| now.saturating_duration_since(last).as_secs_f64())
            .filter(|secs| *secs > 0.0)
            .map(|secs| secs.min(MAX_SAMPLE_SECS));
        self.last = Some(now);
        self.pass += 1;
        for p in processes {
            p.power = None;
            p.power_trend = None;
            if p.counters_pending {
                continue;
            }
            let disk = p
                .disk_read
                .unwrap_or(0)
                .saturating_add(p.disk_write.unwrap_or(0));
            let estimate = estimate(p.cpu, logical_cpus, p.gpu, disk);
            p.power = Some(estimate as f32);
            let trend = match self.trends.entry((p.pid, p.create_time)) {
                Entry::Occupied(entry) => {
                    let trend = entry.into_mut();
                    match secs {
                        // A reading kept from an earlier query counts once.
                        Some(secs) if !p.stale && !p.sample_reused => {
                            trend.add(bucket, estimate, secs)
                        }
                        _ => trend.advance(bucket),
                    }
                    trend
                }
                // A new process's first reading has no interval of its own.
                Entry::Vacant(entry) => entry.insert(Trend::new(bucket)),
            };
            trend.seen = self.pass;
            p.power_trend = trend.average();
        }
        let pass = self.pass;
        self.trends.retain(|_, trend| trend.seen == pass);
        let reserve = self.trends.len() + 32;
        if self.trends.capacity() > reserve * 2 {
            self.trends.shrink_to(reserve);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LEVELS, PowerTracker, estimate, level};
    use crate::identity::ProcessBirthMs;
    use crate::process::ProcessRow;
    use std::time::{Duration, Instant};

    fn row(pid: u32, cpu: f32) -> ProcessRow {
        ProcessRow {
            pid,
            create_time: ProcessBirthMs::from_raw(1),
            cpu,
            ..Default::default()
        }
    }

    #[test]
    fn levels_rise_with_cpu_gpu_and_disk_activity() {
        assert_eq!(LEVELS[level(estimate(0.0, 16, 0.0, 0))], "veryLow");
        // A quarter of one of 16 logical processors.
        assert_eq!(LEVELS[level(estimate(1.5, 16, 0.0, 0))], "low");
        assert_eq!(LEVELS[level(estimate(0.0, 16, 15.0, 0))], "moderate");
        // One logical processor kept busy.
        assert_eq!(LEVELS[level(estimate(6.25, 16, 0.0, 0))], "high");
        assert_eq!(
            LEVELS[level(estimate(0.0, 16, 0.0, 600 * 1024 * 1024))],
            "high"
        );
        // Disk alone stays below the top level, however fast it reads.
        assert_eq!(LEVELS[level(estimate(0.0, 16, 0.0, 40 << 30))], "high");
        assert_eq!(LEVELS[level(estimate(50.0, 16, 80.0, 0))], "veryHigh");
        // Out-of-range readings stay within the scale.
        assert_eq!(estimate(250.0, 4, -5.0, 0), 4.0);
    }

    #[test]
    fn the_trend_averages_about_two_minutes_and_skips_reused_readings() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut tracker = PowerTracker::default();
        let mut busy = [row(7, 25.0)];
        tracker.apply(&mut busy, 4, at(0));
        assert_eq!(busy[0].power, Some(1.0));
        // Not before ten seconds have been averaged.
        for second in 1..10 {
            tracker.apply(&mut busy, 4, at(second));
            assert_eq!(busy[0].power_trend, None);
        }
        tracker.apply(&mut busy, 4, at(10));
        assert_eq!(busy[0].power_trend, Some(1.0));
        // Idle from now on: the trend falls while the busy seconds remain
        // in the window, then reaches the idle level.
        let mut idle = [row(7, 0.0)];
        tracker.apply(&mut idle, 4, at(70));
        let partly = idle[0].power_trend.unwrap();
        assert!(partly > 0.0 && partly < 1.0);
        // A reused reading adds nothing: a busy one here would raise it.
        let mut reused = [ProcessRow {
            sample_reused: true,
            ..row(7, 100.0)
        }];
        tracker.apply(&mut reused, 4, at(80));
        assert!(reused[0].power_trend.unwrap() <= partly);
        for second in (81..=140).step_by(10) {
            tracker.apply(&mut idle, 4, at(second));
        }
        assert_eq!(idle[0].power_trend, Some(0.0));
        assert_eq!(level(f64::from(idle[0].power_trend.unwrap())), 0);
    }

    #[test]
    fn pending_counters_and_new_instances_have_no_trend() {
        let start = Instant::now();
        let mut tracker = PowerTracker::default();
        let mut rows = [row(7, 10.0)];
        for second in 0..=20 {
            tracker.apply(&mut rows, 4, start + Duration::from_secs(second));
        }
        assert!(rows[0].power_trend.is_some());
        // The same PID started again is another instance.
        let mut reused_pid = [ProcessRow {
            create_time: ProcessBirthMs::from_raw(2),
            ..row(7, 10.0)
        }];
        tracker.apply(&mut reused_pid, 4, start + Duration::from_secs(21));
        assert_eq!(reused_pid[0].power_trend, None);
        let mut pending = [ProcessRow {
            counters_pending: true,
            ..row(8, 0.0)
        }];
        tracker.apply(&mut pending, 4, start + Duration::from_secs(22));
        assert_eq!((pending[0].power, pending[0].power_trend), (None, None));
        assert!(tracker.trends.is_empty());
    }

    #[test]
    fn thirty_days_and_process_bursts_shrink_power_trends() {
        let start = Instant::now();
        let mut tracker = PowerTracker::default();
        let mut burst: Vec<ProcessRow> = (1..=5_000).map(|pid| row(pid, 2.0)).collect();
        tracker.apply(&mut burst, 16, start);
        assert!(tracker.trends.capacity() >= 5_000);

        let mut steady: Vec<ProcessRow> = (1..=64).map(|pid| row(pid, 5.0)).collect();
        for hour in 1..=(30 * 24) {
            tracker.apply(&mut steady, 16, start + Duration::from_secs(hour * 3_600));
        }
        assert_eq!(tracker.trends.len(), 64);
        assert!(tracker.trends.capacity() <= 256);
    }

    #[test]
    fn power_plan_guid_roundtrip_and_rejection() {
        let g = super::parse_guid_parts("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c").unwrap();
        assert_eq!(
            super::format_guid_parts(g),
            "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"
        );
        assert!(super::parse_guid_parts("{8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C}").is_some());
        assert!(super::parse_guid_parts("not-a-guid").is_none());
        assert!(super::parse_guid_parts("").is_none());
    }
}

/// A Windows power scheme exposed to the user for game-triggered switching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerPlan {
    pub guid: String,
    pub name: String,
}

fn parse_guid_parts(text: &str) -> Option<(u32, u16, u16, [u8; 8])> {
    let s = text.trim().trim_start_matches('{').trim_end_matches('}');
    let mut parts = s.split('-');
    let p1 = parts.next()?;
    let p2 = parts.next()?;
    let p3 = parts.next()?;
    let p4 = parts.next()?;
    let p5 = parts.next()?;
    if parts.next().is_some()
        || p1.len() != 8
        || p2.len() != 4
        || p3.len() != 4
        || p4.len() != 4
        || p5.len() != 12
        || ![p1, p2, p3, p4, p5]
            .iter()
            .all(|part| part.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    let d1 = u32::from_str_radix(p1, 16).ok()?;
    let d2 = u16::from_str_radix(p2, 16).ok()?;
    let d3 = u16::from_str_radix(p3, 16).ok()?;
    let mut d4 = [0u8; 8];
    d4[0] = u8::from_str_radix(&p4[0..2], 16).ok()?;
    d4[1] = u8::from_str_radix(&p4[2..4], 16).ok()?;
    for i in 0..6 {
        d4[2 + i] = u8::from_str_radix(&p5[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some((d1, d2, d3, d4))
}

fn format_guid_parts((d1, d2, d3, d4): (u32, u16, u16, [u8; 8])) -> String {
    format!(
        "{d1:08x}-{d2:04x}-{d3:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]
    )
}

#[cfg(windows)]
fn to_win_guid(text: &str) -> Option<windows::core::GUID> {
    let (data1, data2, data3, data4) = parse_guid_parts(text)?;
    Some(windows::core::GUID {
        data1,
        data2,
        data3,
        data4,
    })
}

#[cfg(windows)]
fn from_win_guid(g: windows::core::GUID) -> String {
    format_guid_parts((g.data1, g.data2, g.data3, g.data4))
}

/// Lists all power schemes currently registered in Windows (standard user rights).
#[cfg(windows)]
pub fn list_power_plans() -> Vec<PowerPlan> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Power::{ACCESS_SCHEME, PowerEnumerate, PowerReadFriendlyName};

    let mut out = Vec::new();
    for index in 0u32..64 {
        let mut guid = windows::core::GUID::zeroed();
        let mut size = std::mem::size_of::<windows::core::GUID>() as u32;
        let status = unsafe {
            PowerEnumerate(
                None,
                None,
                None,
                ACCESS_SCHEME,
                index,
                Some((&raw mut guid).cast()),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        let mut name_bytes = 0u32;
        let _ = unsafe {
            PowerReadFriendlyName(None, Some(&guid), None, None, None, &mut name_bytes)
        };
        let name = if name_bytes >= 2 && name_bytes <= 4096 {
            let mut buf = vec![0u8; name_bytes as usize];
            let status2 = unsafe {
                PowerReadFriendlyName(
                    None,
                    Some(&guid),
                    None,
                    None,
                    Some(buf.as_mut_ptr()),
                    &mut name_bytes,
                )
            };
            if status2 == ERROR_SUCCESS {
                let words: Vec<u16> = buf
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                let end = words.iter().position(|&w| w == 0).unwrap_or(words.len());
                String::from_utf16_lossy(&words[..end]).trim().to_owned()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let guid_str = from_win_guid(guid);
        let label = if name.is_empty() {
            guid_str.clone()
        } else {
            name
        };
        out.push(PowerPlan {
            guid: guid_str,
            name: label,
        });
    }
    out
}

#[cfg(not(windows))]
pub fn list_power_plans() -> Vec<PowerPlan> {
    Vec::new()
}

/// Returns the GUID string of the currently active Windows power scheme.
#[cfg(windows)]
pub fn active_power_plan_guid() -> Option<String> {
    use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
    use windows::Win32::System::Power::PowerGetActiveScheme;

    let mut ptr: *mut windows::core::GUID = std::ptr::null_mut();
    let status = unsafe { PowerGetActiveScheme(None, &mut ptr) };
    if status != ERROR_SUCCESS || ptr.is_null() {
        return None;
    }
    let guid = unsafe { *ptr };
    unsafe {
        let _ = LocalFree(Some(HLOCAL(ptr.cast())));
    }
    Some(from_win_guid(guid))
}

#[cfg(not(windows))]
pub fn active_power_plan_guid() -> Option<String> {
    None
}

/// Which Windows power control mechanism is currently in use for game-triggered switching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerModeBackend {
    /// Traditional Control Panel power schemes (`PowerSetActiveScheme`).
    ControlPanel,
    /// Windows 11 Modern Standby overlay power modes (`PowerSetActiveOverlayScheme`).
    Win11Overlay,
}

/// Canonical Windows 11 overlay power mode GUIDs (Best Power Efficiency / Balanced / Best Performance).
pub const OVERLAY_BEST_POWER_EFFICIENCY: &str = "961cc777-2547-4f9d-8174-7d86181b8a7a";
pub const OVERLAY_BALANCED: &str = "00000000-0000-0000-0000-000000000000";
pub const OVERLAY_BEST_PERFORMANCE: &str = "ded574b5-45a0-4f42-8737-46345c09c238";

#[cfg(windows)]
mod overlay_api {
    use super::{from_win_guid, to_win_guid};
    use std::sync::OnceLock;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{GUID, PCSTR, w};

    type GetActualOverlayFn = unsafe extern "system" fn(*mut GUID) -> u32;
    type SetActiveOverlayFn = unsafe extern "system" fn(*const GUID) -> u32;

    struct Procs {
        get: Option<GetActualOverlayFn>,
        set: Option<SetActiveOverlayFn>,
    }

    fn procs() -> &'static Procs {
        static PROCS: OnceLock<Procs> = OnceLock::new();
        PROCS.get_or_init(|| unsafe {
            let Ok(hmod) = LoadLibraryW(w!("powrprof.dll")) else {
                return Procs {
                    get: None,
                    set: None,
                };
            };
            let get = GetProcAddress(
                hmod,
                PCSTR(c"PowerGetActualOverlayScheme".as_ptr().cast()),
            )
            .map(|f| std::mem::transmute::<_, GetActualOverlayFn>(f));
            let set = GetProcAddress(
                hmod,
                PCSTR(c"PowerSetActiveOverlayScheme".as_ptr().cast()),
            )
            .map(|f| std::mem::transmute::<_, SetActiveOverlayFn>(f));
            Procs { get, set }
        })
    }

    pub fn supported() -> bool {
        let p = procs();
        if p.get.is_none() || p.set.is_none() {
            return false;
        }
        // Verify the OS actually answers a live query (Win10 1709+ / Win11).
        active().is_some()
    }

    pub fn active() -> Option<String> {
        let get = procs().get?;
        let mut guid = GUID::zeroed();
        let status = unsafe { get(&mut guid) };
        if status != 0 {
            return None;
        }
        let s = from_win_guid(guid);
        // Normalize Windows' alternate Balanced overlay GUID to canonical zero GUID.
        if s.eq_ignore_ascii_case("381b4222-f694-41f0-9685-ff5bb260df2e") {
            Some(super::OVERLAY_BALANCED.to_owned())
        } else {
            Some(s)
        }
    }

    pub fn set_active(guid: &str) -> Result<(), u32> {
        let Some(set) = procs().set else {
            return Err(50); // ERROR_NOT_SUPPORTED
        };
        let Some(g) = to_win_guid(guid) else {
            return Err(87); // ERROR_INVALID_PARAMETER
        };
        let status = unsafe { set(&g) };
        if status == 0 {
            Ok(())
        } else {
            Err(status)
        }
    }
}

/// Whether Windows 11 overlay power modes (Best Power Efficiency / Balanced / Best Performance)
/// are supported on this machine.
pub fn overlay_power_modes_supported() -> bool {
    #[cfg(windows)]
    {
        overlay_api::supported()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns the 3 standard Windows 11 overlay power modes.
/// `name` holds a stable key (`efficiency` | `balanced` | `performance`) so the UI can localize it.
pub fn list_overlay_power_modes() -> Vec<PowerPlan> {
    vec![
        PowerPlan {
            guid: OVERLAY_BEST_POWER_EFFICIENCY.to_owned(),
            name: "efficiency".to_owned(),
        },
        PowerPlan {
            guid: OVERLAY_BALANCED.to_owned(),
            name: "balanced".to_owned(),
        },
        PowerPlan {
            guid: OVERLAY_BEST_PERFORMANCE.to_owned(),
            name: "performance".to_owned(),
        },
    ]
}

/// Returns the active Windows 11 overlay power mode GUID string, if supported.
pub fn active_overlay_power_mode_guid() -> Option<String> {
    #[cfg(windows)]
    {
        overlay_api::active()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Activates a Windows 11 overlay power mode by GUID (standard user rights).
pub fn set_active_overlay_power_mode(guid: &str) -> Result<(), u32> {
    #[cfg(windows)]
    {
        overlay_api::set_active(guid)
    }
    #[cfg(not(windows))]
    {
        let _ = guid;
        Ok(())
    }
}

/// Returns the effective power mode backend and available choices:
/// - If Control Panel has `>= 2` power schemes, uses Control Panel schemes.
/// - Otherwise (e.g. Modern Standby Win11 laptops exposing only "Balanced"), automatically falls
///   back to Windows 11's 3-tier overlay power modes when supported by the OS.
pub fn list_effective_power_modes() -> (PowerModeBackend, Vec<PowerPlan>) {
    let plans = list_power_plans();
    if plans.len() >= 2 {
        (PowerModeBackend::ControlPanel, plans)
    } else if overlay_power_modes_supported() {
        (PowerModeBackend::Win11Overlay, list_overlay_power_modes())
    } else {
        (PowerModeBackend::ControlPanel, plans)
    }
}

/// Queries the currently active GUID for the given backend.
pub fn active_effective_power_mode(backend: PowerModeBackend) -> Option<String> {
    match backend {
        PowerModeBackend::ControlPanel => active_power_plan_guid(),
        PowerModeBackend::Win11Overlay => active_overlay_power_mode_guid(),
    }
}

/// Activates `guid` using the selected backend (standard user rights).
pub fn set_effective_power_mode(backend: PowerModeBackend, guid: &str) -> Result<(), u32> {
    match backend {
        PowerModeBackend::ControlPanel => set_active_power_plan(guid),
        PowerModeBackend::Win11Overlay => set_active_overlay_power_mode(guid),
    }
}

/// Activates the Windows power scheme identified by `guid` (standard user rights).
#[cfg(windows)]
pub fn set_active_power_plan(guid: &str) -> Result<(), u32> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Power::PowerSetActiveScheme;

    let Some(g) = to_win_guid(guid) else {
        return Err(87); // ERROR_INVALID_PARAMETER
    };
    let status = unsafe { PowerSetActiveScheme(None, Some(&g)) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(status.0)
    }
}

#[cfg(not(windows))]
pub fn set_active_power_plan(_guid: &str) -> Result<(), u32> {
    Ok(())
}
