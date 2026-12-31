//! The sampling thread: produces snapshots on a fixed cadence and streams them
//! to renderer subscribers through a local channel.

use std::io;
use std::path::PathBuf;
#[cfg(any(windows, test))]
use std::sync::Arc;
#[cfg(any(windows, test))]
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;
#[cfg(any(windows, test))]
use std::time::Instant;

use crate::channel::Channel;
#[cfg(windows)]
use alcor_core::Collector;
use alcor_core::Snapshot;
use alcor_core::history;
#[cfg(windows)]
use alcor_core::power::PowerTracker;
use alcor_core::watch::{WatchAction, WatchError, WatchView};
#[cfg(windows)]
use alcor_service::{DiskClient, NetworkClient, RuleRunner, SensorClient};

/// Shortest window over which CPU percentages are still meaningful.
#[cfg(any(windows, test))]
const MIN_SAMPLE_GAP: Duration = Duration::from_millis(250);
/// Cadence while the window is minimized or in the tray until the settings
/// say otherwise: history and the process rules keep going, and the first
/// frame after showing is fresh, at a fraction of the cost.
pub const BACKGROUND_INTERVAL: Duration = Duration::from_secs(5);
/// Cadence while the view is paused, for history and the rules.
#[cfg(any(windows, test))]
const PAUSED_INTERVAL: Duration = Duration::from_secs(5);
pub const DEFAULT_INTERVAL: Duration = Duration::from_millis(1000);

/// What the window is doing, as far as the cadence goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowState {
    Shown,
    Minimized,
    /// Hidden in the tray, or not shown yet (started with --hidden).
    Hidden,
}

type Probe = Box<dyn Fn() -> WindowState + Send>;

/// Publish an action's refresh once a native process query that started after
/// it is accepted. Cached rows and late pre-action replies
/// must not consume it, even when their enclosing snapshot is newly built.
#[cfg(any(windows, test))]
fn publish_refresh(pending: &mut Option<Instant>, observed: Option<Instant>) -> bool {
    let Some(requested) = *pending else {
        return false;
    };
    let ready = observed.is_some_and(|started| started >= requested);
    if ready {
        *pending = None;
    }
    ready
}

pub enum Control {
    Shutdown(Sender<()>),
    Subscribe(Channel<Snapshot>),
    SetInterval(Duration),
    /// How often to sample while minimized and while in the tray.
    SetBackgroundIntervals {
        minimized: Duration,
        tray: Duration,
    },
    SetKernelSensors(bool),
    /// Which process rows carry the counters only optional columns and the
    /// details pane show. With `fill`, rows that join are sampled at once
    /// rather than after an interval.
    SetExtraCounters {
        rows: alcor_core::ExtraCounters,
        fill: bool,
    },
    SetProcessUserNames(bool),
    SetPaused(bool),
    /// Power transitions also stop rules and the independent sensor clock.
    Standby(bool),
    /// Take a sample now (e.g. right after ending a process, or on show).
    Refresh,
    /// Tells what the window is currently doing.
    SetWindowProbe(Probe),
    /// Starts recording history into this folder, or stops with None.
    SetHistoryDir(Option<PathBuf>),
    SetHistoryOptions(PathBuf, history::HistoryOptions),
    /// Close both writers and acknowledge after maintenance has quiesced.
    PauseHistory(Sender<()>),
    ResumeWatch {
        dir: PathBuf,
        keep_observation: bool,
    },
    Watch(
        PathBuf,
        WatchAction,
        Sender<Result<Option<WatchView>, WatchError>>,
    ),
}

pub struct Sampler {
    tx: Sender<Control>,
}

/// When the sampling thread samples: the next timed tick, and the last sample.
#[cfg(any(windows, test))]
struct Schedule {
    next_tick: Instant,
    last_sample: Instant,
    /// The cadence when the last sample was taken.
    last_period: Duration,
    /// No snapshot has been taken since the collector established its baselines.
    first_sample: bool,
}

#[cfg(any(windows, test))]
impl Schedule {
    fn new(now: Instant, period: Duration) -> Self {
        Self {
            next_tick: now + MIN_SAMPLE_GAP,
            last_sample: now,
            last_period: period,
            first_sample: true,
        }
    }

    fn wait(&self, now: Instant) -> Duration {
        self.next_tick.saturating_duration_since(now)
    }

    /// Start a new grid after wake. Keep the minimum gap on a quick off/on.
    fn resume(&mut self, now: Instant) {
        self.next_tick = now.max(self.last_sample + MIN_SAMPLE_GAP);
    }

    /// A changed cadence counts from the last sample.
    fn restart(&mut self, period: Duration) {
        // Startup controls may choose a long foreground or tray interval.
        // Keep the first snapshot due once the rate counters have a baseline.
        let wait = if self.first_sample {
            MIN_SAMPLE_GAP
        } else {
            period
        };
        self.next_tick = self.last_sample + wait;
    }

    /// A timed tick. The next one stays on the grid of `period`, the cadence
    /// of what the window is doing now (a full period from now after falling
    /// behind); skipping ticks of the shown cadence instead made a 5 s
    /// background cadence 6 s, or 10 s at a 5 s interval.
    fn tick(&mut self, now: Instant, period: Duration) {
        self.next_tick += period;
        if self.next_tick < now {
            self.next_tick = now + period;
        }
    }

    /// Whether a sample on demand is taken now: not this soon after the last
    /// one. That one stays on screen then, but a tick still on a slower
    /// background grid comes in to `period` all the same, so a window back
    /// right after a background tick does not wait out a background cadence.
    fn demand(&mut self, now: Instant, period: Duration) -> bool {
        if now.saturating_duration_since(self.last_sample) >= MIN_SAMPLE_GAP {
            return true;
        }
        self.next_tick = self.next_tick.min(self.last_sample + period);
        false
    }

    /// A sample on demand came too soon and is owed: the next one comes once
    /// the minimum gap is over, not a (paused, say) cadence later.
    fn owe(&mut self) {
        self.next_tick = self.next_tick.min(self.last_sample + MIN_SAMPLE_GAP);
    }

    /// Records a sample taken now at the cadence `period`. Returns how old the
    /// results the service clients requested at the last sample may be by
    /// now: up to that sample's cadence, which on coming back is the slower
    /// background one. Judged by the shown cadence alone, the first frame
    /// back dropped them (no network column, no disk readings).
    fn taken(&mut self, now: Instant, forced: bool, period: Duration) -> Duration {
        let stale_after = period.max(self.last_period);
        if self.first_sample {
            self.next_tick = now + period;
            self.first_sample = false;
        }
        self.last_sample = now;
        self.last_period = period;
        if forced {
            // A sample on demand (the window coming back, say) pulls in a tick
            // still on the slower background grid.
            self.next_tick = self.next_tick.min(now + period);
        }
        stale_after
    }
}

/// How often to sample: the chosen interval while shown, the background ones
/// while minimized or in the tray, and no faster than every 5 s while paused.
#[cfg(any(windows, test))]
fn cadence(
    state: WindowState,
    paused: bool,
    interval: Duration,
    minimized: Duration,
    tray: Duration,
) -> Duration {
    match state {
        WindowState::Hidden => tray,
        WindowState::Minimized => minimized,
        WindowState::Shown if paused => interval.max(PAUSED_INTERVAL),
        WindowState::Shown => interval,
    }
}

impl Sampler {
    /// Fixtures supply snapshots in the frontend and need no native collectors
    /// or privileged-service clients. Controls on this handle are discarded.
    pub fn inactive() -> Self {
        let (tx, _rx) = mpsc::channel();
        Self { tx }
    }

    /// Starts the sampling thread. The collector is built there, so its setup
    /// (PDH queries, adapter enumeration, a priming sample) overlaps the
    /// native window startup instead of delaying it.
    /// Every sample also queues process rules and goes into the history.
    #[cfg(windows)]
    pub fn spawn(
        make_collector: impl FnOnce() -> Collector + Send + 'static,
        rules: Arc<RuleRunner>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Control>();
        std::thread::Builder::new()
            .name("alcor-sampler".into())
            .spawn(move || {
                alcor_core::qos::apply_background_eco_qos();
                let mut collector = make_collector();
                let mut network = NetworkClient::spawn();
                let mut disk = DiskClient::spawn();
                let mut sensors = SensorClient::spawn();
                let mut power = PowerTracker::default();
                let mut kernel_sensors = false;
                let mut extra_counters = alcor_core::ExtraCounters::Off;
                let mut subscriber: Option<Channel<Snapshot>> = None;
                let mut window: Option<Probe> = None;
                let mut interval = DEFAULT_INTERVAL;
                let mut minimized = BACKGROUND_INTERVAL;
                let mut tray = BACKGROUND_INTERVAL;
                let mut paused = false;
                let mut standby = false;
                let mut schedule = Schedule::new(Instant::now(), interval);
                let mut last_cache_sweep = Instant::now();
                // Both immediately sampled and deferred actions need an
                // accepted post-action process query before their refresh ends.
                let mut owed = None;

                loop {
                    // Stay responsive to shutdown and control barriers without
                    // waking for expired ticks while suspended or in standby.
                    let received = if standby {
                        rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    } else {
                        rx.recv_timeout(schedule.wait(Instant::now()))
                    };
                    let state = window.as_ref().map_or(WindowState::Shown, |probe| probe());
                    let forced = match received {
                        Ok(Control::SetKernelSensors(enabled)) => {
                            kernel_sensors = enabled;
                            if !enabled {
                                sensors.disable();
                            }
                            enabled
                        }
                        Ok(Control::SetExtraCounters { rows, fill }) => {
                            let added = fill && rows.adds_to(&extra_counters);
                            collector.set_extra_counters(rows.clone());
                            extra_counters = rows;
                            if !added {
                                continue;
                            }
                            true
                        }
                        Ok(Control::Subscribe(ch)) => {
                            subscriber = Some(ch);
                            true
                        }
                        Ok(Control::SetInterval(d)) => {
                            interval = d;
                            schedule.restart(cadence(state, paused, interval, minimized, tray));
                            continue;
                        }
                        Ok(Control::SetBackgroundIntervals {
                            minimized: m,
                            tray: t,
                        }) => {
                            (minimized, tray) = (m, t);
                            schedule.restart(cadence(state, paused, interval, minimized, tray));
                            continue;
                        }
                        Ok(Control::SetPaused(p)) => {
                            paused = p;
                            schedule.restart(cadence(state, paused, interval, minimized, tray));
                            continue;
                        }
                        Ok(Control::SetProcessUserNames(enabled)) => {
                            collector.set_process_user_names_with(
                                enabled,
                                alcor_service::process_user_names,
                            );
                            continue;
                        }
                        Ok(Control::Standby(sleeping)) => {
                            standby = sleeping;
                            if sleeping {
                                sensors.disable();
                            } else {
                                schedule.resume(Instant::now());
                            }
                            log::info!("sampler: standby={sleeping}");
                            continue;
                        }
                        Ok(Control::Shutdown(reply)) => {
                            let _ = reply.send(());
                            return;
                        }
                        Ok(Control::Refresh) => true,
                        Ok(Control::SetWindowProbe(probe)) => {
                            window = Some(probe);
                            continue;
                        }
                        Ok(Control::SetHistoryOptions(_, _)) => {
                            continue;
                        }
                        Ok(Control::PauseHistory(reply)) => {
                            let _ = reply.send(());
                            continue;
                        }
                        Ok(Control::ResumeWatch { .. }) => {
                            continue;
                        }
                        Ok(Control::SetHistoryDir(_)) => {
                            continue;
                        }
                        Ok(Control::Watch(_, _, reply)) => {
                            let _ =
                                reply.send(Err(alcor_core::watch::WatchError::UnsupportedPlatform));
                            continue;
                        }
                        Err(RecvTimeoutError::Timeout) => false,
                        Err(RecvTimeoutError::Disconnected) => return,
                    };

                    // The cadence of what the window is doing now.
                    let main_visible = alcor_core::qos::is_main_window_visible();
                    let background = state != WindowState::Shown || !main_visible;
                    let mut period = cadence(state, paused, interval, minimized, tray);
                    if background {
                        // On battery DC with hardware power save enabled, automatically throttle
                        // background/monitor polling to >= 2.5s to maximize laptop endurance.
                        let min_bg = if alcor_core::qos::dc_hardware_power_save_active() {
                            Duration::from_millis(2500)
                        } else {
                            Duration::from_millis(1000)
                        };
                        if period < min_bg {
                            period = min_bg;
                        }
                    }
                    let now = Instant::now();
                    if subscriber.is_none() {
                        if !forced {
                            schedule.tick(now, period);
                        }
                        continue;
                    }
                    // Low-power deep sleep gate when main window is hidden:
                    // - Display off (with no Fault Trace / Telemetry SHM): sleep 120s (woken instantly by WM_POWERBROADCAST on display wake)
                    // - Totally idle (no monitors, no rules, no flyout, hidden tray icon, no active background telemetry): sleep 120s
                    // - Fullscreen active without Desktop Monitor or active background telemetry: back off to 3-5s check
                    let flyout_open = alcor_core::qos::is_flyout_open();
                    let screen_awake = alcor_core::qos::is_display_on()
                        && !alcor_core::qos::is_session_locked();
                    let bg_flags = alcor_core::qos::background_telemetry_flags();
                    let fault_trace_on = (bg_flags & alcor_core::qos::BG_FAULT_TRACE) != 0;
                    let stutter_trace_on = (bg_flags & alcor_core::qos::BG_STUTTER_TRACE) != 0;
                    let telemetry_shm_on = (bg_flags & alcor_core::qos::BG_TELEMETRY_SHM) != 0;
                    let drain_alert_on = (bg_flags & alcor_core::qos::BG_DRAIN_ALERT) != 0
                        && !alcor_core::qos::is_on_ac_power();
                    let hw_alert_on = (bg_flags & alcor_core::qos::BG_HW_ALERT) != 0;
                    let game_running_for_stutter = stutter_trace_on
                        && screen_awake
                        && alcor_core::game_detect::active_foreground_game().is_some();
                    let bg_telemetry_active = fault_trace_on
                        || telemetry_shm_on
                        || drain_alert_on
                        || hw_alert_on
                        || game_running_for_stutter;
                    let mut hw_mask = if main_visible || flyout_open {
                        alcor_core::qos::HW_ALL
                    } else {
                        alcor_core::qos::monitor_hardware_mask()
                    };
                    if game_running_for_stutter {
                        hw_mask |= alcor_core::qos::HW_GPUS
                            | alcor_core::qos::HW_DISKS
                            | alcor_core::qos::HW_NICS;
                    }
                    let pending_refresh = forced || owed.is_some();
                    // Display off / session lock deep-sleep gate applies even when the main
                    // window was left open before locking Windows (Win+L).
                    if !screen_awake && !fault_trace_on && !telemetry_shm_on {
                        sensors.disable();
                        // Woken instantaneously by WM_POWERBROADCAST / WM_WTSSESSION_CHANGE on wake/unlock.
                        schedule.tick(now, Duration::from_secs(600));
                        continue;
                    }
                    if !main_visible && !pending_refresh {
                        if !flyout_open
                            && !rules.has_active_rules()
                            && hw_mask == 0
                            && !alcor_core::qos::is_taskbar_monitor_active()
                            && !alcor_core::qos::tray_live_readings()
                            && !alcor_core::qos::is_gamebar_active()
                            && !bg_telemetry_active
                        {
                            sensors.disable();
                            // If Stutter Trace is enabled in tray-only mode, check every 4s for
                            // foreground game launch so traces don't wait 10 minutes; otherwise
                            // park for 600s (woken instantaneously by Control::Refresh).
                            let idle_sleep = if stutter_trace_on {
                                Duration::from_secs(4)
                            } else {
                                Duration::from_secs(600)
                            };
                            schedule.tick(now, idle_sleep);
                            continue;
                        }
                        if alcor_core::qos::is_fullscreen_active()
                            && !alcor_core::qos::is_gamebar_active()
                            && !bg_telemetry_active
                        {
                            sensors.disable();
                            let fs_sleep = if alcor_core::qos::dc_hardware_power_save_active() {
                                Duration::from_secs(5)
                            } else {
                                Duration::from_secs(3)
                            };
                            schedule.tick(now, fs_sleep);
                            continue;
                        }
                    }
                    if !forced {
                        schedule.tick(now, period);
                    }
                    if forced {
                        owed = Some(now);
                    }
                    if standby {
                        continue;
                    }
                    let Some(epoch) = alcor_core::standby::active() else {
                        continue;
                    };
                    if forced && !schedule.demand(now, period) {
                        schedule.owe();
                        continue;
                    }

                    let stale_after = schedule.taken(now, forced, period);
                    collector.set_background(background);
                    let need_procs_bg =
                        fault_trace_on || drain_alert_on || game_running_for_stutter;
                    let skip_procs = !main_visible
                        && !flyout_open
                        && !rules.has_active_rules()
                        && !need_procs_bg;
                    collector.set_skip_processes(skip_procs);
                    collector.set_hardware_mask(hw_mask);
                    let mut builder = collector.sample_unsealed();
                    // A slow provider can finish after an entire sleep/wake cycle.
                    if !epoch.current() {
                        continue;
                    }
                    let snapshot = builder.snapshot_mut();
                    // Skip privileged-service IPC + PawnIO MSR/SMBus reads when hidden and no monitor needs sensors.
                    // Under DC hardware power save, pace slow-changing kernel sensor IPC to >= 4s.
                    if kernel_sensors && (hw_mask & alcor_core::qos::HW_KERNEL_SENSORS) != 0 {
                        let sensor_period = if alcor_core::qos::dc_hardware_power_save_active() {
                            period.max(Duration::from_secs(4))
                        } else {
                            period
                        };
                        sensors.enrich(snapshot, true, sensor_period, stale_after);
                    } else {
                        sensors.disable();
                    }
                    // Only run per-process ETW network/disk/power accounting when main window is open!
                    if !background {
                        network.enrich(snapshot, stale_after);
                        disk.enrich(snapshot, stale_after);
                        if let Some(failure) = disk.new_failure() {
                            log::warn!("per-process disk I/O unavailable: {failure}");
                        }
                        let logical_cpus = snapshot.system.logical_cpus;
                        power.apply(&mut snapshot.processes, logical_cpus, Instant::now());
                    }
                    let snapshot = builder.seal();
                    if !epoch.current() {
                        continue;
                    }
                    if !snapshot.processes.is_empty() {
                        rules.observe(&snapshot.processes, &snapshot.hardware.cpu);
                    }
                    let sweep_interval = if background {
                        Duration::from_secs(60)
                    } else {
                        Duration::from_secs(15)
                    };
                    if now.saturating_duration_since(last_cache_sweep) >= sweep_interval {
                        last_cache_sweep = now;
                        alcor_core::services::sweep_caches();
                    }
                    // A paused view stays as it is, except right after an action.
                    let completed_at = if skip_procs {
                        Some(now)
                    } else {
                        collector.process_sample_started()
                    };
                    let send = publish_refresh(&mut owed, completed_at) || !paused;
                    if let Some(ch) = &subscriber
                        && send
                        && ch.send(snapshot).is_err()
                    {
                        subscriber = None;
                    }
                }
            })
            .expect("spawn sampler thread");
        Self { tx }
    }

    pub fn shutdown(&self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Control::Shutdown(tx)).is_ok() {
            // A storage driver can keep the worker inside a query indefinitely.
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }

    pub fn send(&self, control: Control) {
        let _ = self.tx.send(control);
    }
}

#[derive(Debug)]
pub enum ClearHistoryError {
    SamplerStalled,
    Io(io::Error),
}

/// Coordinates history and observation storage pauses and cleanup against the sampler thread.
pub struct StorageController;

impl StorageController {
    pub fn resume_history(
        sampler: &Sampler,
        dir: &std::path::Path,
        recording_allowed: bool,
        history_enabled: bool,
        options: history::HistoryOptions,
        keep_observation: bool,
    ) {
        if recording_allowed {
            sampler.send(Control::SetHistoryOptions(dir.into(), options));
            sampler.send(Control::SetHistoryDir(history_enabled.then(|| dir.into())));
        }
        sampler.send(Control::ResumeWatch {
            dir: dir.into(),
            keep_observation,
        });
    }

    pub fn pause_history(
        sampler: &Sampler,
        dir: &std::path::Path,
        recording_allowed: bool,
        history_enabled: bool,
        options: history::HistoryOptions,
    ) -> Result<(), ClearHistoryError> {
        let (tx, rx) = mpsc::channel();
        sampler.send(Control::PauseHistory(tx));
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // FIFO order restores recording even if the stalled sampler handles the pause later.
                Self::resume_history(
                    sampler,
                    dir,
                    recording_allowed,
                    history_enabled,
                    options,
                    true,
                );
                Err(ClearHistoryError::SamplerStalled)
            }
        }
    }

    pub fn clear_history(
        sampler: &Sampler,
        dir: &std::path::Path,
        recording_allowed: bool,
        history_enabled: bool,
        options: history::HistoryOptions,
    ) -> Result<(), ClearHistoryError> {
        Self::pause_history(sampler, dir, recording_allowed, history_enabled, options)?;
        let result = history::clear(dir).and_then(|()| {
            alcor_core::watch::WatchRecorder::delete_saved(dir)
                .map_err(|_| io::Error::other("observation cleanup failed"))
        });
        Self::resume_history(
            sampler,
            dir,
            recording_allowed,
            history_enabled,
            options,
            false,
        );
        result.map_err(ClearHistoryError::Io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_returns_while_a_worker_still_holds_the_request() {
        let (tx, rx) = mpsc::channel();
        let (done, result) = mpsc::channel();
        std::thread::spawn(move || {
            Sampler { tx }.shutdown();
            let _ = done.send(());
        });
        let Control::Shutdown(reply) = rx.recv_timeout(Duration::from_secs(2)).unwrap() else {
            panic!("unexpected sampler control");
        };
        assert_eq!(
            result.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        );
        result.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(reply.send(()).is_err());
    }

    #[test]
    fn paused_action_refresh_survives_cached_rows_and_a_late_pre_action_reply() {
        let before = Instant::now();
        let requested = before + Duration::from_millis(250);
        let mut pending = Some(requested);
        // No result, a reused snapshot, and a newly delivered query that began
        // before the action all leave the paused view waiting for the new state.
        for observed in [
            None,
            Some(before),
            Some(before),
            Some(requested - Duration::from_millis(1)),
        ] {
            assert!(!publish_refresh(&mut pending, observed));
            assert_eq!(pending, Some(requested));
        }
        assert!(publish_refresh(&mut pending, Some(requested)));
        assert_eq!(pending, None);
        assert!(!publish_refresh(
            &mut pending,
            Some(requested + Duration::from_secs(5))
        ));
    }

    #[test]
    fn another_action_requires_an_observation_after_the_latest_request() {
        let first = Instant::now();
        let second = first + Duration::from_secs(1);
        let mut pending = Some(second);
        assert!(!publish_refresh(&mut pending, Some(first)));
        assert_eq!(pending, Some(second));
        assert!(publish_refresh(&mut pending, Some(second)));
        assert_eq!(pending, None);
    }

    #[test]
    fn standby_resume_starts_a_new_grid_and_respects_the_minimum_gap() {
        let now = Instant::now();
        let period = Duration::from_secs(30);
        let mut schedule = Schedule::new(now, period);
        let last = now + MIN_SAMPLE_GAP;
        schedule.taken(last, false, period);
        schedule.resume(last);
        assert_eq!(schedule.wait(last), MIN_SAMPLE_GAP);
        let wake = last + Duration::from_secs(7200);
        schedule.resume(wake);
        assert_eq!(schedule.wait(wake), Duration::ZERO);
        schedule.tick(wake, period);
        schedule.taken(wake, false, period);
        assert_eq!(schedule.wait(wake), period);
    }

    #[test]
    fn each_window_state_samples_at_its_own_cadence() {
        let s = Duration::from_secs;
        let ms = Duration::from_millis;
        let pick = |state, paused| cadence(state, paused, ms(500), s(10), s(30));
        assert_eq!(pick(WindowState::Shown, false), ms(500));
        assert_eq!(pick(WindowState::Minimized, false), s(10));
        assert_eq!(pick(WindowState::Hidden, false), s(30));
        // Paused: history and rules every 5 s, or the interval if longer.
        assert_eq!(pick(WindowState::Shown, true), s(5));
        assert_eq!(cadence(WindowState::Shown, true, s(10), s(5), s(5)), s(10));
        // Out of sight, the background cadences apply even while paused.
        assert_eq!(pick(WindowState::Minimized, true), s(10));
    }

    #[cfg(windows)]
    #[test]
    fn every_cadence_keeps_the_sensor_service_lease() {
        // The service keeps counter baselines (CPU power, effective clocks)
        // across requests up to this far apart; a longer cadence would lose
        // them in the tray or minimized and on the first frames back.
        let longest = crate::settings::BACKGROUND_INTERVALS
            .iter()
            .map(|ms| Duration::from_millis(*ms))
            .chain([PAUSED_INTERVAL, BACKGROUND_INTERVAL, DEFAULT_INTERVAL])
            .max()
            .unwrap();
        assert!(longest <= alcor_service::MAX_SENSOR_POLL);
    }

    #[test]
    fn coming_back_right_after_a_background_tick_moves_onto_the_shown_cadence() {
        let (s, ms) = (Duration::from_secs, Duration::from_millis);
        let t0 = Instant::now();
        let mut schedule = Schedule::new(t0, s(1));
        // Minimized: a tick at 1 s puts the next one 10 s later.
        schedule.tick(t0 + s(1), s(10));
        schedule.taken(t0 + s(1), false, s(10));
        assert_eq!(schedule.next_tick, t0 + s(11));
        // Restored 100 ms later: too soon for a sample of its own, but the
        // next one comes a shown interval after the last, not 10 s.
        assert!(!schedule.demand(t0 + s(1) + ms(100), s(1)));
        assert_eq!(schedule.next_tick, t0 + s(2));
        // Restored later: sampled at once, and on the shown grid from there.
        let mut schedule = Schedule::new(t0, s(1));
        schedule.tick(t0 + s(1), s(10));
        schedule.taken(t0 + s(1), false, s(10));
        assert!(schedule.demand(t0 + s(4), s(1)));
        schedule.taken(t0 + s(4), true, s(1));
        assert_eq!(schedule.next_tick, t0 + s(5));
    }

    #[test]
    fn a_refresh_too_soon_after_a_paused_sample_comes_once_the_gap_is_over() {
        let (s, ms) = (Duration::from_secs, Duration::from_millis);
        let t0 = Instant::now();
        // Paused: samples every 5 s, the last one at 5 s.
        let mut schedule = Schedule::new(t0, s(5));
        schedule.tick(t0 + s(5), s(5));
        schedule.taken(t0 + s(5), false, s(5));
        assert_eq!(schedule.next_tick, t0 + s(10));
        // An action asks for a refresh 100 ms later: too soon, so it is owed
        // and comes at the end of the gap rather than 5 s on.
        assert!(!schedule.demand(t0 + s(5) + ms(100), s(5)));
        schedule.owe();
        assert_eq!(schedule.next_tick, t0 + s(5) + MIN_SAMPLE_GAP);
        assert_eq!(schedule.wait(t0 + s(5) + ms(100)), MIN_SAMPLE_GAP - ms(100));
    }

    #[test]
    fn the_first_sample_back_takes_what_the_last_background_one_requested() {
        let s = Duration::from_secs;
        let t0 = Instant::now();
        let mut schedule = Schedule::new(t0, s(1));
        // In the tray at 10 s.
        schedule.tick(t0 + s(1), s(10));
        assert_eq!(schedule.taken(t0 + s(1), false, s(10)), s(10));
        // Shown 6 s later: the service results requested at that tick are
        // 6 s old, more than two shown intervals plus a client's 2 s timeout,
        // but within the background cadence they were requested at.
        assert!(schedule.demand(t0 + s(7), s(1)));
        assert_eq!(schedule.taken(t0 + s(7), true, s(1)), s(10));
        // From then on, the shown cadence alone.
        schedule.tick(t0 + s(8), s(1));
        assert_eq!(schedule.taken(t0 + s(8), false, s(1)), s(1));
        // A longer interval chosen meanwhile counts from the sample before.
        schedule.restart(s(5));
        assert_eq!(schedule.next_tick, t0 + s(13));
        assert_eq!(schedule.taken(t0 + s(13), false, s(5)), s(5));
    }

    #[test]
    fn startup_controls_keep_the_first_snapshot_on_the_minimum_gap() {
        let t0 = Instant::now();
        let (s, ms) = (Duration::from_secs, Duration::from_millis);
        for state in [
            WindowState::Shown,
            WindowState::Minimized,
            WindowState::Hidden,
        ] {
            let mut schedule = Schedule::new(t0, s(1));
            assert_eq!(schedule.wait(t0), MIN_SAMPLE_GAP);
            // Subscribe, saved interval, background intervals and pause may all
            // arrive before the first snapshot; none may defer it to 1–30 s.
            assert!(!schedule.demand(t0 + ms(10), s(1)));
            schedule.owe();
            schedule.restart(cadence(state, false, s(10), s(30), s(30)));
            schedule.restart(cadence(state, true, s(10), s(30), s(30)));
            assert_eq!(schedule.wait(t0 + ms(10)), MIN_SAMPLE_GAP - ms(10));
            assert!(!schedule.demand(t0 + MIN_SAMPLE_GAP - ms(1), s(30)));
            assert!(schedule.demand(t0 + MIN_SAMPLE_GAP, s(30)));
        }
    }

    #[test]
    fn the_first_snapshot_starts_the_selected_regular_cadence() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        for period in [MIN_SAMPLE_GAP, s(1), s(5), s(30)] {
            for forced in [false, true] {
                let mut schedule = Schedule::new(t0, s(1));
                schedule.restart(period);
                let first = t0 + MIN_SAMPLE_GAP;
                if !forced {
                    schedule.tick(first, period);
                }
                schedule.taken(first, forced, period);
                assert_eq!(schedule.next_tick, first + period);
                // Once a snapshot exists, normal interval changes and refresh
                // coalescing still count from that snapshot.
                schedule.restart(s(10));
                assert_eq!(schedule.next_tick, first + s(10));
                assert!(!schedule.demand(first, s(1)));
            }
        }
    }
}
