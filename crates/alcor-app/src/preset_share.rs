//! Single-preset JSON export & import for Desktop Monitor and Taskbar Monitor.
//!
//! Exports only portable visual/content fields and strips machine-specific screen
//! coordinates, anchors, display IDs, and taskbar offsets. Imports validate the
//! schema, require a user-supplied (or editable) custom preset name, append
//! without overwriting existing presets, and optionally activate the imported
//! preset immediately.

use alcor_core::monitors::{MAX_LOOKS, Reading, SavedLook, TaskbarLook, ValueFormat, look_name};
use serde::{Deserialize, Serialize};

use crate::settings::{
    DeskPreset, MinimalDeskPreset, MinimalLayoutForm, Settings, sanitize_desk_modules,
};

pub const PRESET_SCHEMA: &str = "alcor.preset";
pub const PRESET_VERSION: u32 = 1;

/// Which monitor a shared preset targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetTarget {
    Desktop,
    Taskbar,
}

/// Portable single-preset JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SharedPresetPayload {
    /// Desktop Monitor — Standard Mode (`标准模式`).
    DesktopStandard {
        preset: DeskPreset,
        #[serde(default)]
        format: ValueFormat,
    },
    /// Desktop Monitor — Minimal Grid or Minimal Strip (`极简网格` / `极简横条`).
    DesktopMinimal {
        preset: MinimalDeskPreset,
        #[serde(default)]
        format: ValueFormat,
    },
    /// Taskbar Monitor — Style + Metrics + Appearance (`任务栏监控`).
    Taskbar {
        metrics: Vec<String>,
        look: TaskbarLook,
    },
}

/// Top-level JSON envelope written to `.json` preset files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedPreset {
    pub schema: String,
    pub version: u32,
    pub name: String,
    #[serde(flatten)]
    pub payload: SharedPresetPayload,
}

/// Concise metadata shown in the import confirmation dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetSummary {
    pub target: PresetTarget,
    /// Localization key suffix under `components.editor.presetShare.kind.*`.
    pub kind_key: &'static str,
    pub default_name: String,
    pub item_count: usize,
}

impl SharedPreset {
    pub fn target(&self) -> PresetTarget {
        match &self.payload {
            SharedPresetPayload::DesktopStandard { .. }
            | SharedPresetPayload::DesktopMinimal { .. } => PresetTarget::Desktop,
            SharedPresetPayload::Taskbar { .. } => PresetTarget::Taskbar,
        }
    }

    pub fn summary(&self) -> PresetSummary {
        let (target, kind_key, item_count) = match &self.payload {
            SharedPresetPayload::DesktopStandard { preset, .. } => (
                PresetTarget::Desktop,
                "desktopStandard",
                preset.modules.len(),
            ),
            SharedPresetPayload::DesktopMinimal { preset, .. } => match preset.form {
                MinimalLayoutForm::Grid => {
                    (PresetTarget::Desktop, "desktopGrid", preset.modules.len())
                }
                MinimalLayoutForm::Strip => (
                    PresetTarget::Desktop,
                    "desktopStrip",
                    preset.strip_groups.len(),
                ),
            },
            SharedPresetPayload::Taskbar { metrics, .. } => {
                (PresetTarget::Taskbar, "taskbar", metrics.len())
            }
        };
        PresetSummary {
            target,
            kind_key,
            default_name: self.name.clone(),
            item_count,
        }
    }
}

/// Exports the currently active Desktop Monitor preset (Standard, Minimal Grid,
/// or Minimal Strip) as formatted JSON, stripping machine-specific IDs and positions.
pub fn export_desktop_preset_json(
    settings: &Settings,
    default_display_name: &str,
) -> Result<(String, String), String> {
    let mut working = settings.clone();
    working.ensure_desktop_presets();
    working.ensure_minimal_desktop_presets();
    let format = working.desktop_monitor.format;
    let (name, payload) = if working.alcor.desktop_minimal_mode {
        let active_id = working
            .alcor
            .active_minimal_preset_id(working.alcor.desktop_minimal_form)
            .to_owned();
        let active_name = working
            .alcor
            .desktop_minimal_presets
            .iter()
            .find(|p| p.id == active_id)
            .map(|p| p.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| default_display_name.to_string());
        let mut preset = working.capture_live_minimal_preset(String::new(), active_name.clone());
        sanitize_desk_modules(&mut preset.modules);
        (
            active_name,
            SharedPresetPayload::DesktopMinimal { preset, format },
        )
    } else {
        let active_id = working.alcor.desktop_active_preset_id.clone();
        let active_name = working
            .alcor
            .desktop_presets
            .iter()
            .find(|p| p.id == active_id)
            .map(|p| p.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| default_display_name.to_string());
        let mut preset = working.capture_live_desk_preset(String::new(), active_name.clone());
        sanitize_desk_modules(&mut preset.modules);
        (
            active_name,
            SharedPresetPayload::DesktopStandard { preset, format },
        )
    };
    let doc = SharedPreset {
        schema: PRESET_SCHEMA.into(),
        version: PRESET_VERSION,
        name: name.clone(),
        payload,
    };
    let json = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    Ok((name, json))
}

/// Exports the current Taskbar Monitor preset (style, readings, appearance & format)
/// as formatted JSON, stripping display binding, placement, and horizontal offset.
pub fn export_taskbar_preset_json(
    settings: &Settings,
    default_display_name: &str,
) -> Result<(String, String), String> {
    let bar = &settings.taskbar_monitor;
    let look = TaskbarLook::from(bar).seen();
    let active_name = bar
        .looks
        .iter()
        .find(|saved| saved.look.clone().seen() == look)
        .map(|saved| saved.name.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| default_display_name.to_string());
    let doc = SharedPreset {
        schema: PRESET_SCHEMA.into(),
        version: PRESET_VERSION,
        name: active_name.clone(),
        payload: SharedPresetPayload::Taskbar {
            metrics: bar.metrics.iter().map(Reading::text).collect(),
            look,
        },
    };
    let json = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    Ok((active_name, json))
}

/// Parses and validates a `.json` preset file (including legacy standalone `DeskPreset` exports).
pub fn parse_preset_json(raw: &str) -> Result<SharedPreset, String> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("empty".into());
    }
    let mut parsed: SharedPreset = match serde_json::from_str::<SharedPreset>(trimmed) {
        Ok(p) => p,
        Err(_) => {
            // Backwards compatibility: accept legacy standalone DeskPreset JSON files.
            let legacy: DeskPreset =
                serde_json::from_str(trimmed).map_err(|_| "invalid".to_string())?;
            if legacy.modules.is_empty() && legacy.id.is_empty() && legacy.name.is_empty() {
                return Err("invalid".into());
            }
            SharedPreset {
                schema: PRESET_SCHEMA.into(),
                version: PRESET_VERSION,
                name: legacy.name.clone(),
                payload: SharedPresetPayload::DesktopStandard {
                    preset: legacy,
                    format: ValueFormat::default(),
                },
            }
        }
    };
    if parsed.schema != PRESET_SCHEMA {
        return Err("schema".into());
    }
    if parsed.version == 0 || parsed.version > PRESET_VERSION {
        return Err("version".into());
    }
    parsed.name = parsed.name.trim().chars().take(48).collect();
    match &mut parsed.payload {
        SharedPresetPayload::DesktopStandard { preset, .. } => {
            preset.id.clear();
            sanitize_desk_modules(&mut preset.modules);
        }
        SharedPresetPayload::DesktopMinimal { preset, .. } => {
            preset.id.clear();
            sanitize_desk_modules(&mut preset.modules);
        }
        SharedPresetPayload::Taskbar { metrics, .. } => {
            metrics.retain(|m| Reading::parse(m).is_some());
        }
    }
    Ok(parsed)
}

/// Suggests a non-conflicting initial name for `preset` inside `settings`.
pub fn suggest_import_name(
    settings: &Settings,
    preset: &SharedPreset,
    default_display_name: &str,
) -> String {
    let base: String = if preset.name.trim().is_empty() {
        default_display_name.to_string()
    } else {
        preset.name.trim().chars().take(40).collect()
    };
    let is_taken = |candidate: &str| match &preset.payload {
        SharedPresetPayload::DesktopStandard { .. } => {
            settings.desk_preset_name_exists(candidate, default_display_name, None)
        }
        SharedPresetPayload::DesktopMinimal { preset: mp, .. } => {
            settings.minimal_preset_name_exists(candidate, default_display_name, mp.form, None)
        }
        SharedPresetPayload::Taskbar { .. } => settings
            .taskbar_monitor
            .looks
            .iter()
            .any(|saved| saved.name.trim().eq_ignore_ascii_case(candidate.trim())),
    };
    if !is_taken(&base) {
        return base;
    }
    for idx in 2usize..=99 {
        let candidate: String = format!("{base} ({idx})").chars().take(48).collect();
        if !is_taken(&candidate) {
            return candidate;
        }
    }
    base
}

/// Imports a validated `SharedPreset` under `custom_name` without overwriting any
/// existing presets. Returns the saved preset name on success, or `"empty"` /
/// `"duplicate"` / `"limit"` on validation error.
pub fn apply_imported_preset(
    settings: &mut Settings,
    preset: &SharedPreset,
    custom_name: &str,
    apply_now: bool,
    default_display_name: &str,
) -> Result<String, &'static str> {
    let trimmed: String = custom_name.trim().chars().take(48).collect();
    if trimmed.is_empty() {
        return Err("empty");
    }
    match &preset.payload {
        SharedPresetPayload::DesktopStandard {
            preset: src,
            format,
        } => {
            settings.ensure_desktop_presets();
            if settings.desk_preset_name_exists(&trimmed, default_display_name, None) {
                return Err("duplicate");
            }
            let mut imported = src.clone();
            imported.id = unique_id(
                "preset",
                settings.alcor.desktop_presets.iter().map(|p| p.id.as_str()),
            );
            imported.name = trimmed.clone();
            sanitize_desk_modules(&mut imported.modules);
            let new_id = imported.id.clone();
            settings.alcor.desktop_presets.push(imported);
            if apply_now {
                settings.alcor.desktop_minimal_mode = false;
                settings.apply_desktop_preset(&new_id);
                settings.desktop_monitor.format = *format;
            }
            Ok(trimmed)
        }
        SharedPresetPayload::DesktopMinimal {
            preset: src,
            format,
        } => {
            settings.ensure_minimal_desktop_presets();
            if settings.minimal_preset_name_exists(&trimmed, default_display_name, src.form, None) {
                return Err("duplicate");
            }
            let mut imported = src.clone();
            imported.id = unique_id(
                "min-preset",
                settings
                    .alcor
                    .desktop_minimal_presets
                    .iter()
                    .map(|p| p.id.as_str()),
            );
            imported.name = trimmed.clone();
            sanitize_desk_modules(&mut imported.modules);
            let new_id = imported.id.clone();
            settings.alcor.desktop_minimal_presets.push(imported);
            if apply_now {
                settings.alcor.desktop_minimal_mode = true;
                settings.apply_minimal_desktop_preset(&new_id);
                settings.desktop_monitor.format = *format;
            }
            Ok(trimmed)
        }
        SharedPresetPayload::Taskbar { metrics, look } => {
            let clean_name = look_name(&trimmed);
            if clean_name.is_empty() {
                return Err("empty");
            }
            if settings
                .taskbar_monitor
                .looks
                .iter()
                .any(|saved| saved.name.trim().eq_ignore_ascii_case(&clean_name))
            {
                return Err("duplicate");
            }
            if settings.taskbar_monitor.looks.len() >= MAX_LOOKS {
                return Err("limit");
            }
            let saved_look = look.clone().seen();
            settings.taskbar_monitor.looks.push(SavedLook {
                name: clean_name.clone(),
                look: saved_look.clone(),
            });
            if apply_now {
                // Preserve local placement, display binding, offset, and enabled flag.
                saved_look.put(&mut settings.taskbar_monitor);
                let parsed_metrics: Vec<Reading> =
                    metrics.iter().filter_map(|m| Reading::parse(m)).collect();
                if !parsed_metrics.is_empty() {
                    settings.taskbar_monitor.metrics = parsed_metrics;
                }
            }
            Ok(clean_name)
        }
    }
}

fn unique_id<'a>(prefix: &str, existing: impl Iterator<Item = &'a str>) -> String {
    let taken: std::collections::HashSet<&str> = existing.collect();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    for suffix in 0u32..1000 {
        let candidate = if suffix == 0 {
            format!("{prefix}-{now_ms}")
        } else {
            format!("{prefix}-{now_ms}-{suffix}")
        };
        if !taken.contains(candidate.as_str()) {
            return candidate;
        }
    }
    format!("{prefix}-{}", taken.len() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alcor_core::monitors::{Metric, TaskbarPlace, TaskbarSize, TaskbarStyle};

    #[test]
    fn desktop_standard_and_minimal_round_trip_with_custom_name() {
        let mut settings = Settings::default();
        settings.alcor.desktop_minimal_mode = false;
        let (_name, json) = export_desktop_preset_json(&settings, "Default").unwrap();
        let parsed = parse_preset_json(&json).unwrap();
        assert_eq!(parsed.target(), PresetTarget::Desktop);
        assert_eq!(parsed.summary().kind_key, "desktopStandard");

        // Reject empty and duplicate names, accept custom name without overwriting.
        assert_eq!(
            apply_imported_preset(&mut settings, &parsed, "   ", true, "Default"),
            Err("empty")
        );
        let saved =
            apply_imported_preset(&mut settings, &parsed, "Gaming HUD", true, "Default").unwrap();
        assert_eq!(saved, "Gaming HUD");
        assert_eq!(settings.alcor.desktop_presets.len(), 2);
        assert_eq!(
            apply_imported_preset(&mut settings, &parsed, "gaming hud", false, "Default"),
            Err("duplicate")
        );

        // Minimal Strip round-trip preserves form and does not leak screen coordinates.
        settings.alcor.desktop_minimal_mode = true;
        settings.alcor.desktop_minimal_form = MinimalLayoutForm::Strip;
        settings.alcor.desktop_minimal_strip_position = Some([420, 12]);
        let (_mname, mjson) = export_desktop_preset_json(&settings, "Default").unwrap();
        assert!(!mjson.contains("420"));
        let mparsed = parse_preset_json(&mjson).unwrap();
        assert_eq!(mparsed.summary().kind_key, "desktopStrip");
        let mut host = Settings::default();
        host.alcor.desktop_minimal_strip_position = Some([999, 88]);
        apply_imported_preset(&mut host, &mparsed, "Clean Strip", true, "Default").unwrap();
        assert!(host.alcor.desktop_minimal_mode);
        assert_eq!(host.alcor.desktop_minimal_form, MinimalLayoutForm::Strip);
        assert_eq!(host.alcor.desktop_minimal_strip_position, Some([999, 88]));
    }

    #[test]
    fn taskbar_preset_round_trip_preserves_local_placement_and_offset() {
        let mut source = Settings::default();
        source.taskbar_monitor.style = TaskbarStyle::Curves;
        source.taskbar_monitor.size = TaskbarSize::Small;
        source.taskbar_monitor.place = Some(TaskbarPlace::Start);
        source.taskbar_monitor.metrics = vec![
            Reading::from(Metric::Cpu),
            Reading::from(Metric::Gpu),
            Reading::from(Metric::Memory),
        ];
        let (_name, json) = export_taskbar_preset_json(&source, "Current").unwrap();

        let parsed = parse_preset_json(&json).unwrap();
        assert_eq!(parsed.target(), PresetTarget::Taskbar);
        assert_eq!(parsed.summary().item_count, 3);

        let mut target = Settings::default();
        target.taskbar_monitor.enabled = true;
        target.taskbar_monitor.place = Some(TaskbarPlace::Tray);
        let name =
            apply_imported_preset(&mut target, &parsed, "Compact Bar", true, "Current").unwrap();
        assert_eq!(name, "Compact Bar");
        assert_eq!(target.taskbar_monitor.style, TaskbarStyle::Curves);
        assert_eq!(target.taskbar_monitor.size, TaskbarSize::Small);
        assert_eq!(
            target
                .taskbar_monitor
                .metrics
                .iter()
                .map(Reading::text)
                .collect::<Vec<_>>(),
            vec!["cpu".to_string(), "gpu".to_string(), "memory".to_string()]
        );
        // Host-local placement & enabled flag remain untouched.
        assert!(target.taskbar_monitor.enabled);
        assert_eq!(target.taskbar_monitor.place, Some(TaskbarPlace::Tray));
        assert!(
            target
                .taskbar_monitor
                .looks
                .iter()
                .any(|l| l.name == "Compact Bar")
        );
    }

    #[test]
    fn invalid_or_foreign_json_is_rejected() {
        assert!(parse_preset_json("").is_err());
        assert!(parse_preset_json("{bad json").is_err());
        assert!(parse_preset_json(r#"{"schema":"other","version":1,"name":"x","kind":"taskbar","metrics":[],"look":{}}"#).is_err());
    }
}
