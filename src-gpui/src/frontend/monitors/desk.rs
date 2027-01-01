//! Alcor Modular Bento Desktop Monitor HUD.
//! - Renders the user's custom 12-column Bento grid (`DeskModule`: Group, Curve, KPI).
//! - Supports every system & RTSS metric independently as live 60-second curves with accurate
//!   dynamic Y-axis units, per-category colors, and dual-series Disk (R/W) & Network (Down/Up).
//! - Pure transparent mode (`pure_transparent = true`) disables DWM blur & card fills for
//!   zero-distraction game overlays while still honoring Dark / Light theme selection.

use super::*;
use crate::settings::{
    DESK_GRID_COLS, DESK_GRID_MAX_COLS, DESK_GRID_MAX_ROWS, DeskGrouping, DeskLayout, DeskModule,
    DeskModuleKind, DeskStyle, Metric, desk_template_modules,
};
use alcor_service::FpsSnapshot;
use gpui_kit::gpui::{PathBuilder, fill};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

mod staging;

pub(in crate::frontend) use alcor_view_logic::monitor_projection::{Curve, groups};
pub(in crate::frontend) use staging::{Staging, desk_group_key, desk_value_key, stage};

pub(in crate::frontend) fn custom_hsla([r, g, b]: [u8; 3]) -> Hsla {
    gpui_kit::gpui::rgba((u32::from(r) << 24) | (u32::from(g) << 16) | (u32::from(b) << 8) | 0xFF)
        .into()
}

pub(in crate::frontend) const PANEL_WIDTH_SINGLE: f32 = 352.;

const BASE_CELL_W: f32 = 48.;
const BASE_CELL_H: f32 = 26.;
const BASE_PAD: f32 = 8.;
const MINIMAL_CELL_W: f32 = 34.;
const MINIMAL_CELL_H: f32 = 20.;
const MINIMAL_PAD: f32 = 5.;

pub(in crate::frontend) fn panel_width(_style: DeskStyle) -> f32 {
    PANEL_WIDTH_SINGLE
}

/// Live readings & visual prefs rendered in Desktop Monitor.
#[derive(Clone, Default, PartialEq)]
pub(in crate::frontend) struct XboxExtras {
    pub cpu_model: String,
    /// Task-Manager-ordered `(reading_device_key, clean_model_name)` for each GPU.
    pub gpu_devices: std::sync::Arc<[(String, String)]>,
    /// `(reading_device_key, clean_model_name)` for each disk & NIC.
    pub disk_devices: std::sync::Arc<[(String, String)]>,
    pub nic_devices: std::sync::Arc<[(String, String)]>,
    pub main_gpu_key: String,
    pub has_battery: bool,
    pub battery_state: String,
    pub ram_used_gb: Option<f64>,
    pub ram_total_gb: Option<f64>,
    pub fps: FpsSnapshot,
    pub fps_curve: Vec<f32>,
    pub low_fps_curve: Vec<f32>,
    pub rtss_connected: bool,
    pub rtss_frametime_ms: Option<f32>,
    pub rtss_low_01_fps: Option<f32>,
    pub rtss_avg_fps: Option<f32>,
    pub rtss_api: Option<String>,
    pub frametime_curve: Vec<f32>,
    pub low_01_fps_curve: Vec<f32>,
    pub avg_fps_curve: Vec<f32>,
    /// Modular Bento grid modules configured in the Layout Designer.
    pub modules: Vec<DeskModule>,
    /// Keys (`Reading::text()`) currently enabled for grouped numeric cards.
    pub checked_reading_keys: BTreeSet<String>,
    /// Real dynamic Y-axis upper bound labels aligned 1:1 with `Drawn::gauges`.
    pub y_max_labels: Vec<String>,
    pub show_fps: bool,
    pub show_low_fps: bool,
    pub show_frametime: bool,
    pub show_low_01_fps: bool,
    pub show_avg_fps: bool,
    pub show_api: bool,
    pub section_gap: u8,
    /// When true, background & borders are 100% transparent without frost blur.
    pub pure_transparent: bool,
    /// When true (and `pure_transparent` is on), paints a 1 px inverse shadow behind text.
    pub text_shadow: bool,
    /// "system" | "dark" | "light"
    pub bg_theme: String,
    pub opacity: u8,
    pub font_scale_pct: u8,
    pub fps_order: Vec<String>,
    pub fps_idle_mode: crate::settings::FpsIdleMode,
    /// Optional frame time warning threshold (amber), ms.
    pub frametime_high_ms: Option<f32>,
    /// Optional frame time critical stutter threshold (red), ms.
    pub frametime_critical_ms: Option<f32>,
    /// Independent Minimal Mode toggle & form (Grid vs Single-Row Strip).
    pub minimal_mode: bool,
    pub minimal_form: crate::settings::MinimalLayoutForm,
    pub minimal_strip_groups: Vec<crate::settings::MinimalStripGroup>,
    pub minimal_strip_separator: bool,
    pub clock_show_seconds: bool,
    /// Per-GPU used VRAM in GB (Task Manager order) for Minimal Mode clean `GB` display.
    pub gpu_vram_used_gb: Vec<Option<f64>>,
}

/// Returns true if a Bento module displays exclusively FPS/frametime/RTSS game telemetry.
pub(in crate::frontend) fn is_fps_only_module(m: &DeskModule) -> bool {
    match &m.kind {
        DeskModuleKind::Group { cat, .. } => cat.eq_ignore_ascii_case("fps"),
        DeskModuleKind::Curve { metric } | DeskModuleKind::Kpi { metric } => {
            metric.to_ascii_lowercase().starts_with("fps")
        }
    }
}

/// Returns true when the Desktop Monitor should hide its entire window because
/// `FpsIdleMode::HideAndShrink` is active, no game/FPS is running, and every
/// configured module in the preset is FPS-only.
pub(in crate::frontend) fn desk_hidden_for_idle_fps(extras: &XboxExtras) -> bool {
    if extras.fps_idle_mode == crate::settings::FpsIdleMode::AlwaysShow || extras.fps.active {
        return false;
    }
    if extras.minimal_mode && extras.minimal_form == crate::settings::MinimalLayoutForm::Strip {
        // Hide the whole strip window if every configured group is FPS-only so neither
        // HideAndShrink nor HideKeepSlot leaves an empty pill floating on the desktop.
        return !extras.minimal_strip_groups.is_empty()
            && extras
                .minimal_strip_groups
                .iter()
                .all(|g| g.cat.eq_ignore_ascii_case("fps"));
    }
    if extras.fps_idle_mode != crate::settings::FpsIdleMode::HideAndShrink {
        return false;
    }
    let mods = active_modules(Some(extras));
    !mods.is_empty() && mods.iter().all(is_fps_only_module)
}

fn parse_gpu_cat_index(cat: &str) -> Option<usize> {
    cat.strip_prefix("gpu:")
        .and_then(|s| s.parse::<usize>().ok())
}

fn parse_gpu_metric_index(metric: &str) -> Option<(&str, usize)> {
    let (base, idx_str) = metric.split_once(':')?;
    let idx = idx_str.parse::<usize>().ok()?;
    let parsed = alcor_core::monitors::Reading::parse(base)?;
    (device_kind(parsed.metric) == Some("gpu")).then_some((base, idx))
}

fn is_battery_module(m: &DeskModule) -> bool {
    match &m.kind {
        DeskModuleKind::Group { cat, .. } => cat.eq_ignore_ascii_case("battery"),
        DeskModuleKind::Curve { metric } | DeskModuleKind::Kpi { metric } => {
            let lower = metric.to_ascii_lowercase();
            lower == "battery" || lower == "batterypower" || lower == "batteryremaining"
        }
    }
}

fn module_is_available(m: &DeskModule, extras: Option<&XboxExtras>) -> bool {
    let Some(ex) = extras else {
        return true;
    };
    if is_battery_module(m) {
        return ex.has_battery;
    }
    match &m.kind {
        DeskModuleKind::Group { cat, .. } => {
            if let Some(idx) = parse_gpu_cat_index(cat) {
                return ex.gpu_devices.is_empty() || idx < ex.gpu_devices.len();
            }
            true
        }
        DeskModuleKind::Curve { metric } | DeskModuleKind::Kpi { metric } => {
            if let Some((_, idx)) = parse_gpu_metric_index(metric) {
                return ex.gpu_devices.is_empty() || idx < ex.gpu_devices.len();
            }
            true
        }
    }
}

fn cat_gpu_index(cat: &str, extras: Option<&XboxExtras>) -> Option<usize> {
    if let Some(idx) = parse_gpu_cat_index(cat) {
        return Some(idx);
    }
    if cat == "gpu" {
        let ex = extras?;
        return ex
            .gpu_devices
            .iter()
            .position(|(k, _)| k == &ex.main_gpu_key)
            .or((!ex.gpu_devices.is_empty()).then_some(0));
    }
    None
}

/// Resolves the modules to lay out and the `(origin_x, origin_y)` cell shift for
/// `FpsIdleMode` while automatically skipping hardware modules absent on this device
/// (e.g. Battery on a desktop PC, or `GPU 1` after disconnecting an eGPU).
fn layout_modules<'a>(
    extras: Option<&'a XboxExtras>,
    all: &'a [DeskModule],
) -> (Vec<&'a DeskModule>, u8, u8, bool) {
    let available: Vec<&DeskModule> = all
        .iter()
        .filter(|m| module_is_available(m, extras))
        .collect();
    let mode = extras.map_or(crate::settings::FpsIdleMode::AlwaysShow, |e| {
        e.fps_idle_mode
    });
    let fps_active = extras.is_some_and(|e| e.fps.active);
    if fps_active || mode == crate::settings::FpsIdleMode::AlwaysShow {
        let min_x = available.iter().map(|m| m.x).min().unwrap_or(0);
        let min_y = available.iter().map(|m| m.y).min().unwrap_or(0);
        return (available, min_x, min_y, false);
    }
    match mode {
        crate::settings::FpsIdleMode::AlwaysShow => (available, 0, 0, false),
        crate::settings::FpsIdleMode::HideKeepSlot => {
            let min_x = available.iter().map(|m| m.x).min().unwrap_or(0);
            let min_y = available.iter().map(|m| m.y).min().unwrap_or(0);
            (available, min_x, min_y, true)
        }
        crate::settings::FpsIdleMode::HideAndShrink => {
            let visible: Vec<&DeskModule> = available
                .into_iter()
                .filter(|m| !is_fps_only_module(m))
                .collect();
            if visible.is_empty() {
                return (Vec::new(), 0, 0, true);
            }
            let min_x = visible.iter().map(|m| m.x).min().unwrap_or(0);
            let min_y = visible.iter().map(|m| m.y).min().unwrap_or(0);
            (visible, min_x, min_y, true)
        }
    }
}

static DEFAULT_DESK_MODULES: std::sync::LazyLock<Vec<DeskModule>> =
    std::sync::LazyLock::new(|| desk_template_modules("classic"));

fn active_modules(extras: Option<&XboxExtras>) -> &[DeskModule] {
    if let Some(ex) = extras
        && !ex.modules.is_empty()
    {
        return &ex.modules;
    }
    DEFAULT_DESK_MODULES.as_slice()
}

fn grid_metrics(
    extras: Option<&XboxExtras>,
    modules: &[&DeskModule],
    shift_x: u8,
    shift_y: u8,
) -> (f32, f32, f32, f32, u8, u8) {
    let scale = extras.map_or(1.0, |e| (e.font_scale_pct.clamp(65, 180) as f32) / 100.0);
    let minimal_grid = extras.is_some_and(|e| {
        e.minimal_mode && e.minimal_form == crate::settings::MinimalLayoutForm::Grid
    });
    let raw_gap = extras.map_or(4, |e| e.section_gap.min(24)) as f32;
    let gap = if minimal_grid {
        (raw_gap * 0.65 * scale).round()
    } else {
        (raw_gap * scale).round()
    };
    let pad = ((if minimal_grid { MINIMAL_PAD } else { BASE_PAD }) * scale).round();
    let cell_w = ((if minimal_grid {
        MINIMAL_CELL_W
    } else {
        BASE_CELL_W
    }) * scale)
        .round();
    let cell_h = ((if minimal_grid {
        MINIMAL_CELL_H
    } else {
        BASE_CELL_H
    }) * scale)
        .round();
    let used_cols = modules
        .iter()
        .map(|m| m.x.saturating_sub(shift_x).saturating_add(m.w))
        .max()
        .unwrap_or(DESK_GRID_COLS)
        .clamp(2, DESK_GRID_MAX_COLS);
    let used_rows = modules
        .iter()
        .map(|m| m.y.saturating_sub(shift_y).saturating_add(m.h))
        .max()
        .unwrap_or(2)
        .clamp(1, DESK_GRID_MAX_ROWS);
    (cell_w, cell_h, gap, pad, used_cols, used_rows)
}

pub(in crate::frontend) fn panel_width_for(_gauges_len: usize, extras: Option<&XboxExtras>) -> f32 {
    let all = active_modules(extras);
    let (mods, shift_x, shift_y, _) = layout_modules(extras, all);
    let (cell_w, _, gap, pad, used_cols, _) = grid_metrics(extras, &mods, shift_x, shift_y);
    let w = used_cols as f32 * cell_w + (used_cols.saturating_sub(1)) as f32 * gap + pad * 2.;
    w.clamp(180., 3200.)
}

/// What the monitor draws.
pub(in crate::frontend) struct Drawn<'a> {
    pub gauges: &'a [Gauge],
    pub curves: &'a [Curve],
    #[allow(dead_code)]
    pub style: DeskStyle,
    #[allow(dead_code)]
    pub grouping: DeskGrouping,
    pub spots: Option<Spots>,
    pub extras: Option<&'a XboxExtras>,
    #[allow(dead_code)]
    pub on_select: Option<Rc<dyn Fn(String, &mut Window, &mut App)>>,
}

/// Where the rows were drawn, for test hit spots.
pub(in crate::frontend) type Spots = Rc<RefCell<Vec<(String, Bounds<Pixels>)>>>;

pub(super) fn clear_width_cache() {}

fn effective_dark(extras: Option<&XboxExtras>, p: &Palette) -> bool {
    match extras.map(|e| e.bg_theme.as_str()) {
        Some("dark") => true,
        Some("light") => false,
        _ => p.ink.l > 0.5,
    }
}

/// Adaptive background ground driven by `pure_transparent`, `opacity` and light/dark theme.
pub(in crate::frontend) fn ground_with_extras(extras: Option<&XboxExtras>, p: &Palette) -> Hsla {
    let pure = extras.is_some_and(|e| e.pure_transparent);
    let opacity = extras.map_or(80, |e| e.opacity);
    if pure || opacity == 0 {
        return hsla(0., 0., 0., 0.);
    }
    let dark = effective_dark(extras, p);
    let alpha = (f32::from(opacity) / 100.0 * if dark { 0.72 } else { 0.78 }).clamp(0.08, 0.94);
    if dark {
        hsla(222. / 360., 0.30, 0.10, alpha)
    } else {
        hsla(210. / 360., 0.25, 0.96, alpha)
    }
}

/// Backwards-compatible ground signature for previews.
pub(in crate::frontend) fn ground(
    _layout: DeskLayout,
    _style: DeskStyle,
    _grouping: DeskGrouping,
    p: &Palette,
    _cx: &App,
) -> Hsla {
    ground_with_extras(None, p)
}

pub(in crate::frontend) fn editor_ground(_look: &DesktopMonitor, p: &Palette, _cx: &App) -> Hsla {
    ground_with_extras(None, p)
}

pub(in crate::frontend) fn shorten_hw_name(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_start_matches("gpu:")
        .trim_start_matches("disk:")
        .trim_start_matches("nic:");
    let s = trimmed
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("Processor", "")
        .replace("CPU @", "@");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cat_accent(cat: &str, dark: bool, extras: Option<&XboxExtras>) -> (Hsla, Option<Hsla>) {
    if let Some(gpu_idx) = parse_gpu_cat_index(cat) {
        let hue = match gpu_idx % 3 {
            0 => 160. / 360.,
            1 => 174. / 360.,
            _ => 145. / 360.,
        };
        return (
            if dark {
                hsla(hue, 0.74, 0.54, 1.0)
            } else {
                hsla(hue, 0.80, 0.34, 1.0)
            },
            None,
        );
    }
    match cat {
        "cpu" => (
            if dark {
                hsla(199. / 360., 0.92, 0.62, 1.0)
            } else {
                hsla(201. / 360., 0.88, 0.40, 1.0)
            },
            None,
        ),
        "gpu" => (
            if dark {
                hsla(160. / 360., 0.74, 0.54, 1.0)
            } else {
                hsla(161. / 360., 0.80, 0.34, 1.0)
            },
            None,
        ),
        "memory" => (
            if dark {
                hsla(258. / 360., 0.88, 0.72, 1.0)
            } else {
                hsla(262. / 360., 0.74, 0.48, 1.0)
            },
            None,
        ),
        "disk" => (
            if dark {
                hsla(42. / 360., 0.96, 0.58, 1.0)
            } else {
                hsla(36. / 360., 0.90, 0.42, 1.0)
            },
            Some(if dark {
                hsla(350. / 360., 0.90, 0.68, 1.0)
            } else {
                hsla(346. / 360., 0.80, 0.48, 1.0)
            }),
        ),
        "network" => (
            if dark {
                hsla(213. / 360., 0.94, 0.66, 1.0)
            } else {
                hsla(217. / 360., 0.85, 0.46, 1.0)
            },
            Some(if dark {
                hsla(272. / 360., 0.86, 0.72, 1.0)
            } else {
                hsla(272. / 360., 0.72, 0.48, 1.0)
            }),
        ),
        "fps" => (
            if dark {
                hsla(350. / 360., 0.92, 0.68, 1.0)
            } else {
                hsla(347. / 360., 0.82, 0.46, 1.0)
            },
            None,
        ),
        "battery" => {
            let state = extras.map(|e| e.battery_state.as_str()).unwrap_or("");
            let col = match state {
                "discharging" => {
                    if dark {
                        hsla(38. / 360., 0.95, 0.58, 1.0)
                    } else {
                        hsla(34. / 360., 0.90, 0.44, 1.0)
                    }
                }
                "charging" => {
                    if dark {
                        hsla(152. / 360., 0.76, 0.52, 1.0)
                    } else {
                        hsla(156. / 360., 0.82, 0.36, 1.0)
                    }
                }
                _ => {
                    if dark {
                        hsla(142. / 360., 0.62, 0.52, 1.0)
                    } else {
                        hsla(145. / 360., 0.66, 0.36, 1.0)
                    }
                }
            };
            (col, None)
        }
        _ => (
            if dark {
                hsla(173. / 360., 0.76, 0.54, 1.0)
            } else {
                hsla(175. / 360., 0.80, 0.34, 1.0)
            },
            None,
        ),
    }
}

fn cat_of_metric(m: Metric) -> &'static str {
    match m {
        Metric::Cpu | Metric::CpuTemperature | Metric::CpuClock | Metric::CpuPower => "cpu",
        Metric::Gpu
        | Metric::GpuTemperature
        | Metric::GpuHotspot
        | Metric::GpuMemoryTemperature
        | Metric::GpuMemory
        | Metric::GpuClock
        | Metric::GpuPower
        | Metric::GpuFan => "gpu",
        Metric::Npu => "npu",
        Metric::Memory | Metric::MemoryUsed | Metric::MemoryTemperature => "memory",
        Metric::Disk | Metric::DiskActive | Metric::DiskTemperature => "disk",
        Metric::Network => "network",
        Metric::BoardFan => "board",
        Metric::Battery | Metric::BatteryPower | Metric::BatteryRemaining => "battery",
        Metric::Clock => "time",
        Metric::Uptime => "other",
        Metric::Frametime => "fps",
    }
}

fn cat_title(cat: &str, extras: Option<&XboxExtras>) -> String {
    if let Some(idx) = parse_gpu_cat_index(cat) {
        return format!("GPU {idx}");
    }
    if cat == "gpu" {
        if let Some(ex) = extras
            && ex.gpu_devices.len() > 1
            && let Some(idx) = cat_gpu_index(cat, extras)
        {
            return format!("GPU {idx}");
        }
        return "GPU".into();
    }
    match cat {
        "cpu" => "CPU".into(),
        "memory" => crate::frontend::theme::label("components.alcor.desk.catMemory"),
        "disk" => crate::frontend::theme::label("components.alcor.desk.catDisk"),
        "network" => crate::frontend::theme::label("components.alcor.desk.catNetwork"),
        "fps" => crate::frontend::theme::label("components.alcor.desk.catFps"),
        "board" => crate::frontend::theme::label("components.metrics.group.board"),
        "battery" => crate::frontend::theme::label("components.metrics.group.battery"),
        "time" => crate::frontend::theme::label("components.metrics.group.time"),
        _ => crate::frontend::theme::label("components.alcor.desk.catSystem"),
    }
}

fn clean_metric_label(m: Metric) -> String {
    use crate::frontend::theme::label;
    match m {
        Metric::Cpu | Metric::Gpu | Metric::Npu | Metric::Memory => {
            label("components.alcor.desk.usage")
        }
        Metric::CpuTemperature
        | Metric::MemoryTemperature
        | Metric::GpuTemperature
        | Metric::DiskTemperature => label("components.alcor.desk.temp"),
        Metric::GpuHotspot => label("components.metric.gpuHotspot.option"),
        Metric::GpuMemoryTemperature => label("components.metric.gpuMemoryTemperature.option"),
        Metric::CpuClock | Metric::GpuClock => label("components.alcor.desk.clock"),
        Metric::CpuPower | Metric::GpuPower => label("components.alcor.desk.power"),
        Metric::GpuMemory => label("components.alcor.desk.vram"),
        Metric::GpuFan | Metric::BoardFan => label("components.alcor.desk.fan"),
        Metric::MemoryUsed => label("components.alcor.desk.used"),
        Metric::Disk => label("components.alcor.desk.rw"),
        Metric::DiskActive => label("components.alcor.desk.activeTime"),
        Metric::Network => label("components.alcor.desk.netIo"),
        Metric::Battery => label("components.metric.battery.option"),
        Metric::BatteryPower => label("components.metric.batteryPower.option"),
        Metric::BatteryRemaining => label("components.metric.batteryRemaining.option"),
        Metric::Uptime => label("components.alcor.desk.uptime"),
        Metric::Clock => label("components.metric.clock.short"),
        Metric::Frametime => label("components.metrics.fpsFrametime"),
    }
}

fn metric_full_title(m: Metric, gpu_idx: Option<usize>, multi_gpu: bool) -> String {
    if m == Metric::BatteryPower {
        return crate::frontend::theme::label("components.metric.batteryPower.name");
    }
    if m == Metric::BatteryRemaining {
        return crate::frontend::theme::label("components.metric.batteryRemaining.name");
    }
    if m == Metric::Battery {
        return crate::frontend::theme::label("components.metric.battery.name");
    }
    if m == Metric::Clock {
        return crate::frontend::theme::label("components.metric.clock.name");
    }
    let cat = if let Some(idx) = gpu_idx
        && multi_gpu
    {
        format!("GPU {idx}")
    } else {
        cat_title(cat_of_metric(m), None)
    };
    let sub = clean_metric_label(m);
    format!("{cat} {sub}")
}

fn single_gauge_value_text(g: &Gauge) -> String {
    if g.parts.is_empty() {
        return "--".into();
    }
    let mut s = String::with_capacity(16);
    for (i, part) in g.parts.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        if !part.mark.is_empty() {
            s.push_str(&part.mark);
            s.push(' ');
        }
        s.push_str(&part.text);
    }
    if s.is_empty() { "--".into() } else { s }
}

fn pair_part_text(g: &Gauge, idx: usize) -> String {
    g.parts
        .get(idx)
        .map(|p| p.text.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "--".into())
}

fn cat_hw_subtitle(cat: &str, extras: Option<&XboxExtras>) -> String {
    let Some(ex) = extras else {
        return String::new();
    };
    if let Some(idx) = cat_gpu_index(cat, extras) {
        return ex
            .gpu_devices
            .get(idx)
            .map(|(_, n)| shorten_hw_name(n))
            .unwrap_or_default();
    }
    match cat {
        "cpu" => shorten_hw_name(&ex.cpu_model),
        "memory" => match (ex.ram_used_gb, ex.ram_total_gb) {
            (Some(u), Some(t)) if t > 0.0 => alcor_core::tr!(
                "components.alcor.desk.memUsedDetail",
                used = format!("{u:.1}"),
                total = format!("{t:.1}")
            ),
            _ => String::new(),
        },
        "disk" => ex
            .disk_devices
            .first()
            .map(|(_, n)| shorten_hw_name(n))
            .unwrap_or_default(),
        "network" => ex
            .nic_devices
            .first()
            .map(|(_, n)| shorten_hw_name(n))
            .unwrap_or_default(),
        "fps" => ex.rtss_api.clone().unwrap_or_default(),
        "battery" => match ex.battery_state.as_str() {
            "charging" => crate::frontend::theme::label("components.alcor.desk.batCharging"),
            "discharging" => crate::frontend::theme::label("components.alcor.desk.batDischarging"),
            "full" => crate::frontend::theme::label("components.alcor.desk.batFull"),
            "idle" => crate::frontend::theme::label("components.alcor.desk.batPlugged"),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Resolved live series & display payload for a single Curve or KPI module.
struct ResolvedMetric {
    cat: &'static str,
    title: String,
    value_primary: String,
    value_secondary: Option<(String, String)>, // (primary_label, secondary_label_and_val)
    subtitle: String,
    y_max_label: String,
    /// Normalized `0.0..=1.0` series, oldest first.
    samples1: Vec<f32>,
    /// Optional secondary normalized `0.0..=1.0` series (Disk Write / Network Upload).
    samples2: Option<Vec<f32>>,
    level: Level,
    /// Optional normalized `0.0..=1.0` spike thresholds for frametime curves (amber / red).
    spike_high_frac: Option<f32>,
    spike_crit_frac: Option<f32>,
}

fn normalize_dynamic(raw: &[f32], live: f32) -> (Vec<f32>, f32) {
    let peak = raw
        .iter()
        .copied()
        .fold(0.0f32, f32::max)
        .max(live.max(0.0));
    if peak <= 0.01 {
        return (Vec::new(), 0.0);
    }
    // Dynamic headroom (15% above 60s peak) so curves never clip or imply a fake fixed ceiling.
    let ceiling = (peak * 1.15).max(1.0);
    let samples = if raw.len() >= 2 {
        raw.iter().map(|&v| (v / ceiling).clamp(0.0, 1.0)).collect()
    } else {
        vec![(live / ceiling).clamp(0.0, 1.0); 2]
    };
    (samples, peak)
}

fn resolve_metric(metric_key: &str, drawn: &Drawn<'_>) -> ResolvedMetric {
    let extras = drawn.extras;
    let key_lower = metric_key.trim().to_ascii_lowercase();

    // 1. FPS & RTSS metrics (dynamic peak scaling, blank when waiting for 3D frames)
    if key_lower.starts_with("fps") {
        let waiting = crate::frontend::theme::label("components.alcor.desk.waiting3d");
        match key_lower.as_str() {
            "fps" => {
                let (val, sub, curve, peak_lbl) = if let Some(ex) = extras
                    && ex.fps.active
                    && ex.fps.fps > 0.5
                {
                    let (s, peak) = normalize_dynamic(&ex.fps_curve, ex.fps.fps);
                    let pl = alcor_core::tr!(
                        "components.alcor.desk.peakVal",
                        val = format!("{peak:.0} FPS")
                    );
                    (
                        format!("{:.0} FPS", ex.fps.fps),
                        format!("{:.1} ms", ex.fps.frametime_ms),
                        s,
                        pl,
                    )
                } else {
                    ("-- FPS".into(), waiting, Vec::new(), String::new())
                };
                return ResolvedMetric {
                    cat: "fps",
                    title: crate::frontend::theme::label("components.metrics.fpsLive"),
                    value_primary: val,
                    value_secondary: None,
                    subtitle: sub,
                    y_max_label: peak_lbl,
                    samples1: curve,
                    samples2: None,
                    level: Level::Normal,
                    spike_high_frac: None,
                    spike_crit_frac: None,
                };
            }
            "fps_low" => {
                let (val, sub, curve, peak_lbl) = if let Some(ex) = extras
                    && ex.fps.active
                    && ex.fps.fps_1_percent_low > 0.5
                {
                    let (s, peak) = normalize_dynamic(&ex.low_fps_curve, ex.fps.fps_1_percent_low);
                    let pl = alcor_core::tr!(
                        "components.alcor.desk.peakVal",
                        val = format!("{peak:.0} FPS")
                    );
                    (
                        format!("{:.0} FPS", ex.fps.fps_1_percent_low),
                        crate::frontend::theme::label("components.alcor.desk.fps1Low"),
                        s,
                        pl,
                    )
                } else {
                    ("-- FPS".into(), waiting, Vec::new(), String::new())
                };
                return ResolvedMetric {
                    cat: "fps",
                    title: "1% Low".into(),
                    value_primary: val,
                    value_secondary: None,
                    subtitle: sub,
                    y_max_label: peak_lbl,
                    samples1: curve,
                    samples2: None,
                    level: Level::Normal,
                    spike_high_frac: None,
                    spike_crit_frac: None,
                };
            }
            "fps_frametime" => {
                // Priority 1: RTSS live frametime; seamless fallback to native ETW frametime when RTSS didn't hook the game.
                let live_ft = extras.and_then(|ex| {
                    if ex.rtss_connected
                        && let Some(ft) = ex.rtss_frametime_ms
                        && ft > 0.05
                    {
                        Some((ft, ex.frametime_curve.as_slice()))
                    } else if ex.fps.active && ex.fps.frametime_ms > 0.05 {
                        Some((ex.fps.frametime_ms, ex.frametime_curve.as_slice()))
                    } else {
                        None
                    }
                });
                let high_ms = extras.and_then(|e| e.frametime_high_ms);
                let crit_ms = extras.and_then(|e| e.frametime_critical_ms);
                let (val, sub, curve, peak_lbl, level, spike_high_frac, spike_crit_frac) =
                    if let Some((ft, hist)) = live_ft {
                        let observed_peak =
                            hist.iter().copied().fold(0.0f32, f32::max).max(ft.max(0.0));
                        // Keep Y-ceiling above observed spikes while ensuring reasonable visual headroom.
                        let ceiling = (observed_peak * 1.15).max(1.0);
                        let s = if hist.len() >= 2 {
                            hist.iter()
                                .map(|&v| (v / ceiling).clamp(0.0, 1.0))
                                .collect()
                        } else {
                            vec![(ft / ceiling).clamp(0.0, 1.0); 2]
                        };
                        let pl = alcor_core::tr!(
                            "components.alcor.desk.peakVal",
                            val = format!("{observed_peak:.1} ms")
                        );
                        let lvl = if crit_ms.is_some_and(|c| ft >= c) {
                            Level::Critical
                        } else if high_ms.is_some_and(|h| ft >= h) {
                            Level::High
                        } else {
                            Level::Normal
                        };
                        let sh = high_ms
                            .filter(|&h| h > 0.0 && h <= ceiling)
                            .map(|h| h / ceiling);
                        let sc = crit_ms
                            .filter(|&c| c > 0.0 && c <= ceiling)
                            .map(|c| c / ceiling);
                        (
                            format!("{ft:.1} ms"),
                            crate::frontend::theme::label("components.alcor.desk.frametimeSub"),
                            s,
                            pl,
                            lvl,
                            sh,
                            sc,
                        )
                    } else {
                        (
                            "-- ms".into(),
                            waiting,
                            Vec::new(),
                            String::new(),
                            Level::Normal,
                            None,
                            None,
                        )
                    };
                return ResolvedMetric {
                    cat: "fps",
                    title: crate::frontend::theme::label("components.alcor.desk.frametime"),
                    value_primary: val,
                    value_secondary: None,
                    subtitle: sub,
                    y_max_label: peak_lbl,
                    samples1: curve,
                    samples2: None,
                    level,
                    spike_high_frac,
                    spike_crit_frac,
                };
            }
            "fps_low_01" => {
                let (val, sub, curve, peak_lbl) = if let Some(ex) = extras
                    && ex.rtss_connected
                    && let Some(v) = ex.rtss_low_01_fps
                    && v > 0.5
                {
                    let (s, peak) = normalize_dynamic(&ex.low_01_fps_curve, v);
                    let pl = alcor_core::tr!(
                        "components.alcor.desk.peakVal",
                        val = format!("{peak:.0} FPS")
                    );
                    (
                        format!("{v:.0} FPS"),
                        crate::frontend::theme::label("components.alcor.desk.fps01Low"),
                        s,
                        pl,
                    )
                } else {
                    ("-- FPS".into(), waiting, Vec::new(), String::new())
                };
                return ResolvedMetric {
                    cat: "fps",
                    title: "0.1% Low".into(),
                    value_primary: val,
                    value_secondary: None,
                    subtitle: sub,
                    y_max_label: peak_lbl,
                    samples1: curve,
                    samples2: None,
                    level: Level::Normal,
                    spike_high_frac: None,
                    spike_crit_frac: None,
                };
            }
            "fps_avg" => {
                let (val, sub, curve, peak_lbl) = if let Some(ex) = extras
                    && ex.rtss_connected
                    && let Some(v) = ex.rtss_avg_fps
                    && v > 0.5
                {
                    let (s, peak) = normalize_dynamic(&ex.avg_fps_curve, v);
                    let pl = alcor_core::tr!(
                        "components.alcor.desk.peakVal",
                        val = format!("{peak:.0} FPS")
                    );
                    (
                        format!("{v:.0} FPS"),
                        crate::frontend::theme::label("components.alcor.desk.fpsAvgSub"),
                        s,
                        pl,
                    )
                } else {
                    ("-- FPS".into(), waiting, Vec::new(), String::new())
                };
                return ResolvedMetric {
                    cat: "fps",
                    title: crate::frontend::theme::label("components.alcor.desk.fpsAvg"),
                    value_primary: val,
                    value_secondary: None,
                    subtitle: sub,
                    y_max_label: peak_lbl,
                    samples1: curve,
                    samples2: None,
                    level: Level::Normal,
                    spike_high_frac: None,
                    spike_crit_frac: None,
                };
            }
            _ => {
                let api = extras
                    .and_then(|e| e.rtss_api.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "--".into());
                return ResolvedMetric {
                    cat: "fps",
                    title: crate::frontend::theme::label("components.alcor.desk.graphicsApi"),
                    value_primary: api,
                    value_secondary: None,
                    subtitle: crate::frontend::theme::label("components.alcor.desk.graphicsApiSub"),
                    y_max_label: String::new(),
                    samples1: Vec::new(),
                    samples2: None,
                    level: Level::Normal,
                    spike_high_frac: None,
                    spike_crit_frac: None,
                };
            }
        }
    }

    // 2. Standard hardware/system gauge + curve lookup (supports multi-GPU `gpuMetric:N`)
    let stripped = metric_key
        .strip_suffix(":read")
        .or_else(|| metric_key.strip_suffix(":write"))
        .or_else(|| metric_key.strip_suffix(":rx"))
        .or_else(|| metric_key.strip_suffix(":tx"))
        .unwrap_or(metric_key);

    let gpu_indexed = parse_gpu_metric_index(stripped);
    let multi_gpu = extras.is_some_and(|e| e.gpu_devices.len() > 1);
    let (lookup_key, explicit_gpu_idx): (&str, Option<usize>) = match gpu_indexed {
        Some((base, idx)) => (base, Some(idx)),
        None => (stripped, None),
    };

    let found_idx = if let Some(gpu_idx) = explicit_gpu_idx {
        alcor_core::monitors::Reading::parse(lookup_key).and_then(|parsed| {
            let target_key = extras
                .and_then(|e| e.gpu_devices.get(gpu_idx))
                .map(|(k, _)| k.as_str());
            let target_is_main = extras.is_some_and(|e| {
                target_key == Some(e.main_gpu_key.as_str()) || e.gpu_devices.len() <= 1
            });
            drawn.gauges.iter().position(|g| {
                g.reading.metric == parsed.metric
                    && match (g.reading.device.as_deref(), target_key) {
                        (Some(d), Some(tk)) => d == tk,
                        (None, _) => target_is_main,
                        _ => false,
                    }
            })
        })
    } else {
        drawn
            .gauges
            .iter()
            .position(|g| g.reading.text().eq_ignore_ascii_case(stripped))
            .or_else(|| {
                alcor_core::monitors::Reading::parse(stripped).and_then(|parsed| {
                    drawn
                        .gauges
                        .iter()
                        .position(|g| g.reading.metric == parsed.metric)
                })
            })
    };

    if let Some(idx) = found_idx {
        let g = &drawn.gauges[idx];
        let base_cat = cat_of_metric(g.reading.metric);
        let cat = if let Some(gi) = explicit_gpu_idx {
            match gi % 3 {
                0 => "gpu:0",
                1 => "gpu:1",
                _ => "gpu:2",
            }
        } else {
            base_cat
        };
        let y_max_label = extras
            .and_then(|e| e.y_max_labels.get(idx))
            .cloned()
            .unwrap_or_default();
        let subtitle = if let Some(gi) = explicit_gpu_idx {
            extras
                .and_then(|e| e.gpu_devices.get(gi))
                .map(|(_, n)| shorten_hw_name(n))
                .unwrap_or_default()
        } else {
            cat_hw_subtitle(base_cat, extras)
        };
        let raw_curve = drawn.curves.get(idx);

        if matches!(g.reading.metric, Metric::Disk | Metric::Network) {
            let s1 = raw_curve
                .and_then(|c| c.first())
                .filter(|s| s.len() >= 2 && s.iter().any(|&v| v > 0.001))
                .cloned()
                .unwrap_or_default();
            let s2 = raw_curve
                .and_then(|c| c.get(1))
                .filter(|s| s.len() >= 2 && s.iter().any(|&v| v > 0.001))
                .cloned();
            let (l1, l2) = if g.reading.metric == Metric::Disk {
                (
                    crate::frontend::theme::label("components.alcor.desk.read"),
                    crate::frontend::theme::label("components.alcor.desk.write"),
                )
            } else {
                (
                    crate::frontend::theme::label("components.alcor.desk.download"),
                    crate::frontend::theme::label("components.alcor.desk.upload"),
                )
            };
            let v1 = format!("{l1} {}", pair_part_text(g, 0));
            let v2 = format!("{l2} {}", pair_part_text(g, 1));
            return ResolvedMetric {
                cat,
                title: metric_full_title(g.reading.metric, explicit_gpu_idx, multi_gpu),
                value_primary: v1.clone(),
                value_secondary: Some((v1, v2)),
                subtitle,
                y_max_label,
                samples1: s1,
                samples2: s2,
                level: g.level,
                spike_high_frac: None,
                spike_crit_frac: None,
            };
        }

        let s1 = raw_curve
            .and_then(|c| c.first())
            .filter(|s| s.len() >= 2)
            .cloned()
            .unwrap_or_else(|| {
                g.fraction
                    .map(|f| vec![(f as f32).clamp(0.0, 1.0); 2])
                    .unwrap_or_default()
            });
        return ResolvedMetric {
            cat,
            title: metric_full_title(g.reading.metric, explicit_gpu_idx, multi_gpu),
            value_primary: single_gauge_value_text(g),
            value_secondary: None,
            subtitle,
            y_max_label,
            samples1: s1,
            samples2: None,
            level: g.level,
            spike_high_frac: None,
            spike_crit_frac: None,
        };
    }

    let parsed_metric = alcor_core::monitors::Reading::parse(lookup_key).map(|r| r.metric);
    let base_cat = parsed_metric.map(cat_of_metric).unwrap_or("cpu");
    let cat = if let Some(gi) = explicit_gpu_idx {
        match gi % 3 {
            0 => "gpu:0",
            1 => "gpu:1",
            _ => "gpu:2",
        }
    } else {
        base_cat
    };
    let title = parsed_metric
        .map(|m| metric_full_title(m, explicit_gpu_idx, multi_gpu))
        .unwrap_or_else(|| metric_key.to_string());
    let subtitle = if let Some(gi) = explicit_gpu_idx {
        extras
            .and_then(|e| e.gpu_devices.get(gi))
            .map(|(_, n)| shorten_hw_name(n))
            .unwrap_or_default()
    } else {
        cat_hw_subtitle(base_cat, extras)
    };
    ResolvedMetric {
        cat,
        title,
        value_primary: "--".into(),
        value_secondary: None,
        subtitle,
        y_max_label: String::new(),
        samples1: Vec::new(),
        samples2: None,
        level: Level::Normal,
        spike_high_frac: None,
        spike_crit_frac: None,
    }
}

/// Renders crisp text, optionally with a lightweight 1 px inverse shadow underneath
/// in Pure Transparent mode so readings stay legible over bright or busy game scenes
/// without drawing any card backdrop or border.
fn desk_text(text: String, color: Hsla, shadow: Option<Hsla>) -> AnyElement {
    if let Some(sc) = shadow {
        div()
            .relative()
            .min_w_0()
            .child(
                div()
                    .absolute()
                    .left(px(1.))
                    .top(px(1.))
                    .w_full()
                    .truncate()
                    .text_color(sc)
                    .child(text.clone()),
            )
            .child(div().relative().truncate().text_color(color).child(text))
            .into_any_element()
    } else {
        div()
            .min_w_0()
            .truncate()
            .text_color(color)
            .child(text)
            .into_any_element()
    }
}

/// Renders a crisp colored vector hardware icon for Minimal Mode (zero text labels).
fn minimal_group_icon(cat: &str, accent: Hsla, size_px: f32, multi_gpu: bool) -> AnyElement {
    let gpu_idx = parse_gpu_cat_index(cat);
    let base = if gpu_idx.is_some() { "gpu" } else { cat };
    let icon_name = match base {
        "cpu" => "CpuIcon",
        "gpu" => "GpuIcon",
        "memory" => "MemoryIcon",
        "disk" => "DiskIcon",
        "network" => "NetworkIcon",
        "fps" => "GaugeIcon",
        "board" => "GaugeIcon",
        "battery" => "BatteryIcon",
        "other" | "time" => "ClockIcon",
        _ => "TimerIcon",
    };
    let icon_el = crate::frontend::theme::icon(icon_name, accent).size(px(size_px));
    if multi_gpu && let Some(idx) = gpu_idx {
        div()
            .flex_shrink_0()
            .h(px(size_px))
            .flex()
            .items_center()
            .gap(px(1.))
            .child(icon_el)
            .child(
                div().h(px(size_px)).flex().items_start().child(
                    div()
                        .text_size(px((size_px * 0.58).max(8.0)))
                        .line_height(px((size_px * 0.62).max(8.5)))
                        .font_weight(FontWeight::BOLD)
                        .text_color(accent)
                        .child(idx.to_string()),
                ),
            )
            .into_any_element()
    } else {
        div()
            .flex_shrink_0()
            .h(px(size_px))
            .flex()
            .items_center()
            .justify_center()
            .child(icon_el)
            .into_any_element()
    }
}

/// Splits a live reading string like `"9.4 GB"`, `"54 °C"`, `"38%"`, `"142 FPS"` into
/// `(numeric_part, unit_part)` so Minimal Mode can keep numbers bold and units subtle.
/// Multi-part durations (e.g. `12h 30m`, `正在充电 1h 20m`, `2 天 14 小时`) stay whole.
fn split_value_and_unit(raw: &str) -> (&str, &str) {
    let s = raw.trim();
    if s.is_empty() || s == "--" {
        return (s, "");
    }
    let is_pure_number = |part: &str| {
        let b = part.as_bytes();
        let start =
            if matches!(b.first(), Some(b'+' | b'-')) && b.get(1).is_some_and(u8::is_ascii_digit) {
                1
            } else {
                0
            };
        let rest = &part[start..];
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '—'))
    };
    // Check space-separated unit first (e.g. "4.85 GHz", "54 °C", "9.4 GB", "142 FPS", "-16.4 W")
    if let Some((num, unit)) = s.split_once(' ') {
        let unit = unit.trim();
        if is_pure_number(num) && !unit.chars().any(|c| c.is_ascii_digit()) {
            return (num, unit);
        }
        return (s, "");
    }
    // Attached trailing '%' or '°C'
    if let Some(num) = s.strip_suffix('%')
        && is_pure_number(num)
    {
        return (num, "%");
    }
    if let Some(num) = s.strip_suffix("°C")
        && is_pure_number(num)
    {
        return (num, "°C");
    }
    (s, "")
}

/// Returns stable minimum `(number_min_w, unit_min_w)` widths in logical pixels
/// for a minimal-strip metric so digit-count transitions (e.g. `9%` <-> `12%`,
/// `8.4 W` <-> `33.2 W`) never shift neighbouring metrics or trigger window resize jitter.
fn minimal_strip_slot_widths(mk: &str, val_fs: f32, unit_fs: f32) -> (f32, f32) {
    let base = mk.split(':').next().unwrap_or(mk);
    match base {
        "cpu" | "gpu" | "memory" | "battery" => ((val_fs * 1.95).round(), (unit_fs * 0.90).round()),
        "cpuTemperature"
        | "gpuTemperature"
        | "gpuHotspot"
        | "gpuMemoryTemperature"
        | "memoryTemperature"
        | "diskTemperature" => ((val_fs * 1.95).round(), (unit_fs * 1.25).round()),
        "cpuPower" | "gpuPower" | "batteryPower" => {
            ((val_fs * 2.45).round(), (unit_fs * 0.95).round())
        }
        "gpuMemory" | "memoryUsed" => ((val_fs * 2.20).round(), (unit_fs * 1.45).round()),
        "cpuClock" | "gpuClock" => ((val_fs * 2.35).round(), (unit_fs * 1.85).round()),
        "gpuFan" | "boardFan" => ((val_fs * 2.35).round(), (unit_fs * 1.95).round()),
        "fps" | "fps_low" | "fps_low_01" | "fps_avg" => {
            ((val_fs * 1.95).round(), (unit_fs * 1.75).round())
        }
        "fps_frametime" => ((val_fs * 2.20).round(), (unit_fs * 1.35).round()),
        "fps_api" => ((val_fs * 2.50).round(), 0.0),
        "disk" | "network" => ((val_fs * 2.65).round(), (unit_fs * 2.75).round()),
        "clock" => ((val_fs * 3.05).round(), 0.0),
        "clock_sec" => ((val_fs * 4.75).round(), 0.0),
        "batteryRemaining" => ((val_fs * 3.30).round(), 0.0),
        _ => ((val_fs * 1.95).round(), (unit_fs * 1.25).round()),
    }
}

/// Renders one minimal reading cell: optional subtle prefix symbol + bold figure + subtle unit.
/// When `slot_widths` is `Some((num_min_w, unit_min_w))`, reserves stable tabular slot widths
/// and uniform vertical alignment so horizontal strip layouts never jitter on value updates.
fn minimal_value_el_sized(
    prefix: Option<&str>,
    raw_val: &str,
    val_color: Hsla,
    unit_color: Hsla,
    val_fs: f32,
    shadow_col: Option<Hsla>,
    slot_widths: Option<(f32, f32)>,
) -> AnyElement {
    let (num, unit) = split_value_and_unit(raw_val);
    let unit_fs = (val_fs * 0.78).max(9.0).round();
    let row_h = (val_fs * 1.32).round();
    let mut row = div().flex_shrink_0().flex().items_baseline().gap(px(2.0));
    if let Some(sym) = prefix {
        row = row.child(
            div()
                .flex_shrink_0()
                .when(slot_widths.is_some(), |d| {
                    d.min_w(px((unit_fs * 0.95).round()))
                        .flex()
                        .justify_center()
                })
                .text_size(px(unit_fs))
                .line_height(px(row_h))
                .child(desk_text(sym.to_owned(), unit_color, shadow_col)),
        );
    }
    row = row.child(
        div()
            .flex_shrink_0()
            .when_some(slot_widths.filter(|(nw, _)| *nw > 0.0), |d, (nw, _)| {
                d.min_w(px(nw)).flex().justify_end()
            })
            .text_size(px(val_fs))
            .line_height(px(row_h))
            .font_weight(FontWeight::BOLD)
            .child(desk_text(num.to_owned(), val_color, shadow_col)),
    );
    if !unit.is_empty() || slot_widths.is_some_and(|(_, uw)| uw > 0.0) {
        row = row.child(
            div()
                .flex_shrink_0()
                .when_some(slot_widths.filter(|(_, uw)| *uw > 0.0), |d, (_, uw)| {
                    d.min_w(px(uw))
                })
                .text_size(px(unit_fs))
                .line_height(px(row_h))
                .font_weight(FontWeight::MEDIUM)
                .child(desk_text(unit.to_owned(), unit_color, shadow_col)),
        );
    }
    if slot_widths.is_some() {
        div()
            .h(px(row_h))
            .flex_shrink_0()
            .flex()
            .items_center()
            .child(row)
            .into_any_element()
    } else {
        row.into_any_element()
    }
}

/// Renders one minimal reading cell (grid card variant, natural width).
fn minimal_value_el(
    prefix: Option<&str>,
    raw_val: &str,
    val_color: Hsla,
    unit_color: Hsla,
    val_fs: f32,
    shadow_col: Option<Hsla>,
) -> AnyElement {
    minimal_value_el_sized(
        prefix, raw_val, val_color, unit_color, val_fs, shadow_col, None,
    )
}

/// Formats a Minimal Mode GPU VRAM value as clean used GB (e.g. `9.4 GB`), falling back to `%`.
fn minimal_vram_text(g: &Gauge, gpu_idx: Option<usize>, extras: Option<&XboxExtras>) -> String {
    let idx = gpu_idx.unwrap_or(0);
    if let Some(gb) = extras
        .and_then(|e| e.gpu_vram_used_gb.get(idx))
        .and_then(|v| *v)
    {
        return format!("{gb:.1} GB");
    }
    single_gauge_value_text(g)
}

/// Renders the Minimal Mode Single-Row Horizontal Strip (`MinimalLayoutForm::Strip`).
fn minimal_strip_panel(
    drawn: &Drawn<'_>,
    _p: &Palette,
    dark: bool,
    pure: bool,
    shadow_col: Option<Hsla>,
    scale: f32,
) -> Div {
    let extras = drawn.extras;
    let ink_hi = if dark {
        hsla(0., 0., 0.98, 0.99)
    } else {
        hsla(222. / 360., 0.32, 0.10, 0.98)
    };
    let unit_col = if dark {
        hsla(215. / 360., 0.16, 0.86, 0.68)
    } else {
        hsla(218. / 360., 0.25, 0.24, 0.68)
    };
    let sep_col = if dark {
        hsla(0., 0., 1., if pure { 0.56 } else { 0.38 })
    } else {
        hsla(222. / 360., 0.25, 0.16, if pure { 0.52 } else { 0.36 })
    };
    let card_bg = if pure {
        hsla(0., 0., 0., 0.)
    } else if dark {
        hsla(222. / 360., 0.28, 0.14, 0.72)
    } else {
        hsla(0., 0., 1., 0.80)
    };
    let card_border = if pure {
        hsla(0., 0., 0., 0.)
    } else if dark {
        hsla(0., 0., 1., 0.12)
    } else {
        hsla(222. / 360., 0.25, 0.15, 0.12)
    };
    let warn_color = hsla(38. / 360., 0.95, 0.56, 1.0);
    let crit_color = hsla(354. / 360., 0.88, 0.62, 1.0);
    let value_color = move |lvl: Level, fallback: Hsla| match lvl {
        Level::Normal => fallback,
        Level::High => warn_color,
        Level::Critical => crit_color,
    };

    let multi_gpu = extras.is_some_and(|e| e.gpu_devices.len() > 1);
    let has_battery = extras.is_some_and(|e| e.has_battery);
    let hide_idle_fps_shrink = extras.is_some_and(|e| {
        !e.fps.active && e.fps_idle_mode == crate::settings::FpsIdleMode::HideAndShrink
    });
    let hide_idle_fps_keep = extras.is_some_and(|e| {
        !e.fps.active && e.fps_idle_mode == crate::settings::FpsIdleMode::HideKeepSlot
    });
    let show_sep = extras.is_some_and(|e| e.minimal_strip_separator);
    let val_fs = (12.5 * scale).round();
    let unit_fs = (val_fs * 0.78).max(9.0).round();
    let icon_sz = (14.0 * scale).round();
    // Respect full 0..=24 px spacing slider down to 0px (no 4px floor clamp), and
    // smoothly tighten intra-group item spacing when the user chooses 0..3 px compact gaps.
    let raw_gap = extras.map_or(10, |e| e.section_gap.min(24)) as f32;
    let item_gap = ((2.5 + (raw_gap / 4.0).min(1.0) * 3.0) * scale).round();
    let grp_gap = (raw_gap * scale).round();
    let strip_h = (val_fs * 1.32 + 12.0 * scale).round();

    let groups = extras
        .map(|e| e.minimal_strip_groups.as_slice())
        .unwrap_or(&[]);

    let mut children: Vec<AnyElement> = Vec::new();
    let mut prev_visible = false;
    for grp in groups {
        if grp.metrics.is_empty() {
            continue;
        }
        if grp.cat.eq_ignore_ascii_case("battery") && !has_battery {
            continue;
        }
        if grp.cat.eq_ignore_ascii_case("fps") && hide_idle_fps_shrink {
            continue;
        }
        let invisible_fps_slot = grp.cat.eq_ignore_ascii_case("fps") && hide_idle_fps_keep;
        if let Some(gi) = parse_gpu_cat_index(&grp.cat)
            && extras.is_some_and(|e| !e.gpu_devices.is_empty() && gi >= e.gpu_devices.len())
        {
            continue;
        }

        let (accent, _) = cat_accent(&grp.cat, dark, extras);
        let gpu_idx = cat_gpu_index(&grp.cat, extras);
        let mut items: Vec<AnyElement> = Vec::new();

        for mk in &grp.metrics {
            if grp.cat.eq_ignore_ascii_case("fps") {
                if matches!(mk.as_str(), "fps_low_01" | "fps_avg" | "fps_api")
                    && !extras.is_some_and(|e| e.rtss_connected)
                {
                    continue;
                }
                let res = resolve_metric(mk, drawn);
                let prefix = match mk.as_str() {
                    "fps_low" => Some("↓"),
                    "fps_low_01" => Some("⇊"),
                    "fps_avg" => Some("≈"),
                    _ => None,
                };
                items.push(minimal_value_el_sized(
                    prefix,
                    &res.value_primary,
                    value_color(res.level, ink_hi),
                    unit_col,
                    val_fs,
                    shadow_col,
                    Some(minimal_strip_slot_widths(mk, val_fs, unit_fs)),
                ));
                continue;
            }
            let lookup = if let Some(gi) = gpu_idx
                && !mk.contains(':')
            {
                format!("{mk}:{gi}")
            } else {
                mk.clone()
            };
            if mk == "gpuMemory" {
                let target_key = gpu_idx
                    .and_then(|i| extras.and_then(|e| e.gpu_devices.get(i)))
                    .map(|(k, _)| k.as_str());
                let target_is_main = extras.is_none_or(|e| {
                    target_key == Some(e.main_gpu_key.as_str()) || e.gpu_devices.len() <= 1
                });
                let gauge = drawn.gauges.iter().find(|g| {
                    g.reading.metric == Metric::GpuMemory
                        && match (g.reading.device.as_deref(), target_key) {
                            (Some(d), Some(tk)) => d == tk,
                            (None, _) => target_is_main,
                            _ => false,
                        }
                });
                let txt = gauge
                    .map(|g| minimal_vram_text(g, gpu_idx, extras))
                    .unwrap_or_else(|| "-- GB".into());
                let lvl = gauge.map_or(Level::Normal, |g| g.level);
                items.push(minimal_value_el_sized(
                    None,
                    &txt,
                    value_color(lvl, ink_hi),
                    unit_col,
                    val_fs,
                    shadow_col,
                    Some(minimal_strip_slot_widths("gpuMemory", val_fs, unit_fs)),
                ));
                continue;
            }
            if mk == "clock" {
                let show_sec = extras.is_some_and(|e| e.clock_show_seconds);
                let txt = alcor_core::monitors::local_clock_text(show_sec);
                let slot_key = if show_sec { "clock_sec" } else { "clock" };
                items.push(minimal_value_el_sized(
                    None,
                    &txt,
                    ink_hi,
                    unit_col,
                    val_fs,
                    shadow_col,
                    Some(minimal_strip_slot_widths(slot_key, val_fs, unit_fs)),
                ));
                continue;
            }
            if mk == "disk" || mk == "network" {
                let target_metric = if mk == "disk" {
                    Metric::Disk
                } else {
                    Metric::Network
                };
                let (p0, p1) = if mk == "disk" {
                    ("R", "W")
                } else {
                    ("↓", "↑")
                };
                let slot = Some(minimal_strip_slot_widths(mk, val_fs, unit_fs));
                if let Some(g) = drawn
                    .gauges
                    .iter()
                    .find(|g| g.reading.metric == target_metric)
                {
                    items.push(minimal_value_el_sized(
                        Some(p0),
                        &pair_part_text(g, 0),
                        value_color(g.level, ink_hi),
                        unit_col,
                        val_fs,
                        shadow_col,
                        slot,
                    ));
                    items.push(minimal_value_el_sized(
                        Some(p1),
                        &pair_part_text(g, 1),
                        value_color(g.level, ink_hi),
                        unit_col,
                        val_fs,
                        shadow_col,
                        slot,
                    ));
                } else {
                    items.push(minimal_value_el_sized(
                        Some(p0),
                        "--",
                        ink_hi,
                        unit_col,
                        val_fs,
                        shadow_col,
                        slot,
                    ));
                    items.push(minimal_value_el_sized(
                        Some(p1),
                        "--",
                        ink_hi,
                        unit_col,
                        val_fs,
                        shadow_col,
                        slot,
                    ));
                }
                continue;
            }
            let res = resolve_metric(&lookup, drawn);
            let prefix = match mk.as_str() {
                "batteryRemaining" => Some("◷"),
                "gpuHotspot" => Some("▲"),
                "gpuMemoryTemperature" => Some("◆"),
                _ => None,
            };
            items.push(minimal_value_el_sized(
                prefix,
                &res.value_primary,
                value_color(res.level, ink_hi),
                unit_col,
                val_fs,
                shadow_col,
                Some(minimal_strip_slot_widths(mk, val_fs, unit_fs)),
            ));
        }

        if items.is_empty() {
            continue;
        }
        let is_first = children.is_empty();
        if !is_first {
            if show_sep {
                let half_gap = (grp_gap * 0.5).round();
                let mut sep = div()
                    .w(px(1.5))
                    .h(px((14.0 * scale).round()))
                    .rounded(px(1.))
                    .mx(px(half_gap))
                    .bg(sep_col)
                    .flex_shrink_0();
                if pure && shadow_col.is_some() {
                    sep = sep.shadow(vec![gpui::BoxShadow {
                        color: hsla(0., 0., 0., if dark { 0.55 } else { 0.22 }),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                        inset: false,
                    }]);
                }
                if invisible_fps_slot || !prev_visible {
                    sep = sep.opacity(0.0);
                }
                children.push(sep.into_any_element());
            } else if grp_gap > 0.0 {
                children.push(div().w(px(grp_gap)).flex_shrink_0().into_any_element());
            }
        }
        let mut grp_box = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(item_gap))
            .child(minimal_group_icon(&grp.cat, accent, icon_sz, multi_gpu))
            .children(items);
        if invisible_fps_slot {
            grp_box = grp_box.opacity(0.0);
        } else {
            prev_visible = true;
        }
        children.push(grp_box.into_any_element());
    }

    div()
        .h(px(strip_h))
        .flex()
        .flex_row()
        .items_center()
        .px(px((11.0 * scale).round()))
        .rounded(px(10.))
        .when(!pure, |d| {
            d.bg(card_bg).border_1().border_color(card_border)
        })
        .children(children)
}

/// Renders the modular Bento Desktop Monitor HUD.
pub(in crate::frontend) fn panel(
    drawn: &Drawn<'_>,
    _width: Option<f32>,
    p: &Palette,
    _window: &Window,
    _cx: &App,
) -> Div {
    let extras = drawn.extras;
    let pure = extras.is_some_and(|e| e.pure_transparent);
    let dark = effective_dark(extras, p);
    let shadow_col = (pure && extras.is_none_or(|e| e.text_shadow)).then(|| {
        if dark {
            hsla(0., 0., 0., 0.64)
        } else {
            hsla(0., 0., 1., 0.80)
        }
    });
    let scale = extras.map_or(1.0, |e| (e.font_scale_pct.clamp(65, 180) as f32) / 100.0);
    let is_minimal = extras.is_some_and(|e| e.minimal_mode);
    if is_minimal
        && extras.is_some_and(|e| e.minimal_form == crate::settings::MinimalLayoutForm::Strip)
    {
        return minimal_strip_panel(drawn, p, dark, pure, shadow_col, scale);
    }
    let all_modules = active_modules(extras);
    let (modules, shift_x, shift_y, hide_fps) = layout_modules(extras, all_modules);
    let (cell_w, cell_h, gap, pad, used_cols, used_rows) =
        grid_metrics(extras, &modules, shift_x, shift_y);

    let panel_w = used_cols as f32 * cell_w + (used_cols.saturating_sub(1)) as f32 * gap + pad * 2.;
    let panel_h = used_rows as f32 * cell_h + (used_rows.saturating_sub(1)) as f32 * gap + pad * 2.;

    let ink_hi = if dark {
        hsla(0., 0., 0.98, 0.99)
    } else {
        hsla(222. / 360., 0.32, 0.10, 0.98)
    };
    let ink_sub = if dark {
        if pure {
            hsla(215. / 360., 0.16, 0.88, 0.90)
        } else {
            hsla(215. / 360., 0.20, 0.80, 0.80)
        }
    } else if pure {
        hsla(218. / 360., 0.28, 0.18, 0.92)
    } else {
        hsla(215. / 360., 0.24, 0.28, 0.86)
    };
    let card_bg = if pure {
        hsla(0., 0., 0., 0.)
    } else if dark {
        hsla(222. / 360., 0.28, 0.17, 0.62)
    } else {
        hsla(0., 0., 1., 0.74)
    };
    let card_border = if pure {
        hsla(0., 0., 0., 0.)
    } else if dark {
        hsla(0., 0., 1., 0.10)
    } else {
        hsla(222. / 360., 0.25, 0.15, 0.10)
    };
    let grid_line = if dark {
        hsla(0., 0., 1., 0.11)
    } else {
        hsla(222. / 360., 0.25, 0.15, 0.12)
    };
    let warn_color = hsla(38. / 360., 0.95, 0.56, 1.0);
    let crit_color = hsla(354. / 360., 0.88, 0.62, 1.0);
    let value_color = move |lvl: Level, fallback: Hsla| match lvl {
        Level::Normal => fallback,
        Level::High => warn_color,
        Level::Critical => crit_color,
    };

    let mut root = div()
        .relative()
        .w(px(panel_w))
        .h(px(panel_h))
        .when(!pure, |d| d.rounded(px(12.)));

    for module in modules {
        if hide_fps && is_fps_only_module(module) {
            continue;
        }
        let mx = module.x.saturating_sub(shift_x);
        let my = module.y.saturating_sub(shift_y);
        let left = pad + mx as f32 * (cell_w + gap);
        let top = pad + my as f32 * (cell_h + gap);
        let mod_w = module.w as f32 * cell_w + (module.w.saturating_sub(1)) as f32 * gap;
        let mod_h = module.h as f32 * cell_h + (module.h.saturating_sub(1)) as f32 * gap;

        let card_shell = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(mod_w))
            .h(px(mod_h))
            .rounded(px(if is_minimal { 8. } else { 10. }))
            .when(!pure, |d| {
                d.bg(card_bg).border_1().border_color(card_border)
            })
            .overflow_hidden()
            .px(px(((if is_minimal { 5.0 } else { 7.0 }) * scale).round()))
            .py(px(((if is_minimal { 3.0 } else { 5.5 }) * scale).round()))
            .flex()
            .flex_col();

        let card = match &module.kind {
            DeskModuleKind::Group { cat, cols } => {
                let cols = (*cols).clamp(1, 4);
                let (accent, _) = cat_accent(cat, dark, extras);
                let title = cat_title(cat, extras);
                let hw = cat_hw_subtitle(cat, extras);
                let mut rows: Vec<(String, String, Level)> = Vec::new();
                let is_gpu_group = cat == "gpu" || parse_gpu_cat_index(cat).is_some();
                let gpu_target_idx = if is_gpu_group {
                    cat_gpu_index(cat, extras)
                } else {
                    None
                };
                let gpu_target_key = gpu_target_idx
                    .and_then(|i| extras.and_then(|e| e.gpu_devices.get(i)))
                    .map(|(k, _)| k.as_str());
                let gpu_target_is_main = extras.is_none_or(|e| {
                    gpu_target_key == Some(e.main_gpu_key.as_str()) || e.gpu_devices.len() <= 1
                });

                if cat.eq_ignore_ascii_case("fps") {
                    let default_fps = [
                        "fps".to_string(),
                        "fps_low".to_string(),
                        "fps_frametime".to_string(),
                        "fps_low_01".to_string(),
                        "fps_avg".to_string(),
                        "fps_api".to_string(),
                    ];
                    let order_slice: &[String] = extras
                        .map(|e| e.fps_order.as_slice())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&default_fps);
                    let mut seen_fps = BTreeSet::new();
                    for fk in order_slice
                        .iter()
                        .map(String::as_str)
                        .chain(default_fps.iter().map(String::as_str))
                    {
                        if !seen_fps.insert(fk) {
                            continue;
                        }
                        let rtss_on = extras.is_some_and(|e| e.rtss_connected);
                        let enabled = match fk {
                            "fps" => extras.map_or(true, |e| e.show_fps),
                            "fps_low" => extras.is_some_and(|e| e.show_low_fps),
                            "fps_frametime" => rtss_on && extras.is_some_and(|e| e.show_frametime),
                            "fps_low_01" => rtss_on && extras.is_some_and(|e| e.show_low_01_fps),
                            "fps_avg" => rtss_on && extras.is_some_and(|e| e.show_avg_fps),
                            "fps_api" => rtss_on && extras.is_some_and(|e| e.show_api),
                            _ => false,
                        };
                        if enabled {
                            let res = resolve_metric(fk, drawn);
                            rows.push((res.title, res.value_primary, res.level));
                        }
                    }
                } else {
                    for g in drawn.gauges {
                        let m_cat = cat_of_metric(g.reading.metric);
                        if is_gpu_group {
                            if m_cat != "gpu" {
                                continue;
                            }
                            let matches_gpu = match (g.reading.device.as_deref(), gpu_target_key) {
                                (Some(d), Some(tk)) => d == tk,
                                (None, _) => gpu_target_is_main,
                                _ => false,
                            };
                            if !matches_gpu {
                                continue;
                            }
                        } else if m_cat != cat.as_str() {
                            continue;
                        }
                        if let Some(ex) = extras
                            && !ex.checked_reading_keys.is_empty()
                            && !ex.checked_reading_keys.contains(&g.reading.text())
                        {
                            continue;
                        }
                        if matches!(g.reading.metric, Metric::Disk | Metric::Network) {
                            let (l1, l2) = if g.reading.metric == Metric::Disk {
                                (
                                    crate::frontend::theme::label("components.alcor.desk.read"),
                                    crate::frontend::theme::label("components.alcor.desk.write"),
                                )
                            } else {
                                (
                                    crate::frontend::theme::label("components.alcor.desk.download"),
                                    crate::frontend::theme::label("components.alcor.desk.upload"),
                                )
                            };
                            rows.push((
                                l1,
                                pair_part_text(g, 0),
                                alcor_view_logic::monitor_projection::pair_level(g, 0),
                            ));
                            rows.push((
                                l2,
                                pair_part_text(g, 1),
                                alcor_view_logic::monitor_projection::pair_level(g, 1),
                            ));
                        } else if g.reading.metric == Metric::Clock {
                            let show_sec = extras.is_some_and(|e| e.clock_show_seconds);
                            rows.push((
                                clean_metric_label(g.reading.metric),
                                alcor_core::monitors::local_clock_text(show_sec),
                                g.level,
                            ));
                        } else {
                            rows.push((
                                clean_metric_label(g.reading.metric),
                                single_gauge_value_text(g),
                                g.level,
                            ));
                        }
                    }
                }

                if is_minimal {
                    let multi_gpu = extras.is_some_and(|e| e.gpu_devices.len() > 1);
                    let unit_col = if dark {
                        hsla(215. / 360., 0.16, 0.86, 0.68)
                    } else {
                        hsla(218. / 360., 0.25, 0.24, 0.68)
                    };
                    let val_fs = (13.0 * scale).round();
                    let icon_sz = (15.0 * scale).round();
                    let mut min_cells: Vec<(Option<&'static str>, String, Level)> = Vec::new();
                    if cat.eq_ignore_ascii_case("fps") {
                        let default_fps = [
                            "fps".to_string(),
                            "fps_low".to_string(),
                            "fps_frametime".to_string(),
                            "fps_low_01".to_string(),
                            "fps_avg".to_string(),
                            "fps_api".to_string(),
                        ];
                        let order_slice: &[String] = extras
                            .map(|e| e.fps_order.as_slice())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&default_fps);
                        let mut seen_fps = BTreeSet::new();
                        for fk in order_slice
                            .iter()
                            .map(String::as_str)
                            .chain(default_fps.iter().map(String::as_str))
                        {
                            if !seen_fps.insert(fk) {
                                continue;
                            }
                            let rtss_on = extras.is_some_and(|e| e.rtss_connected);
                            let enabled = match fk {
                                "fps" => extras.map_or(true, |e| e.show_fps),
                                "fps_low" => extras.is_some_and(|e| e.show_low_fps),
                                "fps_frametime" => {
                                    rtss_on && extras.is_some_and(|e| e.show_frametime)
                                }
                                "fps_low_01" => {
                                    rtss_on && extras.is_some_and(|e| e.show_low_01_fps)
                                }
                                "fps_avg" => rtss_on && extras.is_some_and(|e| e.show_avg_fps),
                                "fps_api" => rtss_on && extras.is_some_and(|e| e.show_api),
                                _ => false,
                            };
                            if enabled {
                                let res = resolve_metric(fk, drawn);
                                let sym = match fk {
                                    "fps_low" => Some("↓"),
                                    "fps_low_01" => Some("⇊"),
                                    "fps_avg" => Some("≈"),
                                    _ => None,
                                };
                                min_cells.push((sym, res.value_primary, res.level));
                            }
                        }
                    } else {
                        for g in drawn.gauges {
                            let m_cat = cat_of_metric(g.reading.metric);
                            if is_gpu_group {
                                if m_cat != "gpu" {
                                    continue;
                                }
                                let matches_gpu =
                                    match (g.reading.device.as_deref(), gpu_target_key) {
                                        (Some(d), Some(tk)) => d == tk,
                                        (None, _) => gpu_target_is_main,
                                        _ => false,
                                    };
                                if !matches_gpu {
                                    continue;
                                }
                            } else if m_cat != cat.as_str() {
                                continue;
                            }
                            if let Some(ex) = extras
                                && !ex.checked_reading_keys.is_empty()
                                && !ex.checked_reading_keys.contains(&g.reading.text())
                            {
                                continue;
                            }
                            if matches!(g.reading.metric, Metric::Disk | Metric::Network) {
                                let (s0, s1) = if g.reading.metric == Metric::Disk {
                                    ("R", "W")
                                } else {
                                    ("↓", "↑")
                                };
                                min_cells.push((
                                    Some(s0),
                                    pair_part_text(g, 0),
                                    alcor_view_logic::monitor_projection::pair_level(g, 0),
                                ));
                                min_cells.push((
                                    Some(s1),
                                    pair_part_text(g, 1),
                                    alcor_view_logic::monitor_projection::pair_level(g, 1),
                                ));
                            } else if g.reading.metric == Metric::Clock {
                                let show_sec = extras.is_some_and(|e| e.clock_show_seconds);
                                min_cells.push((
                                    None,
                                    alcor_core::monitors::local_clock_text(show_sec),
                                    g.level,
                                ));
                            } else if g.reading.metric == Metric::GpuMemory {
                                min_cells.push((
                                    None,
                                    minimal_vram_text(g, gpu_target_idx, extras),
                                    g.level,
                                ));
                            } else if g.reading.metric == Metric::BatteryRemaining {
                                min_cells.push((Some("◷"), single_gauge_value_text(g), g.level));
                            } else if g.reading.metric == Metric::GpuHotspot {
                                min_cells.push((Some("▲"), single_gauge_value_text(g), g.level));
                            } else if g.reading.metric == Metric::GpuMemoryTemperature {
                                min_cells.push((Some("◆"), single_gauge_value_text(g), g.level));
                            } else {
                                min_cells.push((None, single_gauge_value_text(g), g.level));
                            }
                        }
                    }
                    let max_rows =
                        ((mod_h - 8.0 * scale) / (19.0 * scale)).floor().max(1.0) as usize;
                    let max_visible = max_rows.saturating_mul(cols as usize);
                    let cell_els: Vec<AnyElement> = if min_cells.is_empty() {
                        vec![
                            div()
                                .text_size(px(val_fs))
                                .text_color(ink_sub)
                                .child("--")
                                .into_any_element(),
                        ]
                    } else {
                        min_cells
                            .into_iter()
                            .take(max_visible)
                            .map(|(sym, val, lvl)| {
                                minimal_value_el(
                                    sym,
                                    &val,
                                    value_color(lvl, ink_hi),
                                    unit_col,
                                    val_fs,
                                    shadow_col,
                                )
                            })
                            .collect()
                    };
                    let val_grid = if cols > 1 {
                        div()
                            .flex_1()
                            .min_w_0()
                            .grid()
                            .grid_cols(cols as u16)
                            .gap_x(px((6.0 * scale).round()))
                            .gap_y(px((1.5 * scale).round()))
                            .children(cell_els)
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px((1.5 * scale).round()))
                            .children(cell_els)
                            .into_any_element()
                    };
                    card_shell
                        .flex_row()
                        .items_start()
                        .gap(px((5.0 * scale).round()))
                        .child(
                            div()
                                .w(px((16.0 * scale).round()))
                                .pt(px(2.))
                                .flex_shrink_0()
                                .flex()
                                .justify_center()
                                .child(minimal_group_icon(cat, accent, icon_sz, multi_gpu)),
                        )
                        .child(val_grid)
                } else {
                    let lbl_fs = (11.5 * scale).round();
                    let val_fs = (13.0 * scale).round();
                    let hdr_fs = (12.0 * scale).round();
                    let max_rows =
                        ((mod_h - 33.0 * scale) / (20.5 * scale)).floor().max(1.0) as usize;
                    let max_visible = max_rows.saturating_mul(cols as usize);
                    let row_els: Vec<AnyElement> = if rows.is_empty() {
                        vec![
                            div()
                                .text_size(px(lbl_fs))
                                .text_color(ink_sub)
                                .child("--")
                                .into_any_element(),
                        ]
                    } else {
                        rows.into_iter()
                            .take(max_visible)
                            .map(|(k, v, lvl)| {
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_baseline()
                                    .justify_between()
                                    .gap(px(if cols >= 3 { 4. } else { 6. }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_size(px(lbl_fs))
                                            .when(pure, |d| d.font_weight(FontWeight::MEDIUM))
                                            .child(desk_text(k, ink_sub, shadow_col)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(val_fs))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .flex_shrink_0()
                                            .child(desk_text(
                                                v,
                                                value_color(lvl, ink_hi),
                                                shadow_col,
                                            )),
                                    )
                                    .into_any_element()
                            })
                            .collect()
                    };

                    let rows_container = if cols > 1 {
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .child(
                                div()
                                    .w_full()
                                    .grid()
                                    .grid_cols(cols as u16)
                                    .gap_x(px((8.0 * scale).round()))
                                    .gap_y(px((2.0 * scale).round()))
                                    .children(row_els),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px((2.0 * scale).round()))
                            .children(row_els)
                            .into_any_element()
                    };

                    card_shell
                        .gap(px((3.0 * scale).round()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .min_w_0()
                                        .flex_shrink_0()
                                        .child(
                                            div()
                                                .size(px(7.))
                                                .rounded_full()
                                                .bg(accent)
                                                .flex_shrink_0(),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .text_size(px(hdr_fs))
                                                .font_weight(FontWeight::BOLD)
                                                .child(desk_text(title, ink_hi, shadow_col)),
                                        ),
                                )
                                .when(module.w >= 5 && !hw.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .min_w_0()
                                            .text_size(px((10.5 * scale).round()))
                                            .child(desk_text(hw, ink_sub, shadow_col)),
                                    )
                                }),
                        )
                        .child(rows_container)
                }
            }
            DeskModuleKind::Kpi { metric } => {
                let res = resolve_metric(metric, drawn);
                let (accent, _) = cat_accent(res.cat, dark, extras);
                let big_fs = (if module.h >= 3 { 24.0 } else { 18.5 } * scale).round();
                let hdr_fs = (11.5 * scale).round();
                if is_minimal {
                    let multi_gpu = extras.is_some_and(|e| e.gpu_devices.len() > 1);
                    let unit_col = if dark {
                        hsla(215. / 360., 0.16, 0.86, 0.68)
                    } else {
                        hsla(218. / 360., 0.25, 0.24, 0.68)
                    };
                    let icon_sz = (15.0 * scale).round();
                    let sym = match metric.as_str() {
                        "fps_low" => Some("↓"),
                        "fps_low_01" => Some("⇊"),
                        "fps_avg" => Some("≈"),
                        "batteryRemaining" => Some("◷"),
                        _ => None,
                    };
                    card_shell
                        .flex_row()
                        .items_center()
                        .gap(px((7.0 * scale).round()))
                        .child(minimal_group_icon(res.cat, accent, icon_sz, multi_gpu))
                        .child(minimal_value_el(
                            sym,
                            &res.value_primary,
                            value_color(res.level, ink_hi),
                            unit_col,
                            big_fs,
                            shadow_col,
                        ))
                } else {
                    card_shell
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .min_w_0()
                                .child(div().size(px(7.)).rounded_full().bg(accent).flex_shrink_0())
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(hdr_fs))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(desk_text(res.title, ink_sub, shadow_col)),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(big_fs))
                                .line_height(px(big_fs + 3.0))
                                .font_weight(FontWeight::BOLD)
                                .child(desk_text(
                                    res.value_primary,
                                    value_color(res.level, ink_hi),
                                    shadow_col,
                                )),
                        )
                        .when(module.h >= 3 && !res.subtitle.is_empty(), |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .text_size(px((10.5 * scale).round()))
                                    .child(desk_text(res.subtitle, ink_sub, shadow_col)),
                            )
                        })
                }
            }
            DeskModuleKind::Curve { metric } => {
                let res = resolve_metric(metric, drawn);
                let (primary_stroke, secondary_stroke) = cat_accent(res.cat, dark, extras);
                let primary_fill = primary_stroke.opacity(if dark { 0.22 } else { 0.16 });
                let is_large = module.w >= 6 && module.h >= 5;
                let hdr_fs = (11.5 * scale).round();
                let val_fs = (if is_large { 21.0 } else { 14.5 } * scale).round();
                let s1 = res.samples1;
                let s2 = res.samples2;
                let spike_high_frac = res.spike_high_frac;
                let spike_crit_frac = res.spike_crit_frac;
                let stroke2 = secondary_stroke.unwrap_or(primary_stroke);

                let chart_canvas = canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        if w <= 4.0 || h <= 6.0 {
                            return;
                        }
                        let x0 = f32::from(bounds.origin.x);
                        let y0 = f32::from(bounds.origin.y);

                        // Subtle horizontal guide lines + baseline
                        for frac in [0.33f32, 0.66f32] {
                            let gy = y0 + h * frac;
                            window.paint_quad(fill(
                                Bounds::new(point(px(x0), px(gy)), size(px(w), px(1.0))),
                                grid_line,
                            ));
                        }
                        window.paint_quad(fill(
                            Bounds::new(point(px(x0), px(y0 + h - 1.0)), size(px(w), px(1.0))),
                            grid_line,
                        ));

                        // Skip GPU path tessellation & ugly flat bottom bar when no live samples exist.
                        if s1.len() >= 2 && s1.iter().any(|&v| v > 0.0005) {
                            let n = s1.len();
                            let stroke_w = if is_large { 2.2 } else { 1.8 };
                            let mut fill_path = PathBuilder::fill();
                            fill_path.move_to(point(px(x0), px(y0 + h)));
                            let mut stroke_path = PathBuilder::stroke(px(stroke_w));
                            let mut pts: Vec<(Point<Pixels>, f32)> = Vec::with_capacity(n);
                            for (i, &frac_y) in s1.iter().enumerate() {
                                let fx = i as f32 / (n - 1) as f32;
                                let px_x = x0 + fx * w;
                                let px_y = y0 + h - frac_y.clamp(0.0, 1.0) * (h - 4.0) - 2.0;
                                let pt = point(px(px_x), px(px_y));
                                pts.push((pt, frac_y));
                                fill_path.line_to(pt);
                                if i == 0 {
                                    stroke_path.move_to(pt);
                                } else {
                                    stroke_path.line_to(pt);
                                }
                            }
                            fill_path.line_to(point(px(x0 + w), px(y0 + h)));
                            fill_path.close();
                            if let Ok(built) = fill_path.build() {
                                window.paint_path(built, primary_fill);
                            }
                            if let Ok(built) = stroke_path.build() {
                                window.paint_path(built, primary_stroke);
                            }

                            // Highlight frametime stutter spikes over warning (amber) / critical (red) thresholds
                            if spike_high_frac.is_some() || spike_crit_frac.is_some() {
                                let amber = hsla(38. / 360., 0.92, 0.52, 1.0);
                                let red = hsla(0., 0.86, 0.58, 1.0);
                                let mut hi_path = PathBuilder::stroke(px(stroke_w + 0.5));
                                let mut cr_path = PathBuilder::stroke(px(stroke_w + 0.8));
                                let mut has_hi = false;
                                let mut has_cr = false;
                                for seg in pts.windows(2) {
                                    let ((p0, v0), (p1, v1)) = (seg[0], seg[1]);
                                    let peak_v = v0.max(v1);
                                    if spike_crit_frac.is_some_and(|c| peak_v >= c) {
                                        cr_path.move_to(p0);
                                        cr_path.line_to(p1);
                                        has_cr = true;
                                    } else if spike_high_frac.is_some_and(|hi| peak_v >= hi) {
                                        hi_path.move_to(p0);
                                        hi_path.line_to(p1);
                                        has_hi = true;
                                    }
                                }
                                if has_hi && let Ok(built) = hi_path.build() {
                                    window.paint_path(built, amber);
                                }
                                if has_cr && let Ok(built) = cr_path.build() {
                                    window.paint_path(built, red);
                                }
                                // Crisp spike peak dots at points crossing thresholds
                                for &(pt, v) in &pts {
                                    let dot_col = if spike_crit_frac.is_some_and(|c| v >= c) {
                                        Some(red)
                                    } else if spike_high_frac.is_some_and(|hi| v >= hi) {
                                        Some(amber)
                                    } else {
                                        None
                                    };
                                    if let Some(col) = dot_col {
                                        let r = if is_large { 2.5 } else { 2.0 };
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(pt.x - px(r), pt.y - px(r)),
                                                size(px(r * 2.0), px(r * 2.0)),
                                            ),
                                            col,
                                        ));
                                    }
                                }
                            }
                        }

                        // Secondary series (Disk Write / Network Upload)
                        if let Some(ref s2_vals) = s2
                            && s2_vals.len() >= 2
                        {
                            let n2 = s2_vals.len();
                            let mut stroke2_path = PathBuilder::stroke(px(1.6));
                            for (i, &frac_y) in s2_vals.iter().enumerate() {
                                let fx = i as f32 / (n2 - 1) as f32;
                                let px_x = x0 + fx * w;
                                let px_y = y0 + h - frac_y.clamp(0.0, 1.0) * (h - 4.0) - 2.0;
                                let pt = point(px(px_x), px(px_y));
                                if i == 0 {
                                    stroke2_path.move_to(pt);
                                } else {
                                    stroke2_path.line_to(pt);
                                }
                            }
                            if let Ok(built) = stroke2_path.build() {
                                window.paint_path(built, stroke2);
                            }
                        }
                    },
                )
                .w_full()
                .flex_1()
                .min_h(px(24.));

                let val_row: AnyElement = if let Some((v1, v2)) = res.value_secondary {
                    let val_col = value_color(res.level, ink_hi);
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_baseline()
                        .gap(px(5.))
                        .text_size(px(val_fs))
                        .line_height(px(val_fs + 3.0))
                        .font_weight(FontWeight::BOLD)
                        .child(desk_text(v1, val_col, shadow_col))
                        .child(desk_text("/".into(), ink_sub, shadow_col))
                        .child(desk_text(v2, val_col, shadow_col))
                        .into_any_element()
                } else {
                    div()
                        .flex_shrink_0()
                        .text_size(px(val_fs))
                        .line_height(px(val_fs + 3.0))
                        .font_weight(FontWeight::BOLD)
                        .child(desk_text(
                            res.value_primary.clone(),
                            value_color(res.level, ink_hi),
                            shadow_col,
                        ))
                        .into_any_element()
                };

                if is_minimal {
                    let multi_gpu = extras.is_some_and(|e| e.gpu_devices.len() > 1);
                    let unit_col = if dark {
                        hsla(215. / 360., 0.16, 0.86, 0.68)
                    } else {
                        hsla(218. / 360., 0.25, 0.24, 0.68)
                    };
                    let icon_sz = (14.0 * scale).round();
                    let sym = match metric.as_str() {
                        "fps_low" => Some("↓"),
                        "fps_low_01" => Some("⇊"),
                        "fps_avg" => Some("≈"),
                        _ => None,
                    };
                    card_shell
                        .gap(px(3.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.))
                                .child(minimal_group_icon(
                                    res.cat,
                                    primary_stroke,
                                    icon_sz,
                                    multi_gpu,
                                ))
                                .child(minimal_value_el(
                                    sym,
                                    &res.value_primary,
                                    value_color(res.level, ink_hi),
                                    unit_col,
                                    val_fs,
                                    shadow_col,
                                )),
                        )
                        .child(chart_canvas)
                } else {
                    card_shell
                        .gap(px(3.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_baseline()
                                .justify_between()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .size(px(7.))
                                                .rounded_full()
                                                .bg(primary_stroke)
                                                .flex_shrink_0(),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .text_size(px(hdr_fs))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(desk_text(res.title, ink_sub, shadow_col)),
                                        ),
                                )
                                .when(!res.y_max_label.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .text_size(px((10.5 * scale).round()))
                                            .flex_shrink_0()
                                            .child(desk_text(res.y_max_label, ink_sub, shadow_col)),
                                    )
                                }),
                        )
                        .child(val_row)
                        .when(is_large && !res.subtitle.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px((11.0 * scale).round()))
                                    .child(desk_text(res.subtitle, ink_sub, shadow_col)),
                            )
                        })
                        .child(chart_canvas)
                        .when(is_large, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px((10.5 * scale).round()))
                                    .child(desk_text(
                                        crate::frontend::theme::label(
                                            "components.alcor.desk.window60s",
                                        ),
                                        ink_sub,
                                        shadow_col,
                                    ))
                                    .child(desk_text("0".into(), ink_sub, shadow_col)),
                            )
                        })
                }
            }
        };

        root = root.child(card);
    }

    root
}
