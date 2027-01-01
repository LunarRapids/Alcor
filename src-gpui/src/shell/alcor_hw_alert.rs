//! Proactive hardware overheat & high-RAM popup alert engine with independent thresholds.
//!
//! Power & UX discipline:
//! - Default OFF; when all 3 toggles are disabled, `evaluate()` returns immediately with zero work.
//! - Sustained windows prevent transient spikes from spamming:
//!   - CPU temperature >= `cfg.cpu_temp_c` for >= 10 s
//!   - GPU temperature >= `cfg.gpu_temp_c` for >= 10 s
//!   - RAM usage % >= `cfg.ram_pct` for >= 15 s
//! - Per-metric 5-minute cooldown; uses the unified `alcor_popups` status toast with its own
//!   position, duration, and `suppress_in_fullscreen` setting.

use std::time::{Duration, Instant};

use alcor_app::settings::AlcorHardwareAlertSettings;
use alcor_core::Snapshot;
use alcor_core::monitors::Thresholds;

const CPU_SUSTAIN: Duration = Duration::from_secs(10);
const GPU_SUSTAIN: Duration = Duration::from_secs(10);
const RAM_SUSTAIN: Duration = Duration::from_secs(15);
const COOLDOWN: Duration = Duration::from_secs(300);

const SUSTAIN_GAP_RESET: Duration = Duration::from_secs(60);
const HYSTERESIS_MARGIN: f32 = 2.0;

#[derive(Default)]
struct MetricWatch {
    above_since: Option<Instant>,
    last_seen: Option<Instant>,
    last_fired: Option<Instant>,
}

impl MetricWatch {
    fn check(&mut self, value: f32, threshold: f32, sustain: Duration, now: Instant) -> bool {
        let exceeded = if self.above_since.is_some() {
            value >= (threshold - HYSTERESIS_MARGIN).max(0.0)
        } else {
            value >= threshold
        };
        if !exceeded {
            self.above_since = None;
            self.last_seen = None;
            return false;
        }
        if self
            .last_fired
            .is_some_and(|fired| now.saturating_duration_since(fired) < COOLDOWN)
        {
            self.above_since = None;
            self.last_seen = None;
            return false;
        }
        if self
            .last_seen
            .is_some_and(|prev| now.saturating_duration_since(prev) > SUSTAIN_GAP_RESET)
        {
            self.above_since = None;
        }
        self.last_seen = Some(now);
        let start = *self.above_since.get_or_insert(now);
        if now.saturating_duration_since(start) < sustain {
            return false;
        }
        self.last_fired = Some(now);
        self.above_since = None;
        self.last_seen = None;
        true
    }

    fn reset(&mut self) {
        self.above_since = None;
        self.last_seen = None;
    }
}

#[derive(Default)]
pub(crate) struct HardwareAlertTracker {
    cpu: MetricWatch,
    gpu: MetricWatch,
    ram: MetricWatch,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum HardwareAlertTrigger {
    CpuTemp {
        current: f32,
        threshold: f32,
    },
    GpuTemp {
        current: f32,
        threshold: f32,
    },
    RamUsage {
        current_pct: f32,
        threshold_pct: f32,
    },
}

impl HardwareAlertTracker {
    pub(crate) fn reset_all(&mut self) {
        self.cpu.reset();
        self.gpu.reset();
        self.ram.reset();
    }

    pub(crate) fn evaluate(
        &mut self,
        snapshot: &Snapshot,
        cfg: &AlcorHardwareAlertSettings,
        _thresholds: &Thresholds,
        now: Instant,
    ) -> Vec<HardwareAlertTrigger> {
        if !cfg.cpu_temp_enabled && !cfg.gpu_temp_enabled && !cfg.ram_enabled {
            self.cpu.reset();
            self.gpu.reset();
            self.ram.reset();
            return Vec::new();
        }

        let mut fired = Vec::new();

        if cfg.cpu_temp_enabled {
            let crit = f32::from(cfg.cpu_temp_c.clamp(50, 120));
            let temp = snapshot
                .hardware
                .cpu_sensors
                .as_ref()
                .and_then(|s| s.history_celsius().or(s.control_celsius))
                .filter(|t| t.is_finite() && *t > 0.0);
            if let Some(t) = temp {
                if self.cpu.check(t, crit, CPU_SUSTAIN, now) {
                    fired.push(HardwareAlertTrigger::CpuTemp {
                        current: t,
                        threshold: crit,
                    });
                }
            } else {
                self.cpu.reset();
            }
        } else {
            self.cpu.reset();
        }

        if cfg.gpu_temp_enabled {
            let crit = f32::from(cfg.gpu_temp_c.clamp(50, 120));
            let hottest_gpu = snapshot
                .hardware
                .gpus
                .iter()
                .filter_map(|g| g.temperature)
                .filter(|t| t.is_finite() && *t > 0.0)
                .reduce(f32::max);
            if let Some(t) = hottest_gpu {
                if self.gpu.check(t, crit, GPU_SUSTAIN, now) {
                    fired.push(HardwareAlertTrigger::GpuTemp {
                        current: t,
                        threshold: crit,
                    });
                }
            } else {
                self.gpu.reset();
            }
        } else {
            self.gpu.reset();
        }

        if cfg.ram_enabled {
            let crit = f32::from(cfg.ram_pct.clamp(50, 99));
            let total = snapshot.system.mem_total as f64;
            let used = snapshot.system.mem_used as f64;
            if total > 0.0 {
                let pct = ((used / total) * 100.0).clamp(0.0, 100.0) as f32;
                if self.ram.check(pct, crit, RAM_SUSTAIN, now) {
                    fired.push(HardwareAlertTrigger::RamUsage {
                        current_pct: pct,
                        threshold_pct: crit,
                    });
                }
            } else {
                self.ram.reset();
            }
        } else {
            self.ram.reset();
        }

        fired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_watch_requires_sustained_duration_and_enforces_cooldown() {
        let mut w = MetricWatch::default();
        let t0 = Instant::now();
        assert!(!w.check(92.0, 90.0, Duration::from_secs(10), t0));
        // Hysteresis: brief 1 C dip (89 C >= 90 - 2) does not reset sustain timer.
        assert!(!w.check(
            89.0,
            90.0,
            Duration::from_secs(10),
            t0 + Duration::from_secs(5)
        ));
        assert!(!w.check(
            91.0,
            90.0,
            Duration::from_secs(10),
            t0 + Duration::from_secs(9)
        ));
        assert!(w.check(
            91.0,
            90.0,
            Duration::from_secs(10),
            t0 + Duration::from_secs(10)
        ));
        // Immediately within 5 min cooldown: suppressed
        assert!(!w.check(
            95.0,
            90.0,
            Duration::from_secs(10),
            t0 + Duration::from_secs(25)
        ));
        // After cooldown + sustain: fires again
        assert!(!w.check(
            95.0,
            90.0,
            Duration::from_secs(10),
            t0 + Duration::from_secs(315)
        ));
        assert!(w.check(
            95.0,
            90.0,
            Duration::from_secs(10),
            t0 + Duration::from_secs(325)
        ));
    }
}
