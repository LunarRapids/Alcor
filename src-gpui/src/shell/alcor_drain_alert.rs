//! DC Battery High-Drain Background Process Alert (`DrainTracker`).
//!
//! Zero-overhead design:
//! - Piggybacks directly on Alcor's existing sampler snapshot delivery (zero extra threads,
//!   zero extra Win32 queries).
//! - Disabled by default (`power.drain_alert_enabled = false`).
//! - Triggers ONLY while on battery (DC), display is on, NOT in fullscreen, and excludes
//!   recognized/whitelisted games, system idle/kernel processes, and Alcor itself.
//! - Applies a 30-minute per-instance cooldown plus manual "Ignore this session" suppression
//!   keyed by `(pid, create_time)` so notifications never spam.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use alcor_app::settings::DrainAlertSensitivity;
use alcor_core::Snapshot;

const COOLDOWN: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct DrainAlertEvent {
    pub pid: u32,
    pub create_time: i64,
    pub name: String,
    pub cpu_percent: f32,
}

#[derive(Default)]
pub struct DrainTracker {
    /// Accumulated sustained high-CPU duration `(first_seen, last_seen)` per `(pid, create_time)`.
    streaks: HashMap<(u32, i64), (Instant, Instant)>,
    /// Last alert timestamp per `(pid, create_time)` to enforce 30-minute cooldown.
    cooldowns: HashMap<(u32, i64), Instant>,
    /// Process instances explicitly ignored by the user ("Ignore this time") until exit.
    ignored: HashSet<(u32, i64)>,
}

fn is_excluded_system_process(pid: u32, name: &str) -> bool {
    if pid == 0 || pid == 4 || pid == std::process::id() {
        return true;
    }
    let trimmed = name.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("system")
        || trimmed.eq_ignore_ascii_case("system idle process")
        || trimmed.eq_ignore_ascii_case("idle")
        || trimmed.eq_ignore_ascii_case("memory compression")
        || trimmed.eq_ignore_ascii_case("registry")
        || trimmed.eq_ignore_ascii_case("secure system")
        || trimmed.eq_ignore_ascii_case("alcor.exe")
        || trimmed.eq_ignore_ascii_case("alcor-service.exe")
}

impl DrainTracker {
    pub fn ignore_instance(&mut self, pid: u32, create_time: i64) {
        self.ignored.insert((pid, create_time));
        self.streaks.remove(&(pid, create_time));
    }

    pub fn clear_streaks(&mut self) {
        self.streaks.clear();
    }

    /// Evaluates one sampler snapshot and returns at most one qualifying high-drain process alert.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        &mut self,
        snapshot: &Snapshot,
        enabled: bool,
        sensitivity: DrainAlertSensitivity,
        on_ac: bool,
        fullscreen: bool,
        suppress_in_fullscreen: bool,
        display_on: bool,
        active_game_pid: Option<u32>,
        now: Instant,
    ) -> Option<DrainAlertEvent> {
        if !enabled || on_ac || !display_on || (fullscreen && suppress_in_fullscreen) {
            if !self.streaks.is_empty() {
                self.streaks.clear();
            }
            return None;
        }

        let (cpu_min, min_secs) = sensitivity.thresholds();
        let required_dur = Duration::from_secs(u64::from(min_secs));
        let mut winner: Option<DrainAlertEvent> = None;

        for p in &snapshot.processes {
            // Fast-path: >99% of processes sit below cpu_min; reject non-finite/low values
            // before touching HashMap/Mutex/game-whitelist lookups.
            if !p.cpu.is_finite() || f64::from(p.cpu) < cpu_min {
                if !self.streaks.is_empty() {
                    self.streaks.remove(&(p.pid, p.create_time.raw()));
                }
                continue;
            }
            let key = (p.pid, p.create_time.raw());
            if is_excluded_system_process(p.pid, &p.name)
                || active_game_pid == Some(p.pid)
                || self.ignored.contains(&key)
                || alcor_core::game_detect::is_whitelisted_game(&p.name)
            {
                if !self.streaks.is_empty() {
                    self.streaks.remove(&key);
                }
                continue;
            }
            let entry = self.streaks.entry(key).or_insert((now, now));
            // Allow 10s/30s tray background sampling intervals with timer jitter,
            // while still resetting cleanly across sleep/wake pauses (> 75 s).
            if now.saturating_duration_since(entry.1) > Duration::from_secs(75) {
                entry.0 = now;
            }
            entry.1 = now;

            if now.saturating_duration_since(entry.0) >= required_dur {
                let cooling = self
                    .cooldowns
                    .get(&key)
                    .is_some_and(|last| now.saturating_duration_since(*last) < COOLDOWN);
                if !cooling
                    && winner
                        .as_ref()
                        .is_none_or(|cur| p.cpu > cur.cpu_percent)
                {
                    winner = Some(DrainAlertEvent {
                        pid: p.pid,
                        create_time: p.create_time.raw(),
                        name: p.name.to_string(),
                        cpu_percent: p.cpu,
                    });
                }
            }
        }

        // Prune exited processes only when snapshot actually contains process rows
        // (process-skipped tray snapshots must never wipe user "Ignore this session" state).
        if !snapshot.processes.is_empty()
            && (!self.streaks.is_empty() || !self.cooldowns.is_empty() || !self.ignored.is_empty())
        {
            let live_keys: HashSet<(u32, i64)> = snapshot
                .processes
                .iter()
                .map(|p| (p.pid, p.create_time.raw()))
                .collect();
            self.streaks.retain(|k, _| live_keys.contains(k));
            self.cooldowns.retain(|k, last| {
                live_keys.contains(k) && now.saturating_duration_since(*last) < COOLDOWN
            });
            self.ignored.retain(|k| live_keys.contains(k));
        }

        if let Some(ref ev) = winner {
            let key = (ev.pid, ev.create_time);
            self.cooldowns.insert(key, now);
            self.streaks.remove(&key);
        }
        winner
    }
}

static TRACKER: Mutex<Option<DrainTracker>> = Mutex::new(None);

pub fn ignore_instance(pid: u32, create_time: i64) {
    if let Ok(mut g) = TRACKER.lock() {
        g.get_or_insert_with(DrainTracker::default)
            .ignore_instance(pid, create_time);
    }
}

pub fn evaluate_live(
    snapshot: &Snapshot,
    enabled: bool,
    sensitivity: DrainAlertSensitivity,
    suppress_in_fullscreen: bool,
    active_game_pid: Option<u32>,
) -> Option<DrainAlertEvent> {
    if !enabled {
        if let Ok(mut g) = TRACKER.lock()
            && let Some(ref mut t) = *g
        {
            t.clear_streaks();
        }
        return None;
    }
    let on_ac = alcor_core::qos::is_on_ac_power();
    let fullscreen = alcor_core::qos::is_fullscreen_active();
    let display_on = alcor_core::qos::is_display_on() && !alcor_core::qos::is_session_locked();
    TRACKER.lock().ok().and_then(|mut g| {
        g.get_or_insert_with(DrainTracker::default).evaluate(
            snapshot,
            enabled,
            sensitivity,
            on_ac,
            fullscreen,
            suppress_in_fullscreen,
            display_on,
            active_game_pid,
            Instant::now(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alcor_core::identity::ProcessBirthMs;
    use alcor_core::process::ProcessRow;

    fn snap_with(pid: u32, create_time: i64, name: &str, cpu: f32) -> Snapshot {
        let mut s = Snapshot::default();
        s.processes.push(ProcessRow {
            pid,
            create_time: ProcessBirthMs::from_raw(create_time),
            name: name.into(),
            cpu,
            ..Default::default()
        });
        s
    }

    #[test]
    fn never_alerts_on_ac_or_fullscreen_or_active_game() {
        let mut t = DrainTracker::default();
        let base = Instant::now();
        let s = snap_with(4242, 100, "heavy.exe", 60.0);

        // AC power: never alerts.
        assert!(t
            .evaluate(&s, true, DrainAlertSensitivity::Standard, true, false, true, true, None, base)
            .is_none());
        assert!(t
            .evaluate(
                &s,
                true,
                DrainAlertSensitivity::Standard,
                true,
                false,
                true,
                true,
                None,
                base + Duration::from_secs(40),
            )
            .is_none());

        // Fullscreen on DC with suppress_in_fullscreen = true: silent.
        assert!(t
            .evaluate(&s, true, DrainAlertSensitivity::Standard, false, true, true, true, None, base)
            .is_none());

        // Active game PID on DC: excluded.
        assert!(t
            .evaluate(
                &s,
                true,
                DrainAlertSensitivity::Standard,
                false,
                false,
                true,
                true,
                Some(4242),
                base,
            )
            .is_none());
        assert!(t
            .evaluate(
                &s,
                true,
                DrainAlertSensitivity::Standard,
                false,
                false,
                true,
                true,
                Some(4242),
                base + Duration::from_secs(45),
            )
            .is_none());
    }

    #[test]
    fn sustained_dc_high_cpu_alerts_once_then_respects_cooldown_and_ignore() {
        let mut t = DrainTracker::default();
        let base = Instant::now();
        let s = snap_with(5150, 777, "runaway.exe", 38.0);

        // First 29s: no alert yet (Standard requires 30s).
        assert!(t
            .evaluate(&s, true, DrainAlertSensitivity::Standard, false, false, true, true, None, base)
            .is_none());
        for sec in 1..30 {
            assert!(t
                .evaluate(
                    &s,
                    true,
                    DrainAlertSensitivity::Standard,
                    false,
                    false,
                    true,
                    true,
                    None,
                    base + Duration::from_secs(sec),
                )
                .is_none());
        }
        // At 30s: triggers!
        let ev = t
            .evaluate(
                &s,
                true,
                DrainAlertSensitivity::Standard,
                false,
                false,
                true,
                true,
                None,
                base + Duration::from_secs(30),
            )
            .expect("should alert at 30s");
        assert_eq!(ev.pid, 5150);
        assert_eq!(ev.name, "runaway.exe");

        // During 30-min cooldown: suppressed even if CPU stays high.
        for sec in 31..80 {
            assert!(t
                .evaluate(
                    &s,
                    true,
                    DrainAlertSensitivity::Standard,
                    false,
                    false,
                    true,
                    true,
                    None,
                    base + Duration::from_secs(sec),
                )
                .is_none());
        }

        // Manual ignore suppresses a different process instance until it restarts.
        let s2 = snap_with(6000, 888, "ignored.exe", 55.0);
        t.ignore_instance(6000, 888);
        for sec in 0..40 {
            assert!(t
                .evaluate(
                    &s2,
                    true,
                    DrainAlertSensitivity::Sensitive,
                    false,
                    false,
                    true,
                    true,
                    None,
                    base + Duration::from_secs(sec),
                )
                .is_none());
        }
    }
}
