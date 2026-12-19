//! Rules that give programs a priority or efficiency mode as they start: the
//! engine checks every new process instance against the rules once, and every
//! running one again whenever the rules change.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

#[cfg(windows)]
use crate::actions;
use crate::actions::{ActionError, Priority};
use crate::identity::ProcessBirthMs;
#[cfg(windows)]
use crate::process::ProcessRow;

/// CPU core affinity target applied by a [`ProcessRule`].
/// Semantic presets (`Performance`, `Efficiency`, `LowPower`, etc.) resolve
/// dynamically against the host CPU's topology so migrated rules stay valid
/// across different machines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "mode")]
pub enum CpuAffinityRule {
    /// Performance cores only (P-Core).
    Performance,
    /// Efficiency cores only (E-Core, excluding LP-E).
    Efficiency,
    /// Low-power efficiency cores only (LP-E Core).
    LowPower,
    /// Performance + Efficiency cores (exclude LP-E cores lacking L3 cache).
    NoLowPower,
    /// Efficiency + Low-power cores (exclude P-Cores).
    NoPerformance,
    /// Explicit logical processor bitmask (group 0, up to 64 logical cores).
    Custom { mask: u64 },
}

/// Cached processor-group-0 logical bitmasks for each core class on this host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuAffinityTopology {
    pub logical_count: u32,
    pub all_mask: u64,
    pub p_mask: u64,
    pub e_mask: u64,
    pub lpe_mask: u64,
    pub p_threads: u32,
    pub e_threads: u32,
    pub lpe_threads: u32,
}

impl CpuAffinityTopology {
    pub fn from_cpu_info(info: &crate::hardware::CpuInfo) -> Self {
        let mut topo = Self::default();
        for t in &info.threads {
            if t.group != 0 || t.processor >= 64 {
                continue;
            }
            let bit = 1u64 << u32::from(t.processor);
            topo.all_mask |= bit;
            topo.logical_count += 1;
            if t.low_power {
                topo.lpe_mask |= bit;
                topo.lpe_threads += 1;
            } else if t.efficient {
                topo.e_mask |= bit;
                topo.e_threads += 1;
            } else {
                topo.p_mask |= bit;
                topo.p_threads += 1;
            }
        }
        topo
    }

    pub fn is_hybrid(&self) -> bool {
        self.p_mask != 0 && (self.e_mask != 0 || self.lpe_mask != 0)
    }

    pub fn has_lpe(&self) -> bool {
        self.lpe_mask != 0
    }

    pub fn resolve(&self, rule: CpuAffinityRule) -> Option<u64> {
        let mask = match rule {
            CpuAffinityRule::Performance => self.p_mask,
            CpuAffinityRule::Efficiency => self.e_mask,
            CpuAffinityRule::LowPower => self.lpe_mask,
            CpuAffinityRule::NoLowPower => self.p_mask | self.e_mask,
            CpuAffinityRule::NoPerformance => self.e_mask | self.lpe_mask,
            CpuAffinityRule::Custom { mask } => mask & self.all_mask,
        };
        (mask != 0).then_some(mask)
    }
}

/// Returns the cached host CPU affinity topology (computed once, zero ongoing cost).
#[cfg(windows)]
pub fn host_affinity_topology() -> CpuAffinityTopology {
    static TOPO: std::sync::OnceLock<CpuAffinityTopology> = std::sync::OnceLock::new();
    *TOPO.get_or_init(|| CpuAffinityTopology::from_cpu_info(&crate::hardware::cpu_info()))
}

#[cfg(not(windows))]
pub fn host_affinity_topology() -> CpuAffinityTopology {
    CpuAffinityTopology::default()
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessRule {
    pub id: String,
    /// Executable file name, matched case-insensitively (`chrome.exe`).
    pub name: String,
    pub enabled: bool,
    pub priority: Option<Priority>,
    /// `Some(true)` turns efficiency mode on, `Some(false)` off.
    pub efficiency: Option<bool>,
    /// Optional CPU core affinity preset or custom logical core bitmask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affinity: Option<CpuAffinityRule>,
    /// When false (default), affinity rules only apply to newly launched processes
    /// so heavy live apps or games are never abruptly moved mid-frame.
    #[serde(default, skip_serializing_if = "is_false")]
    pub affinity_apply_running: bool,
}

/// What a rule has done since Alcor started (or since it was last edited).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleStats {
    pub applied: u32,
    /// Processes it could not change without administrator rights.
    pub denied: u32,
    /// Transport or other unexpected errors; never silently replayed.
    pub failed: u32,
}

#[derive(Default)]
pub struct RuleEngine {
    rules: Vec<ProcessRule>,
    /// Active rule (index into `rules`) by lowercase executable name.
    by_name: HashMap<String, usize>,
    /// Process instances already checked.
    seen: HashSet<(u32, ProcessBirthMs)>,
    scratch_seen: HashSet<(u32, ProcessBirthMs)>,
    stats: HashMap<String, RuleStats>,
    /// Check every process on the next call, not just new ones.
    recheck: bool,
    /// Lowercase executable names whose affinity rule was removed or disabled;
    /// already-running instances are restored to full system affinity once.
    restore_affinity: HashSet<String>,
}

impl RuleEngine {
    pub fn set_rules(&mut self, rules: Vec<ProcessRule>) {
        let old: HashMap<&str, &ProcessRule> =
            self.rules.iter().map(|r| (r.id.as_str(), r)).collect();
        // Queue safe full-core restoration whenever an active affinity rule is cleared or disabled.
        for prev in &self.rules {
            if prev.enabled && prev.affinity.is_some() {
                let prev_name = prev.name.trim().to_lowercase();
                let still_has_affinity = rules.iter().any(|r| {
                    r.enabled
                        && r.affinity.is_some()
                        && r.name.trim().to_lowercase() == prev_name
                });
                if !still_has_affinity && !prev_name.is_empty() {
                    self.restore_affinity.insert(prev_name);
                }
            }
        }
        self.by_name.clear();
        for (i, r) in rules.iter().enumerate() {
            if r.enabled
                && (r.priority.is_some() || r.efficiency.is_some() || r.affinity.is_some())
            {
                let key = r.name.trim().to_lowercase();
                if r.affinity.is_some() {
                    self.restore_affinity.remove(&key);
                }
                // The first rule for a name wins.
                self.by_name.entry(key).or_insert(i);
            }
        }
        // An edited rule starts counting again.
        self.stats.retain(|id, _| {
            rules.iter().any(|r| {
                &r.id == id
                    && old.get(id.as_str()).is_some_and(|o| {
                        o.name == r.name
                            && o.enabled == r.enabled
                            && o.priority == r.priority
                            && o.efficiency == r.efficiency
                            && o.affinity == r.affinity
                            && o.affinity_apply_running == r.affinity_apply_running
                    })
            })
        });
        self.rules = rules;
        self.recheck = true;
    }

    /// Applies the rules to processes that started since the last call (to all
    /// of them right after the rules changed).
    #[cfg(windows)]
    pub fn apply(&mut self, processes: &[ProcessRow]) {
        self.apply_with(
            processes
                .iter()
                .map(|p| (p.pid, p.create_time, p.name.as_ref())),
            apply_rule,
        );
    }

    /// The host can execute matched rules outside the sampling thread and
    /// route them through a privileged service without changing matching.
    pub fn apply_with<'a>(
        &mut self,
        processes: impl IntoIterator<Item = (u32, ProcessBirthMs, &'a str)>,
        mut execute: impl FnMut(&ProcessRule, u32, ProcessBirthMs) -> Result<(), ActionError>,
    ) {
        if self.by_name.is_empty() && self.restore_affinity.is_empty() {
            // Nothing to do; adding a rule rechecks everything anyway.
            self.seen.clear();
            if self.seen.capacity() > 64 {
                self.seen.shrink_to_fit();
            }
            self.scratch_seen.clear();
            if self.scratch_seen.capacity() > 64 {
                self.scratch_seen.shrink_to_fit();
            }
            self.recheck = false;
            return;
        }
        let processes = processes.into_iter();
        self.scratch_seen.clear();
        self.scratch_seen.reserve(processes.size_hint().0);
        let mut name = String::new();
        for (pid, created, process_name) in processes {
            let key = (pid, created);
            self.scratch_seen.insert(key);
            let was_seen = self.seen.contains(&key);
            name.clear();
            if process_name.is_ascii() {
                name.push_str(process_name);
                name.make_ascii_lowercase();
            } else {
                // Match the full-string mapping used for stored rules, including
                // context-sensitive letters such as Greek final sigma.
                name = process_name.to_lowercase();
            }
            #[cfg(windows)]
            if !self.restore_affinity.is_empty() && self.restore_affinity.contains(&name) {
                let _ = actions::restore_default_affinity(pid, created);
            }
            if !self.recheck && was_seen {
                continue;
            }
            let Some(&i) = self.by_name.get(&name) else {
                continue;
            };
            let rule = &self.rules[i];
            let effective;
            let to_apply = if was_seen && rule.affinity.is_some() && !rule.affinity_apply_running {
                effective = ProcessRule {
                    affinity: None,
                    ..rule.clone()
                };
                if effective.priority.is_none() && effective.efficiency.is_none() {
                    continue;
                }
                &effective
            } else {
                rule
            };
            let result = execute(to_apply, pid, created);
            let stats = self.stats.entry(rule.id.clone()).or_default();
            match result {
                Ok(()) => stats.applied += 1,
                Err(ActionError::AccessDenied) => stats.denied += 1,
                Err(ActionError::NotFound) => {}
                Err(_) => stats.failed += 1,
            }
        }
        self.restore_affinity.clear();
        std::mem::swap(&mut self.seen, &mut self.scratch_seen);
        self.scratch_seen.clear();
        let reserve = self.seen.len() + 32;
        if self.seen.capacity() > reserve * 2 {
            self.seen.shrink_to(reserve);
        }
        if self.scratch_seen.capacity() > reserve * 2 {
            self.scratch_seen.shrink_to(reserve);
        }
        self.recheck = false;
    }

    pub fn stats(&self) -> HashMap<String, RuleStats> {
        self.stats.clone()
    }

    /// A different executor (service started/stopped/restarted) starts a fresh
    /// accounting period and retries processes denied under the old rights.
    pub fn reset_executor(&mut self) {
        self.stats.clear();
        self.recheck = true;
    }
}

#[cfg(windows)]
pub fn apply_affinity(
    affinity: CpuAffinityRule,
    pid: u32,
    create_time: ProcessBirthMs,
) -> Result<(), ActionError> {
    let topo = host_affinity_topology();
    let Some(mask) = topo.resolve(affinity) else {
        return Ok(());
    };
    actions::set_affinity(pid, create_time, mask)
}

#[cfg(windows)]
pub fn apply_rule(
    rule: &ProcessRule,
    pid: u32,
    create_time: ProcessBirthMs,
) -> Result<(), ActionError> {
    // Efficiency mode first: turning it on also lowers the priority, which an
    // explicit priority in the same rule then overrides.
    if let Some(on) = rule.efficiency {
        actions::set_efficiency_mode(pid, create_time, on)?;
    }
    if let Some(priority) = rule.priority {
        actions::set_priority(pid, create_time, priority)?;
    }
    if let Some(affinity) = rule.affinity {
        apply_affinity(affinity, pid, create_time)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ProcessRule, RuleEngine};
    use crate::ProcessBirthMs;

    #[test]
    fn unicode_case_variants_match_stored_rules_once_per_process() {
        for (saved, running) in [
            ("EDITOR.EXE", "editor.exe"),
            ("РЕДАКТОР.EXE", "Редактор.exe"),
            ("ÉDITEUR.EXE", "éditeur.exe"),
            ("ΟΣ-1.EXE", "ος-1.exe"),
        ] {
            let mut engine = RuleEngine::default();
            engine.set_rules(vec![ProcessRule {
                id: "rule".into(),
                name: saved.into(),
                enabled: true,
                priority: None,
                efficiency: Some(true),
                affinity: None,
                affinity_apply_running: false,
            }]);
            let mut applied = Vec::new();
            for _ in 0..2 {
                engine.apply_with(
                    [
                        (1, ProcessBirthMs::from_raw(1), saved),
                        (2, ProcessBirthMs::from_raw(2), running),
                        (3, ProcessBirthMs::from_raw(3), "unrelated.exe"),
                    ],
                    |_, pid, _| {
                        applied.push(pid);
                        Ok(())
                    },
                );
            }
            assert_eq!(applied, [1, 2], "{saved} / {running}");
            assert_eq!(engine.stats()["rule"].applied, 2);
        }
    }

    #[test]
    fn hybrid_cpu_affinity_topology_resolves_p_e_lpe_and_custom_masks() {
        use super::{CpuAffinityRule, CpuAffinityTopology};
        use crate::hardware::{CpuInfo, CpuThread};

        // Simulated Core Ultra topology: 2 P-threads (0,1), 2 E-threads (2,3), 2 LP-E threads (4,5)
        let mut info = CpuInfo::default();
        info.threads = vec![
            CpuThread { group: 0, processor: 0, core: 0, efficient: false, low_power: false, ..Default::default() },
            CpuThread { group: 0, processor: 1, core: 0, efficient: false, low_power: false, ..Default::default() },
            CpuThread { group: 0, processor: 2, core: 1, efficient: true,  low_power: false, ..Default::default() },
            CpuThread { group: 0, processor: 3, core: 2, efficient: true,  low_power: false, ..Default::default() },
            CpuThread { group: 0, processor: 4, core: 3, efficient: true,  low_power: true,  ..Default::default() },
            CpuThread { group: 0, processor: 5, core: 4, efficient: true,  low_power: true,  ..Default::default() },
        ];
        let topo = CpuAffinityTopology::from_cpu_info(&info);
        assert!(topo.is_hybrid());
        assert!(topo.has_lpe());
        assert_eq!(topo.resolve(CpuAffinityRule::Performance), Some(0b00_0011));
        assert_eq!(topo.resolve(CpuAffinityRule::Efficiency), Some(0b00_1100));
        assert_eq!(topo.resolve(CpuAffinityRule::LowPower), Some(0b11_0000));
        assert_eq!(topo.resolve(CpuAffinityRule::NoLowPower), Some(0b00_1111));
        assert_eq!(topo.resolve(CpuAffinityRule::NoPerformance), Some(0b11_1100));
        // Custom mask intersected with actual host cores (bits 6..7 dropped safely)
        assert_eq!(topo.resolve(CpuAffinityRule::Custom { mask: 0b1100_0101 }), Some(0b00_0101));
        assert_eq!(topo.resolve(CpuAffinityRule::Custom { mask: 0b1100_0000 }), None);
    }

    #[test]
    fn affinity_rule_protects_running_processes_unless_opt_in() {
        use super::CpuAffinityRule;
        let mut engine = RuleEngine::default();
        // First observe running process before any affinity rule exists
        engine.set_rules(vec![ProcessRule {
            id: "r1".into(),
            name: "game.exe".into(),
            enabled: true,
            priority: None,
            efficiency: Some(false),
            affinity: None,
            affinity_apply_running: false,
        }]);
        engine.apply_with([(10, ProcessBirthMs::from_raw(1), "game.exe")], |_, _, _| Ok(()));

        // Edit rule to add P-Core affinity with default affinity_apply_running = false:
        // existing PID 10 must NOT receive affinity, newly launched PID 20 MUST receive it!
        engine.set_rules(vec![ProcessRule {
            id: "r1".into(),
            name: "game.exe".into(),
            enabled: true,
            priority: None,
            efficiency: None,
            affinity: Some(CpuAffinityRule::Performance),
            affinity_apply_running: false,
        }]);
        let mut seen_affinity = Vec::new();
        engine.apply_with(
            [
                (10, ProcessBirthMs::from_raw(1), "game.exe"),
                (20, ProcessBirthMs::from_raw(2), "game.exe"),
            ],
            |rule, pid, _| {
                seen_affinity.push((pid, rule.affinity));
                Ok(())
            },
        );
        assert_eq!(seen_affinity, vec![(20, Some(CpuAffinityRule::Performance))]);

        // Turning affinity_apply_running = true applies to already-running PID 10 too.
        engine.set_rules(vec![ProcessRule {
            id: "r1".into(),
            name: "game.exe".into(),
            enabled: true,
            priority: None,
            efficiency: None,
            affinity: Some(CpuAffinityRule::Performance),
            affinity_apply_running: true,
        }]);
        seen_affinity.clear();
        engine.apply_with(
            [(10, ProcessBirthMs::from_raw(1), "game.exe")],
            |rule, pid, _| {
                seen_affinity.push((pid, rule.affinity));
                Ok(())
            },
        );
        assert_eq!(seen_affinity, vec![(10, Some(CpuAffinityRule::Performance))]);
    }
}
