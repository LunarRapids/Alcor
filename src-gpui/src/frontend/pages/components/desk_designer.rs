//! Dedicated interactive GPUI Bento Layout Designer panel for the Desktop Monitor.
//! Opens anytime (temporarily pausing the floating window while open) and saves layout,
//! per-group metric selections, and within-group ordering atomically.

use super::*;
use crate::settings::{
    DESK_GRID_COLS, DESK_GRID_MAX_COLS, DESK_GRID_MAX_H, DESK_GRID_MAX_ROWS, DESK_GRID_MAX_W,
    DESK_MAX_MODULES, DeskModule, DeskModuleKind, MinimalLayoutForm, MinimalStripGroup,
    compact_desk_top_rows, default_minimal_strip_groups, desk_group_min_size,
    desk_template_modules, enforce_desk_group_min_sizes, find_free_desk_slot,
    resolve_desk_collisions, sanitize_desk_modules,
};
use gpui_kit::base::ElementExt;
use gpui_kit::gpui::{MouseMoveEvent, MouseUpEvent, PathBuilder, ScrollEvent, deferred};

fn set_designer_dirty(dirty: bool) {
    crate::shell::set_desk_designer_dirty(dirty);
}

const D_CELL_W: f32 = 44.;
const D_CELL_H: f32 = 28.;
const D_GAP: f32 = 5.;
const D_PAD: f32 = 10.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum DesignerPaletteTab {
    Curve,
    Group,
    Kpi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesignerDragMode {
    Move,
    Resize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesignerPending {
    CloseOnly,
    Page(Page),
    WindowClose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesignerItemBlock {
    AlreadyAdded,
    UncheckedGroup,
    NeedsRtss,
    NeedsKernelSensors,
    NoBattery,
    CanvasFull,
}

impl DesignerItemBlock {
    fn badge_text(self) -> String {
        match self {
            Self::AlreadyAdded => label("components.alcor.designer.badgeAdded"),
            Self::UncheckedGroup => label("components.alcor.designer.badgeUnchecked"),
            Self::NeedsRtss => label("components.alcor.designer.badgeNeedsRtss"),
            Self::NeedsKernelSensors => label("components.alcor.designer.badgeNeedsKernel"),
            Self::NoBattery => label("components.alcor.designer.badgeNoBattery"),
            Self::CanvasFull => label("components.alcor.designer.badgeFull"),
        }
    }

    fn hover_tip(self) -> String {
        match self {
            Self::AlreadyAdded => label("components.alcor.designer.tipAdded"),
            Self::UncheckedGroup => label("components.alcor.designer.tipUnchecked"),
            Self::NeedsRtss => label("components.alcor.designer.tipNeedsRtss"),
            Self::NeedsKernelSensors => label("components.alcor.designer.tipNeedsKernel"),
            Self::NoBattery => label("components.alcor.designer.tipNoBattery"),
            Self::CanvasFull => label("components.alcor.designer.tipFull"),
        }
    }
}

#[derive(Clone, Debug)]
struct DesignerDrag {
    mod_id: String,
    mode: DesignerDragMode,
    is_touch: bool,
    start_pointer: Point<Pixels>,
    start_scroll: Point<Pixels>,
    orig_x: u8,
    orig_y: u8,
    orig_w: u8,
    orig_h: u8,
    min_w: u8,
    min_h: u8,
    target_x: u8,
    target_y: u8,
    target_w: u8,
    target_h: u8,
    delta_x: f32,
    delta_y: f32,
}

fn is_fps_desk_module(m: &DeskModule) -> bool {
    matches!(
        &m.kind,
        DeskModuleKind::Group { cat, .. } if cat.eq_ignore_ascii_case("fps")
    ) || matches!(
        &m.kind,
        DeskModuleKind::Curve { metric } | DeskModuleKind::Kpi { metric }
            if metric.eq_ignore_ascii_case("fps")
                || metric.eq_ignore_ascii_case("fps_1p_low")
                || metric.eq_ignore_ascii_case("fps_01p_low")
                || metric.eq_ignore_ascii_case("fps_avg")
                || metric.eq_ignore_ascii_case("frametime")
                || metric.eq_ignore_ascii_case("rtss_api")
    )
}

#[derive(Clone)]
struct StripGroupLiveDrag {
    idx: usize,
    cat: String,
    title: String,
    start_y: f32,
    offset_y: f32,
    fixed_left: f32,
    width: f32,
    height: f32,
    cur_y: f32,
    active: bool,
    snapshot_before: DeskDesignerSnapshot,
}

fn strip_cat_display(cat: &str) -> String {
    if let Some(idx_str) = cat.strip_prefix("gpu:") {
        format!("GPU {idx_str}")
    } else {
        match cat {
            "fps" => label("components.metrics.fpsGroup"),
            other => label(&format!("components.metrics.group.{other}")),
        }
    }
}

#[derive(Clone)]
struct StripMetricLiveDrag {
    group_idx: usize,
    cat: String,
    metric_idx: usize,
    metric_key: String,
    metric_label: String,
    start_y: f32,
    offset_y: f32,
    fixed_left: f32,
    width: f32,
    height: f32,
    cur_y: f32,
    active: bool,
    multi_gpu: bool,
    snapshot_before: DeskDesignerSnapshot,
}

fn strip_cat_icon_name(cat: &str) -> &'static str {
    let base = if cat.starts_with("gpu:") { "gpu" } else { cat };
    match base {
        "cpu" => "CpuIcon",
        "gpu" => "GpuIcon",
        "memory" => "MemoryIcon",
        "disk" => "DiskIcon",
        "network" => "NetworkIcon",
        "fps" => "GaugeIcon",
        "board" => "GaugeIcon",
        "battery" => "BatteryIcon",
        "time" | "other" => "ClockIcon",
        _ => "TimerIcon",
    }
}

/// Formats a real live local reading from the latest hardware snapshot, falling back
/// smoothly to a clean sample value only when that sensor/reading is unavailable.
pub(super) fn live_metric_reading(
    snap: Option<&alcor_core::Snapshot>,
    mk: &str,
    clock_sec: bool,
) -> String {
    let base = mk.split_once(':').map_or(mk, |(b, _)| b);
    let dev_idx: usize = mk
        .split_once(':')
        .and_then(|(_, rest)| rest.parse().ok())
        .unwrap_or(0);
    if base.eq_ignore_ascii_case("clock") {
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(now_s) {
            let off = time::UtcOffset::local_offset_at(dt).unwrap_or(time::UtcOffset::UTC);
            let l = dt.to_offset(off);
            return if clock_sec {
                format!("{:02}:{:02}:{:02}", l.hour(), l.minute(), l.second())
            } else {
                format!("{:02}:{:02}", l.hour(), l.minute())
            };
        }
    }
    if let Some(s) = snap {
        let hw = &s.hardware;
        let sys = &s.system;
        match base {
            "cpu" => return format!("{:.0}%", sys.cpu.clamp(0.0, 100.0)),
            "cpuTemperature" => {
                if let Some(t) = hw
                    .cpu_sensors
                    .as_ref()
                    .and_then(|cs| cs.package_celsius.or(cs.control_celsius))
                {
                    return format!("{:.0} °C", t);
                }
            }
            "cpuClock" => {
                if let Some(mhz) = hw.cpu_mhz.filter(|&c| c > 0) {
                    return format!("{:.2} GHz", mhz as f64 / 1000.0);
                }
            }
            "cpuPower" => {
                if let Some(w) = hw
                    .cpu_sensors
                    .as_ref()
                    .and_then(|cs| cs.package_watts)
                    .or(hw.power.package)
                {
                    return format!("{:.0} W", w);
                }
            }
            "memory" => {
                if sys.mem_total > 0 {
                    let pct = (sys.mem_used as f64 / sys.mem_total as f64) * 100.0;
                    return format!("{:.0}%", pct.clamp(0.0, 100.0));
                }
            }
            "memoryUsed" => {
                if sys.mem_used > 0 {
                    return format!("{:.1} GB", sys.mem_used as f64 / (1024.0 * 1024.0 * 1024.0));
                }
            }
            "memoryTemperature" => {
                if let Some(t) = hw
                    .memory_sensors
                    .as_ref()
                    .and_then(|ms| ms.hottest_celsius())
                {
                    return format!("{:.0} °C", t);
                }
            }
            "gpu"
            | "gpuTemperature"
            | "gpuHotspot"
            | "gpuMemoryTemperature"
            | "gpuMemory"
            | "gpuClock"
            | "gpuPower"
            | "gpuFan" => {
                if let Some(g) = hw.gpus.get(dev_idx).or_else(|| hw.gpus.first()) {
                    match base {
                        "gpu" => return format!("{:.0}%", g.util.clamp(0.0, 100.0)),
                        "gpuTemperature" => {
                            if let Some(t) = g.temperature {
                                return format!("{:.0} °C", t);
                            }
                        }
                        "gpuHotspot" => {
                            if let Some(t) = g.details.as_deref().and_then(|d| d.hotspot_c) {
                                return format!("▲ {:.0} °C", t);
                            }
                        }
                        "gpuMemoryTemperature" => {
                            if let Some(t) = g.details.as_deref().and_then(|d| d.memory_c) {
                                return format!("◆ {:.0} °C", t);
                            }
                        }
                        "gpuMemory" => {
                            if g.dedicated_used > 0 {
                                return format!(
                                    "{:.1} GB",
                                    g.dedicated_used as f64 / (1024.0 * 1024.0 * 1024.0)
                                );
                            }
                        }
                        "gpuClock" => {
                            if let Some(c) = g.clock_mhz.filter(|&c| c > 0.0) {
                                return format!("{:.0} MHz", c);
                            }
                        }
                        "gpuPower" => {
                            if let Some(w) = g.board_power.filter(|&w| w.is_finite() && w >= 0.0) {
                                return format!("{:.0} W", w);
                            }
                        }
                        "gpuFan" => {
                            if let Some(rpm) = g.fan_rpm.filter(|&r| r > 0) {
                                return format!("{rpm} RPM");
                            }
                        }
                        _ => {}
                    }
                }
            }
            "disk" => {
                let r: u64 = hw.disks.iter().filter_map(|d| d.read).sum();
                let w: u64 = hw.disks.iter().filter_map(|d| d.write).sum();
                return format!(
                    "R {:.0} W {:.0} MB/s",
                    r as f64 / 1_000_000.0,
                    w as f64 / 1_000_000.0
                );
            }
            "diskActive" => {
                let act = hw
                    .disks
                    .iter()
                    .filter_map(|d| d.active)
                    .fold(0.0f32, f32::max);
                return format!("{:.0}%", act.clamp(0.0, 100.0));
            }
            "diskTemperature" => {
                if let Some(t) = hw
                    .disks
                    .iter()
                    .filter_map(|d| d.temperature)
                    .fold(None, |acc: Option<f32>, v| {
                        Some(acc.map_or(v, |a| a.max(v)))
                    })
                {
                    return format!("{:.0} °C", t);
                }
            }
            "network" => {
                let rx: u64 = hw.nics.iter().map(|n| n.rx).sum();
                let tx: u64 = hw.nics.iter().map(|n| n.tx).sum();
                return format!(
                    "↓ {:.1} ↑ {:.1} MB/s",
                    rx as f64 / 1_000_000.0,
                    tx as f64 / 1_000_000.0
                );
            }
            "boardFan" => {
                if let Some(rpm) = hw.cpu_sensors.as_ref().and_then(|cs| {
                    cs.board_fans
                        .iter()
                        .map(|f| f.rpm)
                        .filter(|&r| r.is_finite() && r > 0.0)
                        .reduce(f32::max)
                }) {
                    return format!("{:.0} RPM", rpm);
                }
            }
            "battery" => {
                if let Some(b) = hw.batteries.first() {
                    return format!("{:.0}%", b.percent);
                }
            }
            "batteryPower" => {
                if let Some(mw) = hw.batteries.first().and_then(|b| b.rate) {
                    return format!("{:.1} W", mw as f64 / 1000.0);
                }
            }
            "batteryRemaining" => {
                if let Some(secs) = hw
                    .batteries
                    .first()
                    .and_then(|b| b.remaining)
                    .filter(|&v| v > 0)
                {
                    return format!("◷ {}:{:02}", secs / 3600, (secs % 3600) / 60);
                }
            }
            _ => {}
        }
    }
    strip_metric_sample(base, clock_sec).to_owned()
}

fn strip_metric_sample(mk: &str, clock_sec: bool) -> &'static str {
    match mk {
        "cpu" => "38%",
        "cpuTemperature" => "54 °C",
        "cpuClock" => "4.85 GHz",
        "cpuPower" => "46 W",
        "gpu" => "76%",
        "gpuTemperature" => "61 °C",
        "gpuHotspot" => "▲ 74 °C",
        "gpuMemoryTemperature" => "◆ 68 °C",
        "gpuMemory" => "9.4 GB",
        "gpuClock" => "2580 MHz",
        "gpuPower" => "240 W",
        "gpuFan" => "1450 RPM",
        "memory" => "50%",
        "memoryUsed" => "15.8 GB",
        "memoryTemperature" => "42 °C",
        "disk" => "R 120 W 45 MB/s",
        "diskActive" => "8%",
        "diskTemperature" => "42 °C",
        "network" => "↓ 12.4 ↑ 1.8 MB/s",
        "clock" => {
            if clock_sec {
                "14:32:08"
            } else {
                "14:32"
            }
        }
        "boardFan" => "1200 RPM",
        "fps" => "142 FPS",
        "fps_low" => "↓ 118 FPS",
        "fps_frametime" => "7.0 ms",
        "fps_low_01" => "⇊ 96 FPS",
        "fps_avg" => "≈ 139 FPS",
        "fps_api" => "DX12",
        "battery" => "84%",
        "batteryPower" => "-16.4 W",
        "batteryRemaining" => "◷ 2:31",
        _ => "--",
    }
}

#[derive(Clone, PartialEq)]
struct DeskDesignerSnapshot {
    modules: Vec<DeskModule>,
    metrics: Vec<Reading>,
    order: Vec<Metric>,
    show_fps: bool,
    show_low_fps: bool,
    rtss_frametime: bool,
    rtss_low_01: bool,
    rtss_avg: bool,
    rtss_api: bool,
    fps_order: Vec<String>,
    minimal_mode: bool,
    minimal_form: MinimalLayoutForm,
    strip_groups: Vec<MinimalStripGroup>,
    strip_separator: bool,
    clock_show_seconds: bool,
}

const DESIGNER_ALL_FPS: [&str; 6] = [
    "fps",
    "fps_low",
    "fps_frametime",
    "fps_low_01",
    "fps_avg",
    "fps_api",
];

fn normalize_fps_order(saved: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(DESIGNER_ALL_FPS.len());
    for k in saved {
        if DESIGNER_ALL_FPS.contains(&k.as_str()) && !out.contains(k) {
            out.push(k.clone());
        }
    }
    for &k in &DESIGNER_ALL_FPS {
        if !out.iter().any(|x| x == k) {
            out.push(k.to_owned());
        }
    }
    out
}

fn fps_metric_is_rtss_only(key: &str) -> bool {
    matches!(key, "fps_frametime" | "fps_low_01" | "fps_avg" | "fps_api")
}

fn fps_metric_label(key: &str) -> String {
    match key {
        "fps_low" => "1% Low".into(),
        "fps_frametime" => label("components.metrics.fpsFrametime"),
        "fps_low_01" => "0.1% Low".into(),
        "fps_avg" => label("components.metrics.fpsAvg"),
        "fps_api" => label("components.metrics.fpsApi"),
        _ => label("components.metrics.fpsLive"),
    }
}

#[allow(clippy::too_many_arguments)]
fn count_group_rows(
    cat: &str,
    metrics: &[Reading],
    show_fps: bool,
    show_low_fps: bool,
    rtss_live: bool,
    rtss_frametime: bool,
    rtss_low_01: bool,
    rtss_avg: bool,
    rtss_api: bool,
    gpu_keys: &[String],
    main_gpu_key: &str,
) -> usize {
    if cat.eq_ignore_ascii_case("fps") {
        let mut n = 0usize;
        if show_fps {
            n += 1;
        }
        if show_low_fps {
            n += 1;
        }
        if rtss_live {
            if rtss_frametime {
                n += 1;
            }
            if rtss_low_01 {
                n += 1;
            }
            if rtss_avg {
                n += 1;
            }
            if rtss_api {
                n += 1;
            }
        }
        return n.max(1);
    }
    if cat == "gpu" || cat.starts_with("gpu:") {
        let target_idx: Option<usize> = if let Some(idx_str) = cat.strip_prefix("gpu:") {
            idx_str.parse::<usize>().ok()
        } else {
            gpu_keys
                .iter()
                .position(|k| k == main_gpu_key)
                .or((!gpu_keys.is_empty()).then_some(0))
        };
        let target_key = target_idx.and_then(|i| gpu_keys.get(i));
        let target_is_main = target_key.is_some_and(|k| k == main_gpu_key) || gpu_keys.len() <= 1;
        let mut n = 0usize;
        for r in metrics {
            if device_kind(r.metric) != Some("gpu") {
                continue;
            }
            let matches = match (&r.device, target_key) {
                (Some(d), Some(tk)) => d == tk,
                (None, _) => target_is_main,
                _ => false,
            };
            if matches {
                n += 1;
            }
        }
        return n.max(1);
    }
    let mut n = 0usize;
    for r in metrics {
        let c = match r.metric {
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
        };
        if c == cat {
            n += if matches!(r.metric, Metric::Disk | Metric::Network) {
                2
            } else {
                1
            };
        }
    }
    n.max(1)
}

fn desk_arranged(order: &[Metric]) -> Vec<alcor_view_logic::monitor_projection::Kind> {
    let mut kinds = arranged(order);
    if !kinds.iter().any(|k| k.key == "time") {
        let insert_at = kinds
            .iter()
            .position(|k| k.key == "other")
            .unwrap_or(kinds.len());
        kinds.insert(
            insert_at,
            alcor_view_logic::monitor_projection::Kind {
                key: "time",
                metrics: vec![Metric::Clock],
            },
        );
    }
    kinds
}

fn move_metric_within_kind(
    order: &mut Vec<Metric>,
    kind_key: &str,
    metric: Metric,
    delta: isize,
) -> bool {
    let mut kinds = desk_arranged(order);
    let Some(kind) = kinds.iter_mut().find(|k| k.key == kind_key) else {
        return false;
    };
    let Some(pos) = kind.metrics.iter().position(|m| *m == metric) else {
        return false;
    };
    let next = pos as isize + delta;
    if next < 0 || (next as usize) >= kind.metrics.len() {
        return false;
    }
    kind.metrics.swap(pos, next as usize);
    *order = kinds.into_iter().flat_map(|k| k.metrics).collect();
    true
}

type StripTileBounds = std::rc::Rc<std::cell::RefCell<Vec<(usize, gpui::Bounds<Pixels>)>>>;
type StripMetricBounds = std::rc::Rc<std::cell::RefCell<Vec<(usize, usize, gpui::Bounds<Pixels>)>>>;

#[derive(Clone)]
pub(in crate::frontend) struct DeskDesignerState {
    pub modules: Vec<DeskModule>,
    /// Saved FPS modules hidden while Game Features are off; only re-preserved
    /// on save if the user left the layout untouched (or reset to default).
    hidden_fps_modules: Vec<DeskModule>,
    hidden_fps_modules_anchor: Option<Vec<DeskModule>>,
    /// Saved FPS strip group hidden while Game Features are off; only re-preserved
    /// on save if the user left strip groups untouched (or reset to default).
    hidden_fps_strip_group: Option<MinimalStripGroup>,
    hidden_fps_strip_anchor: Option<Vec<MinimalStripGroup>>,
    show_fps_modules: bool,
    pub(in crate::frontend) draft_metrics: Vec<Reading>,
    pub(in crate::frontend) draft_order: Vec<Metric>,
    pub(in crate::frontend) draft_show_fps: bool,
    pub(in crate::frontend) draft_show_low_fps: bool,
    pub(in crate::frontend) draft_rtss_frametime: bool,
    pub(in crate::frontend) draft_rtss_low_01: bool,
    pub(in crate::frontend) draft_rtss_avg: bool,
    pub(in crate::frontend) draft_rtss_api: bool,
    pub(in crate::frontend) draft_fps_order: Vec<String>,
    expanded_group: Option<String>,
    collapsed_palette_cats: std::collections::HashSet<String>,
    gpu_keys: Vec<String>,
    main_gpu_key: String,
    initial: DeskDesignerSnapshot,
    undo_stack: Vec<DeskDesignerSnapshot>,
    redo_stack: Vec<DeskDesignerSnapshot>,
    pub palette_tab: DesignerPaletteTab,
    drag: Option<DesignerDrag>,
    next_id: usize,
    confirm_discard: bool,
    pending: Option<DesignerPending>,
    save_as_open: bool,
    save_as_input: Option<Entity<InputState>>,
    save_as_error: Option<String>,
    editing_preset_name: String,
    active_preset_id: String,
    canvas_scroll: ScrollHandle,
    palette_scroll: ScrollHandle,
    strip_preview_scroll: ScrollHandle,
    strip_list_scroll: ScrollHandle,
    /// Canvas zoom factor (`0.5..=1.5`, default `1.0`).
    zoom: f32,
    /// True when opened while Desktop Monitor is in Minimal Mode.
    pub(in crate::frontend) minimal_mode: bool,
    pub(in crate::frontend) minimal_form: MinimalLayoutForm,
    pub(in crate::frontend) strip_groups: Vec<MinimalStripGroup>,
    pub(in crate::frontend) strip_separator: bool,
    pub(in crate::frontend) draft_clock_show_seconds: bool,
    strip_selected_idx: usize,
    strip_expanded_cat: Option<String>,
    strip_tile_bounds: StripTileBounds,
    strip_metric_bounds: StripMetricBounds,
    strip_group_drag: Option<StripGroupLiveDrag>,
    strip_metric_drag: Option<StripMetricLiveDrag>,
    embedded_origin: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    live_rev: std::cell::Cell<u64>,
    last_synced_rev: u64,
}

impl DeskDesignerState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        initial_mods: &[DeskModule],
        draft_metrics: Vec<Reading>,
        draft_order: Vec<Metric>,
        draft_show_fps: bool,
        draft_show_low_fps: bool,
        draft_rtss_frametime: bool,
        draft_rtss_low_01: bool,
        draft_rtss_avg: bool,
        draft_rtss_api: bool,
        draft_fps_order: Vec<String>,
        editing_preset_name: String,
        active_preset_id: String,
        rtss_live: bool,
        gpu_keys: Vec<String>,
        main_gpu_key: String,
        minimal_mode: bool,
        minimal_form: MinimalLayoutForm,
        strip_groups: Vec<MinimalStripGroup>,
        strip_separator: bool,
        draft_clock_show_seconds: bool,
        show_fps_modules: bool,
    ) -> Self {
        let from_saved = !initial_mods.is_empty();
        let mut modules = if from_saved {
            initial_mods.to_vec()
        } else {
            desk_template_modules("classic")
        };
        let main_gpu_idx = gpu_keys
            .iter()
            .position(|k| k == &main_gpu_key)
            .unwrap_or(0);
        // On multi-GPU machines, normalize legacy single `"gpu"` group modules to `"gpu:<main_idx>"`
        // before snapshotting `initial` so every GPU occupies its own independent tile cleanly.
        if gpu_keys.len() > 1 {
            let target = format!("gpu:{main_gpu_idx}");
            let already_has_target = modules
                .iter()
                .any(|m| matches!(&m.kind, DeskModuleKind::Group { cat, .. } if cat == &target));
            for m in &mut modules {
                if let DeskModuleKind::Group { cat, .. } = &mut m.kind
                    && cat == "gpu"
                    && !already_has_target
                {
                    *cat = target.clone();
                }
            }
        } else {
            // On single-GPU machines, normalize `"gpu:0"` -> `"gpu"` so palette doesn't offer duplicate "+ GPU".
            let already_has_gpu = modules.iter().any(|m| {
                matches!(&m.kind, DeskModuleKind::Group { cat, .. } if cat.eq_ignore_ascii_case("gpu"))
            });
            for m in &mut modules {
                if let DeskModuleKind::Group { cat, .. } = &mut m.kind
                    && cat.eq_ignore_ascii_case("gpu:0")
                    && !already_has_gpu
                {
                    *cat = "gpu".into();
                }
            }
        }
        sanitize_desk_modules(&mut modules);
        let mut hidden_fps_modules = Vec::new();
        if !show_fps_modules {
            let mut visible = Vec::with_capacity(modules.len());
            for m in modules {
                if is_fps_desk_module(&m) {
                    hidden_fps_modules.push(m);
                } else {
                    visible.push(m);
                }
            }
            modules = visible;
        }
        enforce_desk_group_min_sizes(&mut modules, |cat| {
            count_group_rows(
                cat,
                &draft_metrics,
                draft_show_fps,
                draft_show_low_fps,
                rtss_live,
                draft_rtss_frametime,
                draft_rtss_low_01,
                draft_rtss_avg,
                draft_rtss_api,
                &gpu_keys,
                &main_gpu_key,
            )
        });
        let hidden_fps_modules_anchor = (!hidden_fps_modules.is_empty()).then(|| modules.clone());
        let draft_fps_order = normalize_fps_order(&draft_fps_order);
        let next_id = modules.len() + 10;
        let mut strip_groups = if strip_groups.is_empty() {
            default_minimal_strip_groups()
        } else {
            strip_groups
        };
        // Upgrade legacy strip entries: move clock out of "other" into standalone "time",
        // and prune any removed legacy metric keys.
        for g in &mut strip_groups {
            g.metrics.retain(|m| m != "networkPing");
            if g.cat.eq_ignore_ascii_case("other") && g.metrics.iter().any(|m| m == "clock") {
                g.cat = "time".into();
            }
        }
        strip_groups.retain(|g| !g.metrics.is_empty());
        if strip_groups.is_empty() {
            strip_groups = default_minimal_strip_groups();
        }
        if gpu_keys.len() > 1 {
            let target = format!("gpu:{main_gpu_idx}");
            let has_target = strip_groups.iter().any(|g| g.cat == target);
            for g in &mut strip_groups {
                if g.cat.eq_ignore_ascii_case("gpu") && !has_target {
                    g.cat = target.clone();
                }
            }
        } else {
            let has_gpu = strip_groups
                .iter()
                .any(|g| g.cat.eq_ignore_ascii_case("gpu"));
            for g in &mut strip_groups {
                if g.cat.eq_ignore_ascii_case("gpu:0") && !has_gpu {
                    g.cat = "gpu".into();
                }
            }
        }
        let mut hidden_fps_strip_group = None;
        if !show_fps_modules {
            let mut visible_strip = Vec::with_capacity(strip_groups.len());
            for g in strip_groups {
                if g.cat.eq_ignore_ascii_case("fps") {
                    hidden_fps_strip_group = Some(g);
                } else {
                    visible_strip.push(g);
                }
            }
            strip_groups = visible_strip;
        }
        let hidden_fps_strip_anchor = hidden_fps_strip_group
            .is_some()
            .then(|| strip_groups.clone());
        let strip_expanded_cat = strip_groups.first().map(|g| g.cat.clone());
        let initial = DeskDesignerSnapshot {
            modules: modules.clone(),
            metrics: draft_metrics.clone(),
            order: draft_order.clone(),
            show_fps: draft_show_fps,
            show_low_fps: draft_show_low_fps,
            rtss_frametime: draft_rtss_frametime,
            rtss_low_01: draft_rtss_low_01,
            rtss_avg: draft_rtss_avg,
            rtss_api: draft_rtss_api,
            fps_order: draft_fps_order.clone(),
            minimal_mode,
            minimal_form,
            strip_groups: strip_groups.clone(),
            strip_separator,
            clock_show_seconds: draft_clock_show_seconds,
        };
        set_designer_dirty(false);
        Self {
            modules,
            hidden_fps_modules,
            hidden_fps_modules_anchor,
            hidden_fps_strip_group,
            hidden_fps_strip_anchor,
            show_fps_modules,
            draft_metrics,
            draft_order,
            draft_show_fps,
            draft_show_low_fps,
            draft_rtss_frametime,
            draft_rtss_low_01,
            draft_rtss_avg,
            draft_rtss_api,
            draft_fps_order,
            expanded_group: None,
            collapsed_palette_cats: std::collections::HashSet::new(),
            gpu_keys,
            main_gpu_key,
            initial,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            palette_tab: DesignerPaletteTab::Curve,
            drag: None,
            next_id,
            confirm_discard: false,
            pending: None,
            save_as_open: false,
            save_as_input: None,
            save_as_error: None,
            editing_preset_name,
            active_preset_id,
            canvas_scroll: ScrollHandle::new(),
            palette_scroll: ScrollHandle::new(),
            strip_preview_scroll: ScrollHandle::new(),
            strip_list_scroll: ScrollHandle::new(),
            zoom: 1.0,
            minimal_mode,
            minimal_form,
            strip_groups,
            strip_separator,
            draft_clock_show_seconds,
            strip_selected_idx: 0,
            strip_expanded_cat,
            strip_tile_bounds: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            strip_metric_bounds: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            strip_group_drag: None,
            strip_metric_drag: None,
            embedded_origin: std::rc::Rc::new(std::cell::Cell::new((0.0, 0.0))),
            live_rev: std::cell::Cell::new(0),
            last_synced_rev: 0,
        }
    }

    fn snapshot(&self) -> DeskDesignerSnapshot {
        DeskDesignerSnapshot {
            modules: self.modules.clone(),
            metrics: self.draft_metrics.clone(),
            order: self.draft_order.clone(),
            show_fps: self.draft_show_fps,
            show_low_fps: self.draft_show_low_fps,
            rtss_frametime: self.draft_rtss_frametime,
            rtss_low_01: self.draft_rtss_low_01,
            rtss_avg: self.draft_rtss_avg,
            rtss_api: self.draft_rtss_api,
            fps_order: self.draft_fps_order.clone(),
            minimal_mode: self.minimal_mode,
            minimal_form: self.minimal_form,
            strip_groups: self.strip_groups.clone(),
            strip_separator: self.strip_separator,
            clock_show_seconds: self.draft_clock_show_seconds,
        }
    }

    fn fps_enabled(&self, key: &str) -> bool {
        match key {
            "fps_low" => self.draft_show_low_fps,
            "fps_frametime" => self.draft_rtss_frametime,
            "fps_low_01" => self.draft_rtss_low_01,
            "fps_avg" => self.draft_rtss_avg,
            "fps_api" => self.draft_rtss_api,
            _ => self.draft_show_fps,
        }
    }

    fn toggle_fps_key(&mut self, key: &str) {
        match key {
            "fps_low" => self.draft_show_low_fps = !self.draft_show_low_fps,
            "fps_frametime" => self.draft_rtss_frametime = !self.draft_rtss_frametime,
            "fps_low_01" => self.draft_rtss_low_01 = !self.draft_rtss_low_01,
            "fps_avg" => self.draft_rtss_avg = !self.draft_rtss_avg,
            "fps_api" => self.draft_rtss_api = !self.draft_rtss_api,
            _ => self.draft_show_fps = !self.draft_show_fps,
        }
    }

    fn row_count(&self, cat: &str, rtss_live: bool) -> usize {
        count_group_rows(
            cat,
            &self.draft_metrics,
            self.draft_show_fps,
            self.draft_show_low_fps,
            rtss_live,
            self.draft_rtss_frametime,
            self.draft_rtss_low_01,
            self.draft_rtss_avg,
            self.draft_rtss_api,
            &self.gpu_keys,
            &self.main_gpu_key,
        )
    }

    fn push_undo(&mut self) {
        let snap = self.snapshot();
        if self.undo_stack.last().is_some_and(|prev| *prev == snap) {
            return;
        }
        if self.undo_stack.len() >= 30 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }

    pub(in crate::frontend) fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub(in crate::frontend) fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    fn apply_snapshot(&mut self, snap: DeskDesignerSnapshot) {
        self.modules = snap.modules;
        self.draft_metrics = snap.metrics;
        self.draft_order = snap.order;
        self.draft_show_fps = snap.show_fps;
        self.draft_show_low_fps = snap.show_low_fps;
        self.draft_rtss_frametime = snap.rtss_frametime;
        self.draft_rtss_low_01 = snap.rtss_low_01;
        self.draft_rtss_avg = snap.rtss_avg;
        self.draft_rtss_api = snap.rtss_api;
        self.draft_fps_order = snap.fps_order;
        self.minimal_mode = snap.minimal_mode;
        self.minimal_form = snap.minimal_form;
        self.strip_groups = snap.strip_groups;
        self.strip_separator = snap.strip_separator;
        self.draft_clock_show_seconds = snap.clock_show_seconds;
        if self.strip_selected_idx >= self.strip_groups.len() {
            self.strip_selected_idx = self.strip_groups.len().saturating_sub(1);
        }
        self.drag = None;
        self.strip_group_drag = None;
        self.strip_metric_drag = None;
        self.sync_dirty();
    }

    fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let cur = self.snapshot();
        if self.redo_stack.len() >= 30 {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(cur);
        self.apply_snapshot(prev);
        true
    }

    fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let cur = self.snapshot();
        if self.undo_stack.len() >= 30 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(cur);
        self.apply_snapshot(next);
        true
    }

    pub(in crate::frontend) fn is_dirty(&self) -> bool {
        self.snapshot() != self.initial
    }

    pub(in crate::frontend) fn dismiss_modals(&mut self) -> bool {
        if self.save_as_open || self.confirm_discard {
            self.save_as_open = false;
            self.save_as_input = None;
            self.save_as_error = None;
            self.confirm_discard = false;
            true
        } else {
            false
        }
    }

    fn sync_dirty(&self) {
        set_designer_dirty(self.is_dirty());
        self.live_rev.set(self.live_rev.get().wrapping_add(1));
    }

    pub(in crate::frontend) fn take_live_sync_needed(&mut self) -> bool {
        let rev = self.live_rev.get();
        if rev != self.last_synced_rev {
            self.last_synced_rev = rev;
            true
        } else {
            false
        }
    }

    fn push_undo_snapshot(&mut self, snap: DeskDesignerSnapshot) {
        if self.undo_stack.len() >= 30 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }
}

struct PaletteEntry {
    key: &'static str,
    cat: &'static str,
    title_key: &'static str,
    unit: &'static str,
    tip_key: &'static str,
}

const PALETTE_METRICS: &[PaletteEntry] = &[
    PaletteEntry {
        key: "cpu",
        cat: "cpu",
        title_key: "components.alcor.designer.mCpu",
        unit: "%",
        tip_key: "components.alcor.metricTip.cpu",
    },
    PaletteEntry {
        key: "cpuTemperature",
        cat: "cpu",
        title_key: "components.alcor.designer.mCpuTemp",
        unit: "°C",
        tip_key: "components.alcor.metricTip.cpuTemperature",
    },
    PaletteEntry {
        key: "cpuClock",
        cat: "cpu",
        title_key: "components.alcor.designer.mCpuClock",
        unit: "GHz",
        tip_key: "components.alcor.metricTip.cpuClock",
    },
    PaletteEntry {
        key: "cpuPower",
        cat: "cpu",
        title_key: "components.alcor.designer.mCpuPower",
        unit: "W",
        tip_key: "components.alcor.metricTip.cpuPower",
    },
    PaletteEntry {
        key: "gpu",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpu",
        unit: "%",
        tip_key: "components.alcor.metricTip.gpu",
    },
    PaletteEntry {
        key: "gpuTemperature",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuTemp",
        unit: "°C",
        tip_key: "components.alcor.metricTip.gpuTemperature",
    },
    PaletteEntry {
        key: "gpuHotspot",
        cat: "gpu",
        title_key: "components.metric.gpuHotspot.name",
        unit: "°C",
        tip_key: "components.alcor.metricTip.gpuHotspot",
    },
    PaletteEntry {
        key: "gpuMemoryTemperature",
        cat: "gpu",
        title_key: "components.metric.gpuMemoryTemperature.name",
        unit: "°C",
        tip_key: "components.alcor.metricTip.gpuMemoryTemperature",
    },
    PaletteEntry {
        key: "gpuMemory",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuMem",
        unit: "%",
        tip_key: "components.alcor.metricTip.gpuMemory",
    },
    PaletteEntry {
        key: "gpuClock",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuClock",
        unit: "MHz",
        tip_key: "components.alcor.metricTip.gpuClock",
    },
    PaletteEntry {
        key: "gpuPower",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuPower",
        unit: "W",
        tip_key: "components.alcor.metricTip.gpuPower",
    },
    PaletteEntry {
        key: "gpuFan",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuFan",
        unit: "RPM",
        tip_key: "components.alcor.metricTip.gpuFan",
    },
    PaletteEntry {
        key: "memory",
        cat: "memory",
        title_key: "components.alcor.designer.mMem",
        unit: "%",
        tip_key: "components.alcor.metricTip.memory",
    },
    PaletteEntry {
        key: "memoryUsed",
        cat: "memory",
        title_key: "components.alcor.designer.mMemUsed",
        unit: "GB",
        tip_key: "components.alcor.metricTip.memoryUsed",
    },
    PaletteEntry {
        key: "memoryTemperature",
        cat: "memory",
        title_key: "components.metric.memoryTemperature.name",
        unit: "°C",
        tip_key: "components.alcor.metricTip.memoryTemperature",
    },
    PaletteEntry {
        key: "disk",
        cat: "disk",
        title_key: "components.alcor.designer.mDisk",
        unit: "MB/s",
        tip_key: "components.alcor.metricTip.disk",
    },
    PaletteEntry {
        key: "diskActive",
        cat: "disk",
        title_key: "components.alcor.designer.mDiskActive",
        unit: "%",
        tip_key: "components.alcor.metricTip.diskActive",
    },
    PaletteEntry {
        key: "diskTemperature",
        cat: "disk",
        title_key: "components.alcor.designer.mDiskTemp",
        unit: "°C",
        tip_key: "components.alcor.metricTip.diskTemperature",
    },
    PaletteEntry {
        key: "network",
        cat: "network",
        title_key: "components.alcor.designer.mNet",
        unit: "I/O",
        tip_key: "components.alcor.metricTip.network",
    },
    PaletteEntry {
        key: "clock",
        cat: "time",
        title_key: "components.metric.clock.name",
        unit: "",
        tip_key: "components.alcor.metricTip.clock",
    },
    PaletteEntry {
        key: "boardFan",
        cat: "board",
        title_key: "components.metric.boardFan.name",
        unit: "RPM",
        tip_key: "components.alcor.metricTip.boardFan",
    },
    PaletteEntry {
        key: "fps",
        cat: "fps",
        title_key: "components.alcor.designer.mFps",
        unit: "FPS",
        tip_key: "components.alcor.metricTip.fps",
    },
    PaletteEntry {
        key: "fps_low",
        cat: "fps",
        title_key: "components.alcor.designer.mFpsLow",
        unit: "FPS",
        tip_key: "components.alcor.metricTip.fps_low",
    },
    PaletteEntry {
        key: "fps_frametime",
        cat: "fps",
        title_key: "components.alcor.designer.mFrametime",
        unit: "ms",
        tip_key: "components.alcor.metricTip.fps_frametime",
    },
    PaletteEntry {
        key: "fps_low_01",
        cat: "fps",
        title_key: "components.alcor.designer.mFps01",
        unit: "FPS",
        tip_key: "components.alcor.metricTip.fps_low_01",
    },
    PaletteEntry {
        key: "fps_avg",
        cat: "fps",
        title_key: "components.alcor.designer.mFpsAvg",
        unit: "FPS",
        tip_key: "components.alcor.metricTip.fps_avg",
    },
    PaletteEntry {
        key: "battery",
        cat: "battery",
        title_key: "components.alcor.designer.mBattery",
        unit: "%",
        tip_key: "components.alcor.metricTip.battery",
    },
    PaletteEntry {
        key: "batteryPower",
        cat: "battery",
        title_key: "components.alcor.designer.mBatteryPower",
        unit: "W",
        tip_key: "components.alcor.metricTip.batteryPower",
    },
    PaletteEntry {
        key: "batteryRemaining",
        cat: "battery",
        title_key: "components.alcor.designer.mBatteryRemaining",
        unit: "h/m",
        tip_key: "components.alcor.metricTip.batteryRemaining",
    },
];

fn designer_cat_color(cat: &str) -> Hsla {
    if let Some(idx) = cat
        .strip_prefix("gpu:")
        .and_then(|s| s.parse::<usize>().ok())
    {
        return match idx % 3 {
            0 => hsla(160. / 360., 0.72, 0.46, 1.0),
            1 => hsla(174. / 360., 0.76, 0.42, 1.0),
            _ => hsla(145. / 360., 0.70, 0.44, 1.0),
        };
    }
    match cat {
        "cpu" => hsla(199. / 360., 0.88, 0.54, 1.0),
        "gpu" => hsla(160. / 360., 0.72, 0.46, 1.0),
        "memory" => hsla(258. / 360., 0.80, 0.64, 1.0),
        "disk" => hsla(38. / 360., 0.92, 0.50, 1.0),
        "network" => hsla(215. / 360., 0.88, 0.58, 1.0),
        "fps" => hsla(350. / 360., 0.85, 0.58, 1.0),
        "board" => hsla(195. / 360., 0.52, 0.54, 1.0),
        "battery" => hsla(145. / 360., 0.68, 0.44, 1.0),
        _ => hsla(175. / 360., 0.72, 0.44, 1.0),
    }
}

fn designer_metric_info(key: &str) -> (String, String, &'static str) {
    if let Some((base, idx_str)) = key.split_once(':')
        && let Ok(gpu_idx) = idx_str.parse::<usize>()
        && let Some(entry) = PALETTE_METRICS
            .iter()
            .find(|e| e.cat == "gpu" && e.key.eq_ignore_ascii_case(base))
    {
        let base_lbl = label(entry.title_key);
        let short_sub = base_lbl
            .strip_prefix("GPU ")
            .or_else(|| base_lbl.strip_prefix("GPU"))
            .unwrap_or(&base_lbl)
            .trim();
        return (
            format!("GPU {gpu_idx} {short_sub}"),
            format!("gpu:{gpu_idx}"),
            entry.unit,
        );
    }
    if let Some(entry) = PALETTE_METRICS
        .iter()
        .find(|e| e.key.eq_ignore_ascii_case(key))
    {
        return (label(entry.title_key), entry.cat.to_string(), entry.unit);
    }
    let cat = if key.starts_with("gpu") {
        "gpu"
    } else if key.starts_with("mem") {
        "memory"
    } else if key.starts_with("disk") {
        "disk"
    } else if key.starts_with("net") {
        "network"
    } else if key.starts_with("fps") {
        "fps"
    } else if key.starts_with("battery") {
        "battery"
    } else {
        "cpu"
    };
    (key.to_string(), cat.to_string(), "")
}

fn designer_kpi_sample(key: &str, unit: &str) -> String {
    let base = key.split_once(':').map_or(key, |(b, _)| b);
    match base {
        "cpu" => "28%".into(),
        "cpuTemperature" => "56 °C".into(),
        "cpuClock" => "4.8 GHz".into(),
        "cpuPower" => "48 W".into(),
        "gpu" => "64%".into(),
        "gpuTemperature" => "62 °C".into(),
        "gpuHotspot" => "74 °C".into(),
        "gpuMemoryTemperature" => "68 °C".into(),
        "gpuMemory" => "52%".into(),
        "gpuClock" => "2480 MHz".into(),
        "gpuPower" => "185 W".into(),
        "gpuFan" => "1450 RPM".into(),
        "memory" => "46%".into(),
        "memoryUsed" => "14.5 GB".into(),
        "memoryTemperature" => "42 °C".into(),
        "disk" => "128 MB/s".into(),
        "diskActive" => "12%".into(),
        "diskTemperature" => "42 °C".into(),
        "network" => "24.6 MB/s".into(),
        "clock" => "14:32".into(),
        "boardFan" => "1200 RPM".into(),
        "fps" => "144 FPS".into(),
        "fps_low" => "118 FPS".into(),
        "fps_frametime" => "6.9 ms".into(),
        "fps_low_01" => "96 FPS".into(),
        "fps_avg" => "138 FPS".into(),
        "battery" => "86%".into(),
        "batteryPower" => "-16 W".into(),
        "batteryRemaining" => "4h 20m".into(),
        _ if !unit.is_empty() => format!("-- {unit}"),
        _ => "--".into(),
    }
}

impl Desktop {
    /// Collects the currently checked desktop-monitor readings per group category
    /// (including independent `gpu:0`, `gpu:1`, ... entries on multi-GPU systems
    /// and dedicated `battery` group) so canvas & palette stay 100% in sync.
    fn designer_group_items(
        &self,
        rtss_live: bool,
    ) -> std::collections::HashMap<String, Vec<String>> {
        let mut map: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::with_capacity(12);
        let (chosen, order, show_fps, show_low_fps, r_ft, r_01, r_avg, r_api, fps_order): (
            &[Reading],
            &[Metric],
            bool,
            bool,
            bool,
            bool,
            bool,
            bool,
            Vec<String>,
        ) = if let Some(ds) = self.monitors.desk_designer.as_ref() {
            (
                &ds.draft_metrics,
                &ds.draft_order,
                ds.draft_show_fps,
                ds.draft_show_low_fps,
                ds.draft_rtss_frametime,
                ds.draft_rtss_low_01,
                ds.draft_rtss_avg,
                ds.draft_rtss_api,
                ds.draft_fps_order.clone(),
            )
        } else {
            let a = &self.held.settings.alcor;
            (
                &self.held.settings.desktop_monitor.metrics,
                &self.held.settings.desktop_monitor.order,
                a.gamebar_show_fps,
                a.gamebar_show_low_fps,
                a.rtss.show_frametime,
                a.rtss.show_low_01_fps,
                a.rtss.show_avg_fps,
                a.rtss.show_api,
                normalize_fps_order(&a.desktop_fps_order),
            )
        };
        let gpu_devs = devices(self.snapshot.as_deref(), "gpu");
        let main_gpu = main_gpu_key(self.snapshot.as_deref(), &gpu_devs).unwrap_or_default();
        let kinds = desk_arranged(order);
        for kind in &kinds {
            if kind.key == "gpu" && gpu_devs.len() > 1 {
                for (g_idx, gdev) in gpu_devs.iter().enumerate() {
                    let is_main = gdev.key == main_gpu;
                    let mut items: Vec<String> = Vec::new();
                    for metric in &kind.metrics {
                        let matched = chosen.iter().any(|r| {
                            r.metric == *metric
                                && match r.device.as_deref() {
                                    Some(d) => d == gdev.key.as_str(),
                                    None => is_main,
                                }
                        });
                        if matched {
                            items.push(label(&format!(
                                "components.metric.{}.option",
                                metric_key(*metric)
                            )));
                        }
                    }
                    map.insert(format!("gpu:{g_idx}"), items);
                }
                // Also populate legacy `"gpu"` key from main GPU for any unnormalized reference
                let main_idx = gpu_devs.iter().position(|d| d.key == main_gpu).unwrap_or(0);
                let main_items = map
                    .get(&format!("gpu:{main_idx}"))
                    .cloned()
                    .unwrap_or_default();
                map.insert("gpu".to_string(), main_items);
                continue;
            }
            let mut items: Vec<String> = Vec::new();
            for metric in &kind.metrics {
                if chosen.iter().any(|r| r.metric == *metric) {
                    let opt = label(&format!("components.metric.{}.option", metric_key(*metric)));
                    if !items.contains(&opt) {
                        items.push(opt);
                    }
                }
            }
            map.insert(kind.key.to_string(), items);
        }

        let mut fps_items: Vec<String> = Vec::new();
        for k in &fps_order {
            let enabled = match k.as_str() {
                "fps" => show_fps,
                "fps_low" => show_low_fps,
                "fps_frametime" => rtss_live && r_ft,
                "fps_low_01" => rtss_live && r_01,
                "fps_avg" => rtss_live && r_avg,
                "fps_api" => rtss_live && r_api,
                _ => false,
            };
            if enabled {
                fps_items.push(fps_metric_label(k));
            }
        }
        map.insert("fps".to_string(), fps_items);
        map
    }

    /// Counts actual rendered metric rows for a group category (Disk/Network count as 2 rows).
    fn designer_group_row_count(&self, cat: &str, rtss_live: bool) -> usize {
        if let Some(ds) = self.monitors.desk_designer.as_ref() {
            return ds.row_count(cat, rtss_live);
        }
        let a = &self.held.settings.alcor;
        let gpu_devs = devices(self.snapshot.as_deref(), "gpu");
        let main_gpu = main_gpu_key(self.snapshot.as_deref(), &gpu_devs).unwrap_or_default();
        let gpu_keys: Vec<String> = gpu_devs.into_iter().map(|d| d.key).collect();
        count_group_rows(
            cat,
            &self.held.settings.desktop_monitor.metrics,
            a.gamebar_show_fps,
            a.gamebar_show_low_fps,
            rtss_live,
            a.rtss.show_frametime,
            a.rtss.show_low_01_fps,
            a.rtss.show_avg_fps,
            a.rtss.show_api,
            &gpu_keys,
            &main_gpu,
        )
    }

    fn designer_rtss_live(&self) -> bool {
        self.held.settings.alcor.rtss.enabled
            && crate::shell::alcor_rtss::status(&self.held.settings.alcor.rtss).is_connected()
    }

    /// Returns why a standalone Curve / KPI metric cannot currently be read (if any):
    /// RTSS-only metrics require live RTSS; CPU temperature/power and unreported disk
    /// temperature require kernel sensors; battery requires a physical battery.
    fn designer_metric_unavailable(&self, key: &str, rtss_live: bool) -> Option<DesignerItemBlock> {
        let base = key.split_once(':').map_or(key, |(b, _)| b);
        match base {
            "fps_frametime" | "fps_low_01" | "fps_avg" => {
                (!rtss_live).then_some(DesignerItemBlock::NeedsRtss)
            }
            "cpuTemperature" => {
                let has_live = self
                    .snapshot
                    .as_deref()
                    .and_then(|s| s.hardware.cpu_sensors.as_ref())
                    .is_some_and(|c| c.package_celsius.is_some() || c.control_celsius.is_some());
                (!self.held.settings.kernel_sensors && !has_live)
                    .then_some(DesignerItemBlock::NeedsKernelSensors)
            }
            "cpuPower" => {
                let has_live = self
                    .snapshot
                    .as_deref()
                    .and_then(|s| s.hardware.cpu_sensors.as_ref())
                    .is_some_and(|c| c.package_watts.is_some());
                (!self.held.settings.kernel_sensors && !has_live)
                    .then_some(DesignerItemBlock::NeedsKernelSensors)
            }
            "diskTemperature" => {
                let has_live = self
                    .snapshot
                    .as_deref()
                    .is_some_and(|s| s.hardware.disks.iter().any(|d| d.temperature.is_some()));
                (!self.held.settings.kernel_sensors && !has_live)
                    .then_some(DesignerItemBlock::NeedsKernelSensors)
            }
            "battery" | "batteryPower" | "batteryRemaining" => {
                let has_bat = self
                    .snapshot
                    .as_deref()
                    .is_some_and(|s| !s.hardware.batteries.is_empty());
                (!has_bat).then_some(DesignerItemBlock::NoBattery)
            }
            _ => None,
        }
    }

    /// Opens the dedicated Bento Layout Designer panel. Always allowed; if the
    /// Ensures the designer state is initialized for embedded editing inside the
    /// standalone Monitor Editor window (and re-syncs when mode changes cleanly).
    pub(in crate::frontend) fn ensure_desk_designer_open(&mut self, cx: &mut Context<Self>) {
        let a = &self.held.settings.alcor;
        let show_fps = a.game_features_enabled;
        let cur_preset_id = if a.desktop_minimal_mode {
            a.active_minimal_preset_id(a.desktop_minimal_form)
        } else {
            a.desktop_active_preset_id.as_str()
        };
        let needs_init = match self.monitors.desk_designer.as_ref() {
            None => true,
            Some(ds) => {
                !ds.is_dirty()
                    && (ds.minimal_mode != a.desktop_minimal_mode
                        || ds.minimal_form != a.desktop_minimal_form
                        || ds.show_fps_modules != show_fps
                        || ds.active_preset_id != cur_preset_id)
            }
        };
        if needs_init {
            self.open_desk_designer(cx);
        }
    }

    /// Desktop Monitor floating window is currently running, it pauses cleanly
    /// while the designer is open and restores automatically on close/save.
    pub(in crate::frontend) fn open_desk_designer(&mut self, cx: &mut Context<Self>) {
        let rtss_live = self.designer_rtss_live();
        let a = &self.held.settings.alcor;
        let is_minimal = a.desktop_minimal_mode;
        let initial = if is_minimal {
            a.desktop_minimal_modules.clone()
        } else {
            a.desktop_modules.clone()
        };
        let default_name = label("components.alcor.presets.defaultName");
        let preset_name = if is_minimal {
            let active_id = a.active_minimal_preset_id(a.desktop_minimal_form);
            a.desktop_minimal_presets
                .iter()
                .find(|p| p.id == active_id)
                .map(|p| {
                    if p.name.trim().is_empty() {
                        default_name.clone()
                    } else {
                        p.name.clone()
                    }
                })
                .unwrap_or(default_name)
        } else {
            let active_id = &a.desktop_active_preset_id;
            a.desktop_presets
                .iter()
                .find(|p| p.id == *active_id)
                .map(|p| {
                    if p.name.trim().is_empty() {
                        default_name.clone()
                    } else {
                        p.name.clone()
                    }
                })
                .unwrap_or(default_name)
        };
        let active_preset_id = if is_minimal {
            a.active_minimal_preset_id(a.desktop_minimal_form)
                .to_owned()
        } else {
            a.desktop_active_preset_id.clone()
        };
        let gpu_devs = devices(self.snapshot.as_deref(), "gpu");
        let main_gpu = main_gpu_key(self.snapshot.as_deref(), &gpu_devs).unwrap_or_default();
        let gpu_keys: Vec<String> = gpu_devs.into_iter().map(|d| d.key).collect();
        let dm = &self.held.settings.desktop_monitor;
        let state = DeskDesignerState::new(
            &initial,
            dm.metrics.clone(),
            dm.order.clone(),
            a.gamebar_show_fps,
            a.gamebar_show_low_fps,
            a.rtss.show_frametime,
            a.rtss.show_low_01_fps,
            a.rtss.show_avg_fps,
            a.rtss.show_api,
            a.desktop_fps_order.clone(),
            preset_name,
            active_preset_id,
            rtss_live,
            gpu_keys,
            main_gpu,
            is_minimal,
            a.desktop_minimal_form,
            a.desktop_minimal_strip_groups.clone(),
            a.desktop_minimal_strip_separator,
            a.desktop_clock_show_seconds,
            a.game_features_enabled,
        );
        self.monitors.desk_designer = Some(state);
        self.sync_monitors(None, cx);
        cx.notify();
    }

    pub(in crate::frontend) fn open_designer_save_as(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |s, cx| s.focus(window, cx));
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &gpui_kit::component::input::InputEvent, window, cx| {
                if matches!(
                    event,
                    gpui_kit::component::input::InputEvent::PressEnter { .. }
                ) {
                    this.commit_designer_save_as(window, cx);
                }
            },
        )
        .detach();
        if let Some(ds) = self.monitors.desk_designer.as_mut() {
            ds.drag = None;
            ds.confirm_discard = false;
            ds.save_as_open = true;
            ds.save_as_input = Some(input);
            ds.save_as_error = None;
        }
        self.notify_editor(cx);
        cx.notify();
    }

    fn commit_designer_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw_name = self
            .monitors
            .desk_designer
            .as_ref()
            .and_then(|ds| ds.save_as_input.as_ref())
            .map(|inp| inp.read(cx).value().trim().to_string())
            .unwrap_or_default();
        let default_name = label("components.alcor.presets.defaultName");
        let rtss_live = self.designer_rtss_live();
        let (is_minimal, min_form, strip_groups, strip_sep, mut candidate_mods) =
            match self.monitors.desk_designer.as_ref() {
                Some(ds) => (
                    ds.minimal_mode,
                    ds.minimal_form,
                    ds.strip_groups.clone(),
                    ds.strip_separator,
                    ds.modules.clone(),
                ),
                None => return,
            };
        sanitize_desk_modules(&mut candidate_mods);
        enforce_desk_group_min_sizes(&mut candidate_mods, |cat| {
            self.designer_group_row_count(cat, rtss_live)
        });

        let mut test_settings = self.held.settings.settings.clone();
        test_settings.alcor.desktop_minimal_mode = is_minimal;
        let save_res = if is_minimal {
            test_settings.alcor.desktop_minimal_form = min_form;
            test_settings.alcor.desktop_minimal_modules = candidate_mods;
            test_settings.alcor.desktop_minimal_strip_groups = strip_groups;
            test_settings.alcor.desktop_minimal_strip_separator = strip_sep;
            test_settings.ensure_minimal_desktop_presets();
            test_settings.save_as_new_minimal_preset(&raw_name, &default_name)
        } else {
            test_settings.ensure_desktop_presets();
            test_settings.save_as_new_desktop_preset(&raw_name, &default_name, candidate_mods)
        };
        match save_res {
            Ok(_new_id) => {
                if let Some(mut ds) = self.monitors.desk_designer.take() {
                    set_designer_dirty(false);
                    let pending = ds.pending.take();
                    test_settings.alcor.gamebar_show_fps = ds.draft_show_fps;
                    test_settings.alcor.gamebar_show_low_fps = ds.draft_show_low_fps;
                    test_settings.alcor.rtss.show_frametime = ds.draft_rtss_frametime;
                    test_settings.alcor.rtss.show_low_01_fps = ds.draft_rtss_low_01;
                    test_settings.alcor.rtss.show_avg_fps = ds.draft_rtss_avg;
                    test_settings.alcor.rtss.show_api = ds.draft_rtss_api;
                    test_settings.alcor.desktop_fps_order = ds.draft_fps_order;
                    test_settings.alcor.desktop_clock_show_seconds = ds.draft_clock_show_seconds;
                    let next_alcor = test_settings.alcor;
                    let arranged_metrics =
                        arrange(self.snapshot.as_deref(), &ds.draft_order, ds.draft_metrics);
                    self.send_alcor_update(move |a| *a = next_alcor, window, cx);
                    self.change_monitor(
                        crate::frontend::monitors::MonitorPatch::Desktop(
                            crate::settings::DesktopMonitorPatch {
                                metrics: Some(arranged_metrics),
                                order: Some(ds.draft_order),
                                ..Default::default()
                            },
                        ),
                        window,
                        cx,
                    );
                    if self.editor.desktop_window().is_some() {
                        self.open_desk_designer(cx);
                        self.mark_editor_saved(crate::frontend::monitors::Monitor::Desktop);
                    }
                    self.finish_designer_pending(pending, window, cx);
                }
            }
            Err("empty") => {
                if let Some(ds) = self.monitors.desk_designer.as_mut() {
                    ds.save_as_error = Some(label("components.alcor.presets.errEmpty"));
                }
                self.notify_editor(cx);
                cx.notify();
            }
            Err(_) => {
                if let Some(ds) = self.monitors.desk_designer.as_mut() {
                    ds.save_as_error = Some(label("components.alcor.presets.errDuplicate"));
                }
                self.notify_editor(cx);
                cx.notify();
            }
        }
    }

    /// Undoes the most recent layout or metric edit (`Ctrl+Z` or top-right Undo).
    pub(in crate::frontend) fn undo_desk_designer(&mut self, cx: &mut Context<Self>) {
        if let Some(ds) = self.monitors.desk_designer.as_mut()
            && ds.undo()
        {
            self.sync_desk_monitor(cx);
            self.notify_editor(cx);
            cx.notify();
        }
    }

    /// Redoes the most recently undone layout or metric edit (`Ctrl+Y` or top-right Redo).
    pub(in crate::frontend) fn redo_desk_designer(&mut self, cx: &mut Context<Self>) {
        if let Some(ds) = self.monitors.desk_designer.as_mut()
            && ds.redo()
        {
            self.sync_desk_monitor(cx);
            self.notify_editor(cx);
            cx.notify();
        }
    }

    /// Unconditionally closes the Layout Designer, clears the dirty flag, and
    /// restores the floating Desktop Monitor window on the next frame so the main
    /// window unmounts the designer overlay immediately without stuttering.
    pub(in crate::frontend) fn close_desk_designer(&mut self, cx: &mut Context<Self>) {
        self.monitors.desk_designer = None;
        set_designer_dirty(false);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.monitors.desk_designer.is_none() {
                    this.sync_monitors(None, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Requests closing the Layout Designer: closes immediately if clean, or opens
    /// the save-changes confirmation prompt if there are unsaved edits.
    pub(in crate::frontend) fn request_close_desk_designer(&mut self, cx: &mut Context<Self>) {
        let Some(ds) = self.monitors.desk_designer.as_mut() else {
            return;
        };
        if let Some(dg) = ds.strip_group_drag.take() {
            if dg.active {
                ds.strip_groups = dg.snapshot_before.strip_groups;
                ds.strip_selected_idx = ds
                    .strip_selected_idx
                    .min(ds.strip_groups.len().saturating_sub(1));
                ds.sync_dirty();
            }
            cx.notify();
            return;
        }
        if let Some(md) = ds.strip_metric_drag.take() {
            if md.active {
                ds.strip_groups = md.snapshot_before.strip_groups;
                ds.sync_dirty();
            }
            cx.notify();
            return;
        }
        if ds.drag.take().is_some() {
            cx.notify();
            return;
        }
        if ds.save_as_open {
            ds.save_as_open = false;
            ds.save_as_input = None;
            ds.save_as_error = None;
            cx.notify();
            return;
        }
        if ds.confirm_discard {
            ds.confirm_discard = false;
            ds.pending = None;
            cx.notify();
            return;
        }
        if ds.is_dirty() {
            ds.confirm_discard = true;
            ds.pending = Some(DesignerPending::CloseOnly);
            cx.notify();
        } else {
            self.close_desk_designer(cx);
        }
    }

    /// Called when the main window hides to tray: silently closes an unmodified
    /// designer so reopening Alcor starts clean.
    pub(in crate::frontend) fn on_main_window_hidden(&mut self, cx: &mut Context<Self>) {
        // Standalone Desktop Monitor Editor runs in its own top-level window; do not
        // wipe its state while that window is still open.
        if self.editor.desktop_window().is_some() {
            return;
        }
        if let Some(ds) = self.monitors.desk_designer.as_ref()
            && !ds.is_dirty()
        {
            self.close_desk_designer(cx);
        }
    }

    /// Called when `WM_CLOSE` arrives while the designer has unsaved changes.
    pub(in crate::frontend) fn prompt_designer_before_window_close(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        if let Some(ds) = self.monitors.desk_designer.as_mut() {
            ds.drag = None;
            ds.confirm_discard = true;
            ds.pending = Some(DesignerPending::WindowClose);
            cx.notify();
        }
    }

    /// Intercepts page switches while the designer is open: silently closes if
    /// unmodified, or pauses the switch and prompts to save/discard if modified.
    pub(in crate::frontend) fn intercept_designer_page_switch(
        &mut self,
        target: Page,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ds) = self.monitors.desk_designer.as_mut() else {
            return false;
        };
        if ds.is_dirty() {
            ds.drag = None;
            ds.confirm_discard = true;
            ds.pending = Some(DesignerPending::Page(target));
            cx.notify();
            true
        } else {
            self.close_desk_designer(cx);
            false
        }
    }

    fn finish_designer_pending(
        &mut self,
        pending: Option<DesignerPending>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match pending {
            Some(DesignerPending::Page(page)) => {
                self.act(FrontendAction::Page(page), window, cx);
            }
            Some(DesignerPending::WindowClose) => {
                if self.held.settings.close_to_tray {
                    if let Some(native) = self.host.get_window("main") {
                        crate::shell::hide_main(&native);
                    }
                } else {
                    self.host.exit(0);
                }
            }
            Some(DesignerPending::CloseOnly) | None => {}
        }
    }

    fn update_bento_drag(
        &mut self,
        pos: Point<Pixels>,
        step_x: f32,
        step_y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(ds) = self.monitors.desk_designer.as_mut() else {
            return;
        };
        if ds.drag.is_none() {
            return;
        }
        // Auto-scroll canvas when dragging near any of the 4 viewport edges.
        let vp = ds.canvas_scroll.bounds();
        if vp.size.width > px(0.) && vp.size.height > px(0.) {
            let edge = px(38.);
            let nudge = px(18.);
            let cur = ds.canvas_scroll.offset();
            let max_off = ds.canvas_scroll.max_offset();
            let mut next = cur;
            if pos.x > vp.right() - edge {
                next.x = (next.x - nudge).max(-max_off.x);
            } else if pos.x < vp.left() + edge {
                next.x = (next.x + nudge).min(px(0.));
            }
            if pos.y > vp.bottom() - edge {
                next.y = (next.y - nudge).max(-max_off.y);
            } else if pos.y < vp.top() + edge {
                next.y = (next.y + nudge).min(px(0.));
            }
            if next != cur {
                ds.canvas_scroll.set_offset(next);
            }
        }
        let cur_scroll = ds.canvas_scroll.offset();
        let Some(drag) = ds.drag.as_mut() else {
            return;
        };
        let dx = f32::from((pos.x - drag.start_pointer.x) - (cur_scroll.x - drag.start_scroll.x));
        let dy = f32::from((pos.y - drag.start_pointer.y) - (cur_scroll.y - drag.start_scroll.y));
        drag.delta_x = dx;
        drag.delta_y = dy;
        match drag.mode {
            DesignerDragMode::Move => {
                let raw_x = drag.orig_x as f32 + dx / step_x;
                let raw_y = drag.orig_y as f32 + dy / step_y;
                let max_x = DESK_GRID_MAX_COLS.saturating_sub(drag.orig_w) as f32;
                let max_y = DESK_GRID_MAX_ROWS.saturating_sub(drag.orig_h) as f32;
                drag.target_x = raw_x.round().clamp(0.0, max_x) as u8;
                drag.target_y = raw_y.round().clamp(0.0, max_y) as u8;
            }
            DesignerDragMode::Resize => {
                let raw_w = drag.orig_w as f32 + dx / step_x;
                let raw_h = drag.orig_h as f32 + dy / step_y;
                let max_w = DESK_GRID_MAX_COLS
                    .saturating_sub(drag.orig_x)
                    .min(DESK_GRID_MAX_W)
                    .max(drag.min_w) as f32;
                let max_h = DESK_GRID_MAX_ROWS
                    .saturating_sub(drag.orig_y)
                    .min(DESK_GRID_MAX_H)
                    .max(drag.min_h) as f32;
                drag.target_w = raw_w.round().clamp(drag.min_w as f32, max_w) as u8;
                drag.target_h = raw_h.round().clamp(drag.min_h as f32, max_h) as u8;
            }
        }
        cx.notify();
    }

    fn commit_bento_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(ds) = self.monitors.desk_designer.as_mut() else {
            return false;
        };
        let Some(drag) = ds.drag.take() else {
            return false;
        };
        let moved = drag.target_x != drag.orig_x
            || drag.target_y != drag.orig_y
            || drag.target_w != drag.orig_w
            || drag.target_h != drag.orig_h;
        if moved {
            ds.push_undo();
            if let Some(m) = ds.modules.iter_mut().find(|m| m.id == drag.mod_id) {
                m.x = drag.target_x;
                m.y = drag.target_y;
                m.w = drag.target_w;
                m.h = drag.target_h;
            }
            resolve_desk_collisions(&mut ds.modules, Some(&drag.mod_id));
            ds.sync_dirty();
        }
        cx.notify();
        true
    }

    fn cancel_bento_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(ds) = self.monitors.desk_designer.as_mut() else {
            return false;
        };
        if ds.drag.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    fn commit_desk_designer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_desk_designer_ex(false, window, cx);
    }

    pub(in crate::frontend) fn commit_desk_designer_ex(
        &mut self,
        keep_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rtss_live = self.designer_rtss_live();
        if let Some(mut ds) = self.monitors.desk_designer.take() {
            set_designer_dirty(false);
            let pending = ds.pending.take();
            let saved_zoom = ds.zoom;
            let saved_tab = ds.palette_tab;
            sanitize_desk_modules(&mut ds.modules);
            enforce_desk_group_min_sizes(&mut ds.modules, |cat| {
                count_group_rows(
                    cat,
                    &ds.draft_metrics,
                    ds.draft_show_fps,
                    ds.draft_show_low_fps,
                    rtss_live,
                    ds.draft_rtss_frametime,
                    ds.draft_rtss_low_01,
                    ds.draft_rtss_avg,
                    ds.draft_rtss_api,
                    &ds.gpu_keys,
                    &ds.main_gpu_key,
                )
            });
            let mut next_mods = ds.modules;
            if !ds.hidden_fps_modules.is_empty()
                && ds
                    .hidden_fps_modules_anchor
                    .as_ref()
                    .is_some_and(|anchor| anchor == &next_mods)
            {
                next_mods.extend(ds.hidden_fps_modules);
                resolve_desk_collisions(&mut next_mods, None);
            }
            let is_minimal = ds.minimal_mode;
            let min_form = ds.minimal_form;
            let mut strip_groups = ds.strip_groups;
            if let Some(hidden_fps_strip) = ds.hidden_fps_strip_group
                && ds
                    .hidden_fps_strip_anchor
                    .as_ref()
                    .is_some_and(|anchor| anchor == &strip_groups)
            {
                strip_groups.push(hidden_fps_strip);
            }
            let strip_sep = ds.strip_separator;
            let show_fps = ds.draft_show_fps;
            let show_low_fps = ds.draft_show_low_fps;
            let rtss_ft = ds.draft_rtss_frametime;
            let rtss_01 = ds.draft_rtss_low_01;
            let rtss_avg = ds.draft_rtss_avg;
            let rtss_api = ds.draft_rtss_api;
            let fps_order = ds.draft_fps_order;
            let clock_sec = ds.draft_clock_show_seconds;
            let arranged_metrics =
                arrange(self.snapshot.as_deref(), &ds.draft_order, ds.draft_metrics);
            let next_order = ds.draft_order;
            self.send_alcor_update(
                move |a| {
                    a.desktop_minimal_mode = is_minimal;
                    if is_minimal {
                        a.desktop_minimal_modules = next_mods;
                        a.desktop_minimal_form = min_form;
                        a.desktop_minimal_strip_groups = strip_groups;
                        a.desktop_minimal_strip_separator = strip_sep;
                    } else {
                        a.desktop_modules = next_mods;
                    }
                    a.gamebar_show_fps = show_fps;
                    a.gamebar_show_low_fps = show_low_fps;
                    a.rtss.show_frametime = rtss_ft;
                    a.rtss.show_low_01_fps = rtss_01;
                    a.rtss.show_avg_fps = rtss_avg;
                    a.rtss.show_api = rtss_api;
                    a.desktop_fps_order = fps_order;
                    a.desktop_clock_show_seconds = clock_sec;
                },
                window,
                cx,
            );
            self.change_monitor(
                crate::frontend::monitors::MonitorPatch::Desktop(
                    crate::settings::DesktopMonitorPatch {
                        metrics: Some(arranged_metrics),
                        order: Some(next_order),
                        ..Default::default()
                    },
                ),
                window,
                cx,
            );
            if keep_open {
                self.open_desk_designer(cx);
                if let Some(reopened) = self.monitors.desk_designer.as_mut() {
                    reopened.zoom = saved_zoom;
                    reopened.palette_tab = saved_tab;
                }
            }
            self.finish_designer_pending(pending, window, cx);
        }
    }

    fn discard_desk_designer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut ds) = self.monitors.desk_designer.take() {
            set_designer_dirty(false);
            let pending = ds.pending.take();
            self.sync_monitors(Some(window), cx);
            cx.notify();
            self.finish_designer_pending(pending, window, cx);
        }
    }

    /// Renders the full-window Bento Layout Designer overlay when open.
    pub(in crate::frontend) fn desk_designer_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.desk_designer_render(false, window, cx)
    }

    /// Renders the real Bento / Minimal Grid / Minimal Strip Designer embedded
    /// directly inside the standalone Monitor Editor window (no modal scrim).
    pub(in crate::frontend) fn desk_designer_embedded(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.desk_designer_render(true, window, cx)
    }

    fn desk_designer_render(
        &self,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.monitors.desk_designer.as_ref()?;
        let p = self.nav.palette;
        let dark_app = p.ink.l > 0.5;
        let zoom = state.zoom.clamp(0.5, 1.5);
        let cell_w = (D_CELL_W * zoom).round();
        let cell_h = (D_CELL_H * zoom).round();
        let gap = (D_GAP * zoom).round().max(2.0);
        let step_x = cell_w + gap;
        let step_y = cell_h + gap;

        let mod_max_col = state
            .modules
            .iter()
            .map(|m| m.x.saturating_add(m.w))
            .max()
            .unwrap_or(DESK_GRID_COLS);
        let drag_max_col = state
            .drag
            .as_ref()
            .map(|d| d.target_x.saturating_add(d.target_w))
            .unwrap_or(0);
        let visible_cols = mod_max_col
            .max(drag_max_col)
            .saturating_add(2)
            .clamp(DESK_GRID_COLS, DESK_GRID_MAX_COLS);

        let mod_max_row = state
            .modules
            .iter()
            .map(|m| m.y.saturating_add(m.h))
            .max()
            .unwrap_or(11);
        let drag_max_row = state
            .drag
            .as_ref()
            .map(|d| d.target_y.saturating_add(d.target_h))
            .unwrap_or(0);
        let visible_rows = mod_max_row
            .max(drag_max_row)
            .saturating_add(2)
            .clamp(12, DESK_GRID_MAX_ROWS);

        let canvas_w = visible_cols as f32 * cell_w + (visible_cols - 1) as f32 * gap;
        let canvas_h = visible_rows as f32 * cell_h + (visible_rows - 1) as f32 * gap;

        let rtss_live = self.designer_rtss_live();
        let group_items_map = self.designer_group_items(rtss_live);
        let empty_group_hint = label("components.alcor.designer.emptyGroup");

        // Subtle grid guide cells — skip cells covered by a stationary card so
        // no square/smaller-radius grid corners poke out behind rounded module cards.
        let mut grid_cells: Vec<AnyElement> =
            Vec::with_capacity((visible_cols as usize) * (visible_rows as usize));
        let cell_bg = if dark_app {
            hsla(0., 0., 1., 0.03)
        } else {
            hsla(220. / 360., 0.20, 0.50, 0.045)
        };
        let cell_border = if dark_app {
            hsla(0., 0., 1., 0.07)
        } else {
            hsla(220. / 360., 0.20, 0.35, 0.09)
        };
        let show_fps_cards = self.held.settings.alcor.game_features_enabled;
        let dragging_id = state.drag.as_ref().map(|d| d.mod_id.as_str());
        for r in 0..visible_rows {
            for c in 0..visible_cols {
                let covered = state.modules.iter().any(|m| {
                    if dragging_id == Some(m.id.as_str())
                        || (!show_fps_cards && is_fps_desk_module(m))
                    {
                        return false;
                    }
                    c >= m.x
                        && c < m.x.saturating_add(m.w)
                        && r >= m.y
                        && r < m.y.saturating_add(m.h)
                });
                if covered {
                    continue;
                }
                grid_cells.push(
                    div()
                        .absolute()
                        .left(px(c as f32 * step_x))
                        .top(px(r as f32 * step_y))
                        .w(px(cell_w))
                        .h(px(cell_h))
                        .rounded(px((7. * zoom).max(4.)))
                        .bg(cell_bg)
                        .border_1()
                        .border_color(cell_border)
                        .into_any_element(),
                );
            }
        }

        // Snap ghost preview while dragging or resizing
        let snap_ghost: Option<AnyElement> = state.drag.as_ref().map(|d| {
            let gx = d.target_x as f32 * step_x;
            let gy = d.target_y as f32 * step_y;
            let gw = d.target_w as f32 * cell_w + (d.target_w.saturating_sub(1)) as f32 * gap;
            let gh = d.target_h as f32 * cell_h + (d.target_h.saturating_sub(1)) as f32 * gap;
            div()
                .absolute()
                .left(px(gx))
                .top(px(gy))
                .w(px(gw))
                .h(px(gh))
                .rounded(px(10.))
                .border_2()
                .border_color(p.accent)
                .bg(p.accent.opacity(0.16))
                .into_any_element()
        });

        // Module cards on the interactive canvas
        let mod_cards: Vec<AnyElement> = state
            .modules
            .iter()
            .filter(|m| show_fps_cards || !is_fps_desk_module(m))
            .map(|m| {
                let dragging_this = state.drag.as_ref().filter(|d| d.mod_id == m.id);
                let base_x = m.x as f32 * step_x;
                let base_y = m.y as f32 * step_y;
                let base_w = m.w as f32 * cell_w + (m.w.saturating_sub(1)) as f32 * gap;
                let base_h = m.h as f32 * cell_h + (m.h.saturating_sub(1)) as f32 * gap;
                let (mod_min_w, mod_min_h) = match &m.kind {
                    DeskModuleKind::Group { cat, cols } => {
                        desk_group_min_size(self.designer_group_row_count(cat, rtss_live), *cols)
                    }
                    DeskModuleKind::Curve { .. } => (4, 4),
                    DeskModuleKind::Kpi { .. } => (3, 2),
                };
                let (left, top, width, height) = if let Some(d) = dragging_this {
                    match d.mode {
                        DesignerDragMode::Move => {
                            let max_move_x =
                                (DESK_GRID_MAX_COLS.saturating_sub(d.orig_w)) as f32 * step_x;
                            let max_move_y =
                                (DESK_GRID_MAX_ROWS.saturating_sub(d.orig_h)) as f32 * step_y;
                            (
                                (base_x + d.delta_x).clamp(0.0, max_move_x),
                                (base_y + d.delta_y).clamp(0.0, max_move_y),
                                base_w,
                                base_h,
                            )
                        }
                        DesignerDragMode::Resize => {
                            let min_px_w =
                                d.min_w as f32 * cell_w + (d.min_w.saturating_sub(1)) as f32 * gap;
                            let min_px_h =
                                d.min_h as f32 * cell_h + (d.min_h.saturating_sub(1)) as f32 * gap;
                            let max_cells_w = DESK_GRID_MAX_COLS
                                .saturating_sub(d.orig_x)
                                .min(DESK_GRID_MAX_W)
                                .max(d.min_w);
                            let max_cells_h = DESK_GRID_MAX_ROWS
                                .saturating_sub(d.orig_y)
                                .min(DESK_GRID_MAX_H)
                                .max(d.min_h);
                            let max_px_w = max_cells_w as f32 * cell_w
                                + (max_cells_w.saturating_sub(1)) as f32 * gap;
                            let max_px_h = max_cells_h as f32 * cell_h
                                + (max_cells_h.saturating_sub(1)) as f32 * gap;
                            (
                                base_x,
                                base_y,
                                (base_w + d.delta_x).clamp(min_px_w, max_px_w),
                                (base_h + d.delta_y).clamp(min_px_h, max_px_h),
                            )
                        }
                    }
                } else {
                    (base_x, base_y, base_w, base_h)
                };

                let card_unavail: Option<DesignerItemBlock> = match &m.kind {
                    DeskModuleKind::Group { cat, .. } => group_items_map
                        .get(cat.as_str())
                        .is_none_or(|v| v.is_empty())
                        .then_some(DesignerItemBlock::UncheckedGroup),
                    DeskModuleKind::Curve { metric } | DeskModuleKind::Kpi { metric } => {
                        self.designer_metric_unavailable(metric, rtss_live)
                    }
                };

                let (title, cat, group_cols) = match &m.kind {
                    DeskModuleKind::Group { cat, cols } => {
                        let t = if let Some(idx_str) = cat.strip_prefix("gpu:")
                            && let Ok(idx) = idx_str.parse::<usize>()
                        {
                            format!("GPU {idx}")
                        } else {
                            match cat.as_str() {
                                "fps" => label("components.metrics.fpsGroup"),
                                other => label(&format!("components.metrics.group.{other}")),
                            }
                        };
                        (t, cat.clone(), Some((*cols).clamp(1, 4)))
                    }
                    DeskModuleKind::Curve { metric } => {
                        let (t, c, _) = designer_metric_info(metric);
                        (t, c, None)
                    }
                    DeskModuleKind::Kpi { metric } => {
                        let (t, c, _) = designer_metric_info(metric);
                        (t, c, None)
                    }
                };
                let accent = designer_cat_color(&cat);
                let card_bg = if dark_app {
                    hsla(222. / 360., 0.24, 0.16, 0.96)
                } else {
                    hsla(0., 0., 1., 0.98)
                };
                let id_move = m.id.clone();
                let id_resize = m.id.clone();
                let id_del = m.id.clone();
                let id_cols = m.id.clone();
                let (mx, my, mw, mh) = (m.x, m.y, m.w, m.h);

                // Live preview body inside each canvas card
                let preview_body: AnyElement = match &m.kind {
                    DeskModuleKind::Curve { .. } => {
                        let stroke = accent;
                        let fill_c = accent.opacity(0.20);
                        div()
                            .w_full()
                            .flex_1()
                            .min_h(px(16.))
                            .p(px(2.))
                            .child(
                                canvas(
                                    |_, _, _| {},
                                    move |bounds, _, window, _| {
                                        let w = f32::from(bounds.size.width);
                                        let h = f32::from(bounds.size.height);
                                        if w <= 8. || h <= 8. {
                                            return;
                                        }
                                        let x0 = f32::from(bounds.origin.x);
                                        let y0 = f32::from(bounds.origin.y);
                                        let pts = [
                                            0.28f32, 0.42, 0.36, 0.58, 0.52, 0.74, 0.64, 0.80, 0.68,
                                        ];
                                        let mut fp = PathBuilder::fill();
                                        fp.move_to(point(px(x0), px(y0 + h)));
                                        let mut sp = PathBuilder::stroke(px(1.8));
                                        for (i, &v) in pts.iter().enumerate() {
                                            let fx = i as f32 / (pts.len() - 1) as f32;
                                            let pt = point(
                                                px(x0 + fx * w),
                                                px(y0 + h - v * (h - 4.0) - 2.0),
                                            );
                                            fp.line_to(pt);
                                            if i == 0 {
                                                sp.move_to(pt);
                                            } else {
                                                sp.line_to(pt);
                                            }
                                        }
                                        fp.line_to(point(px(x0 + w), px(y0 + h)));
                                        fp.close();
                                        if let Ok(b) = fp.build() {
                                            window.paint_path(b, fill_c);
                                        }
                                        if let Ok(b) = sp.build() {
                                            window.paint_path(b, stroke);
                                        }
                                    },
                                )
                                .size_full(),
                            )
                            .into_any_element()
                    }
                    DeskModuleKind::Group { cat, cols } => {
                        let cols = (*cols).clamp(1, 4);
                        let items = group_items_map
                            .get(cat.as_str())
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        if items.is_empty() {
                            div()
                                .flex_1()
                                .pr(px(14.))
                                .flex()
                                .items_center()
                                .text_size(theme::font(11.))
                                .line_height(px(15.))
                                .text_color(p.muted)
                                .child(empty_group_hint.clone())
                                .into_any_element()
                        } else {
                            let pill_bg = accent.opacity(if dark_app { 0.16 } else { 0.10 });
                            let pill_border = accent.opacity(if dark_app { 0.32 } else { 0.24 });
                            div()
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .pr(px(12.))
                                .grid()
                                .grid_cols(cols as u16)
                                .gap(px(4.))
                                .content_start()
                                .children(items.iter().map(|item| {
                                    div()
                                        .min_w_0()
                                        .px(px(5.))
                                        .py(px(2.))
                                        .rounded(px(5.))
                                        .bg(pill_bg)
                                        .border_1()
                                        .border_color(pill_border)
                                        .text_size(theme::font(10.5))
                                        .line_height(px(14.))
                                        .text_color(p.ink)
                                        .truncate()
                                        .child(item.clone())
                                }))
                                .into_any_element()
                        }
                    }
                    DeskModuleKind::Kpi { metric } => {
                        let (_, _, _unit) = designer_metric_info(metric);
                        let sample = live_metric_reading(
                            self.snapshot.as_deref(),
                            metric,
                            state.draft_clock_show_seconds,
                        );
                        div()
                            .flex_1()
                            .pr(px(14.))
                            .flex()
                            .items_center()
                            .text_size(theme::font(if mh >= 3 { 17. } else { 14. }))
                            .font_weight(FontWeight::BOLD)
                            .line_height(px(20.))
                            .text_color(p.ink)
                            .truncate()
                            .child(sample)
                            .into_any_element()
                    }
                };

                let cols_pill: Option<AnyElement> = group_cols.map(|cols| {
                    let cols_tip = label("components.alcor.designer.colsTip");
                    div()
                        .id(SharedString::from(format!("designer-cols-{}", m.id)))
                        .flex_shrink_0()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(accent.opacity(if dark_app { 0.22 } else { 0.14 }))
                        .border_1()
                        .border_color(accent.opacity(0.35))
                        .hover(move |s| s.bg(accent.opacity(0.28)))
                        .text_size(theme::font(10.))
                        .line_height(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .cursor_pointer()
                        .tooltip(move |window, cx| widgets::tooltip(cols_tip.clone(), window, cx))
                        .child(tr!("components.alcor.designer.colsBadge", n = cols))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let rtss_now = this.designer_rtss_live();
                                // Compute cat & next cols first, then query count cleanly
                                let info = this.monitors.desk_designer.as_ref().and_then(|ds| {
                                    ds.modules.iter().find(|item| item.id == id_cols).and_then(
                                        |item| match &item.kind {
                                            DeskModuleKind::Group { cat, cols } => {
                                                Some((cat.clone(), *cols))
                                            }
                                            _ => None,
                                        },
                                    )
                                });
                                if let Some((cat_name, cur_cols)) = info {
                                    let row_cnt =
                                        this.designer_group_row_count(&cat_name, rtss_now);
                                    let max_cols = (row_cnt.clamp(1, 4)) as u8;
                                    let next_cols = if cur_cols >= max_cols {
                                        1
                                    } else {
                                        cur_cols + 1
                                    };
                                    let (req_w, req_h) = desk_group_min_size(row_cnt, next_cols);
                                    if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                        ds.push_undo();
                                        if let Some(item) =
                                            ds.modules.iter_mut().find(|item| item.id == id_cols)
                                        {
                                            if let DeskModuleKind::Group { cols, .. } =
                                                &mut item.kind
                                            {
                                                *cols = next_cols;
                                            }
                                            // Bidirectionally fit width & height to the chosen column count
                                            // so switching columns never leaves stale excess height or width.
                                            item.w = req_w.min(DESK_GRID_MAX_W);
                                            item.h = req_h.min(DESK_GRID_MAX_H);
                                            item.x = item
                                                .x
                                                .min(DESK_GRID_MAX_COLS.saturating_sub(item.w));
                                        }
                                        resolve_desk_collisions(&mut ds.modules, Some(&id_cols));
                                        ds.sync_dirty();
                                        cx.notify();
                                    }
                                }
                            }),
                        )
                        .into_any_element()
                });

                let status_pill: Option<AnyElement> = card_unavail.map(|reason| {
                    div()
                        .flex_shrink_0()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(p.stroke)
                        .text_size(theme::font(9.5))
                        .line_height(px(13.))
                        .text_color(p.muted)
                        .child(reason.badge_text())
                        .into_any_element()
                });

                let id_move_touch = m.id.clone();
                let id_resize_touch = m.id.clone();
                let has_cols_pill = group_cols.is_some();
                let touch_owner_card = cx.entity().downgrade();
                let touch_owner_rsz = cx.entity().downgrade();

                div()
                    .id(SharedString::from(format!("designer-mod-{}", m.id)))
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(10.))
                    .overflow_hidden()
                    .bg(card_bg)
                    .border_1()
                    .border_color(if dragging_this.is_some() {
                        p.accent
                    } else if card_unavail.is_some() {
                        p.stroke_strong
                    } else {
                        accent.opacity(0.55)
                    })
                    .px(px(7.))
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                let start_scroll = ds.canvas_scroll.offset();
                                ds.drag = Some(DesignerDrag {
                                    mod_id: id_move.clone(),
                                    mode: DesignerDragMode::Move,
                                    is_touch: false,
                                    start_pointer: ev.position,
                                    start_scroll,
                                    orig_x: mx,
                                    orig_y: my,
                                    orig_w: mw,
                                    orig_h: mh,
                                    min_w: mod_min_w,
                                    min_h: mod_min_h,
                                    target_x: mx,
                                    target_y: my,
                                    target_w: mw,
                                    target_h: mh,
                                    delta_x: 0.0,
                                    delta_y: 0.0,
                                });
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.))
                            .pr(px(18.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(6.5))
                                            .rounded_full()
                                            .bg(if card_unavail.is_some() {
                                                p.muted
                                            } else {
                                                accent
                                            })
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::font(11.5))
                                            .line_height(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if card_unavail.is_some() {
                                                p.muted
                                            } else {
                                                p.ink
                                            })
                                            .truncate()
                                            .child(title),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.))
                                    .children(status_pill)
                                    .children(cols_pill)
                                    .when(
                                        card_unavail.is_none() && (mw >= 4 || group_cols.is_none()),
                                        |d| {
                                            d.child(
                                                div()
                                                    .text_size(theme::font(10.))
                                                    .line_height(px(13.))
                                                    .text_color(p.muted)
                                                    .child(format!("{mw}×{mh}")),
                                            )
                                        },
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .when(card_unavail.is_some(), |d| d.opacity(0.48))
                            .child(preview_body),
                    )
                    // Remove button (top-right)
                    .child(
                        div()
                            .id(SharedString::from(format!("designer-del-{}", m.id)))
                            .absolute()
                            .top(px(5.))
                            .right(px(5.))
                            .size(px(18.))
                            .rounded_full()
                            .bg(p.layer)
                            .hover(|s| {
                                s.bg(hsla(354. / 360., 0.80, 0.54, 1.0))
                                    .text_color(hsla(0., 0., 1., 1.))
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .cursor_pointer()
                            .child("×")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                        ds.push_undo();
                                        ds.modules.retain(|item| item.id != id_del);
                                        compact_desk_top_rows(&mut ds.modules);
                                        ds.sync_dirty();
                                        cx.notify();
                                    }
                                }),
                            ),
                    )
                    // Subtle resize corner grip (bottom-right, mouse + touch)
                    .child(
                        div()
                            .id(SharedString::from(format!("designer-rsz-{}", m.id)))
                            .absolute()
                            .bottom(px(1.))
                            .right(px(2.))
                            .size(px(20.))
                            .rounded(px(4.))
                            .flex()
                            .items_end()
                            .justify_end()
                            .pb(px(1.))
                            .pr(px(2.))
                            .text_size(px(9.))
                            .text_color(p.muted.opacity(0.55))
                            .hover(move |s| s.text_color(p.accent))
                            .cursor_nwse_resize()
                            .child("◢")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                        let start_scroll = ds.canvas_scroll.offset();
                                        ds.drag = Some(DesignerDrag {
                                            mod_id: id_resize.clone(),
                                            mode: DesignerDragMode::Resize,
                                            is_touch: false,
                                            start_pointer: ev.position,
                                            start_scroll,
                                            orig_x: mx,
                                            orig_y: my,
                                            orig_w: mw,
                                            orig_h: mh,
                                            min_w: mod_min_w,
                                            min_h: mod_min_h,
                                            target_x: mx,
                                            target_y: my,
                                            target_w: mw,
                                            target_h: mh,
                                            delta_x: 0.0,
                                            delta_y: 0.0,
                                        });
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                canvas(
                                    |bounds, _, _| bounds,
                                    move |bounds, _, window, _| {
                                        let owner = touch_owner_rsz.clone();
                                        let id_t = id_resize_touch.clone();
                                        window.on_mouse_event(
                                            move |ev: &TouchDragEvent, phase, window, cx| {
                                                if phase == DispatchPhase::Bubble
                                                    && ev.phase == TouchPhase::Started
                                                    && !window.default_prevented()
                                                    && bounds.contains(&ev.position)
                                                {
                                                    let mut claimed = false;
                                                    let _ = owner.update(cx, |this, cx| {
                                                        if let Some(ds) =
                                                            this.monitors.desk_designer.as_mut()
                                                        {
                                                            let vp = ds.canvas_scroll.bounds();
                                                            if vp.size.width > px(0.)
                                                                && !vp.contains(&ev.position)
                                                            {
                                                                return;
                                                            }
                                                            let start_scroll =
                                                                ds.canvas_scroll.offset();
                                                            ds.drag = Some(DesignerDrag {
                                                                mod_id: id_t.clone(),
                                                                mode: DesignerDragMode::Resize,
                                                                is_touch: true,
                                                                start_pointer: ev.position,
                                                                start_scroll,
                                                                orig_x: mx,
                                                                orig_y: my,
                                                                orig_w: mw,
                                                                orig_h: mh,
                                                                min_w: mod_min_w,
                                                                min_h: mod_min_h,
                                                                target_x: mx,
                                                                target_y: my,
                                                                target_w: mw,
                                                                target_h: mh,
                                                                delta_x: 0.0,
                                                                delta_y: 0.0,
                                                            });
                                                            claimed = true;
                                                            cx.notify();
                                                        }
                                                    });
                                                    if claimed {
                                                        window.prevent_default();
                                                        cx.stop_propagation();
                                                    }
                                                }
                                            },
                                        );
                                    },
                                )
                                .absolute()
                                .inset_0(),
                            ),
                    )
                    // Top-layer coordinate-based touch drag detector for Bento card body
                    // (uses bounds.contains without a blocking hitbox so child clicks stay intact)
                    .child(
                        canvas(
                            |bounds, _, _| bounds,
                            move |bounds, _, window, _| {
                                let owner = touch_owner_card.clone();
                                let id_t = id_move_touch.clone();
                                window.on_mouse_event(
                                    move |ev: &TouchDragEvent, phase, window, cx| {
                                        if phase == DispatchPhase::Bubble
                                            && ev.phase == TouchPhase::Started
                                            && !window.default_prevented()
                                            && bounds.contains(&ev.position)
                                        {
                                            let px_x = f32::from(ev.position.x);
                                            let px_y = f32::from(ev.position.y);
                                            let right = f32::from(bounds.right());
                                            let top_b = f32::from(bounds.top());
                                            let bottom = f32::from(bounds.bottom());
                                            // Leave top-right delete/cols controls and bottom-right resize grip untouched.
                                            if px_x >= right - 26.0 && px_y <= top_b + 26.0 {
                                                return;
                                            }
                                            if has_cols_pill
                                                && px_x >= right - 72.0
                                                && px_y <= top_b + 26.0
                                            {
                                                return;
                                            }
                                            if px_x >= right - 24.0 && px_y >= bottom - 24.0 {
                                                return;
                                            }
                                            let mut claimed = false;
                                            let _ = owner.update(cx, |this, cx| {
                                                if let Some(ds) =
                                                    this.monitors.desk_designer.as_mut()
                                                {
                                                    let vp = ds.canvas_scroll.bounds();
                                                    if vp.size.width > px(0.)
                                                        && !vp.contains(&ev.position)
                                                    {
                                                        return;
                                                    }
                                                    let start_scroll = ds.canvas_scroll.offset();
                                                    ds.drag = Some(DesignerDrag {
                                                        mod_id: id_t.clone(),
                                                        mode: DesignerDragMode::Move,
                                                        is_touch: true,
                                                        start_pointer: ev.position,
                                                        start_scroll,
                                                        orig_x: mx,
                                                        orig_y: my,
                                                        orig_w: mw,
                                                        orig_h: mh,
                                                        min_w: mod_min_w,
                                                        min_h: mod_min_h,
                                                        target_x: mx,
                                                        target_y: my,
                                                        target_w: mw,
                                                        target_h: mh,
                                                        delta_x: 0.0,
                                                        delta_y: 0.0,
                                                    });
                                                    claimed = true;
                                                    cx.notify();
                                                }
                                            });
                                            if claimed {
                                                window.prevent_default();
                                                cx.stop_propagation();
                                            }
                                        }
                                    },
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .into_any_element()
            })
            .collect();

        // Right-side "+ Add Module" palette
        let tab_btn = |tab: DesignerPaletteTab, id: &'static str, lbl_key: &'static str| {
            let active = state.palette_tab == tab;
            Button::new(id)
                .flex_1()
                .h(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme::font(12.))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .bg(if active { p.accent } else { p.layer })
                .text_color(if active {
                    hsla(0., 0., 1., 0.98)
                } else {
                    p.ink
                })
                .child(label(lbl_key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(ds) = this.monitors.desk_designer.as_mut() {
                        ds.palette_tab = tab;
                        ds.palette_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    }
                }))
        };

        let canvas_full = state.modules.len() >= DESK_MAX_MODULES;
        let has_battery = self
            .snapshot
            .as_deref()
            .is_some_and(|s| !s.hardware.batteries.is_empty());
        let gpu_devs = devices(self.snapshot.as_deref(), "gpu");
        let multi_gpu = gpu_devs.len() > 1;
        let palette_items: Vec<AnyElement> = match state.palette_tab {
            DesignerPaletteTab::Group => {
                // Dynamic group list: splits multi-GPU into independent `GPU 0`, `GPU 1`, ...
                // cards in exact Windows Task Manager order, and hides `Battery` on desktop PCs.
                let mut dynamic_groups: Vec<(String, String, String)> = Vec::with_capacity(10);
                dynamic_groups.push((
                    "cpu".to_string(),
                    label("components.metrics.group.cpu"),
                    String::new(),
                ));
                if multi_gpu {
                    for (idx, dev) in gpu_devs.iter().enumerate() {
                        dynamic_groups.push((
                            format!("gpu:{idx}"),
                            format!("GPU {idx}"),
                            dev.title.clone(),
                        ));
                    }
                } else {
                    dynamic_groups.push((
                        "gpu".to_string(),
                        label("components.metrics.group.gpu"),
                        gpu_devs
                            .first()
                            .map(|d| d.title.clone())
                            .unwrap_or_default(),
                    ));
                }
                dynamic_groups.push((
                    "memory".to_string(),
                    label("components.metrics.group.memory"),
                    String::new(),
                ));
                dynamic_groups.push((
                    "disk".to_string(),
                    label("components.metrics.group.disk"),
                    String::new(),
                ));
                dynamic_groups.push((
                    "network".to_string(),
                    label("components.metrics.group.network"),
                    String::new(),
                ));
                if self.held.settings.alcor.game_features_enabled {
                    dynamic_groups.push((
                        "fps".to_string(),
                        label("components.metrics.fpsGroup"),
                        String::new(),
                    ));
                }
                let has_checked_bat = state.draft_metrics.iter().any(|r| {
                    matches!(
                        r.metric,
                        Metric::Battery | Metric::BatteryPower | Metric::BatteryRemaining
                    )
                });
                if has_battery || has_checked_bat {
                    dynamic_groups.push((
                        "battery".to_string(),
                        label("components.metrics.group.battery"),
                        String::new(),
                    ));
                }
                dynamic_groups.push((
                    "time".to_string(),
                    label("components.metrics.group.time"),
                    String::new(),
                ));
                dynamic_groups.push((
                    "other".to_string(),
                    label("components.metrics.group.other"),
                    String::new(),
                ));

                let mut out: Vec<AnyElement> = Vec::with_capacity(dynamic_groups.len() + 1);
                out.push(
                    div()
                        .px(px(2.))
                        .pb(px(2.))
                        .text_size(theme::font(11.))
                        .line_height(px(16.))
                        .text_color(p.muted)
                        .child(label("components.alcor.designer.groupTabHint"))
                        .into_any_element(),
                );
                let all_kinds = desk_arranged(&state.draft_order);
                let expand_hint = label("components.alcor.designer.expandToSelect");
                for (cat_key, display_title, hw_sub) in dynamic_groups {
                    let accent = designer_cat_color(&cat_key);
                    let group_items = group_items_map
                        .get(cat_key.as_str())
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let group_empty = group_items.is_empty();
                    let already_added = state.modules.iter().any(|m| {
                        matches!(&m.kind, DeskModuleKind::Group { cat: c, .. } if c.eq_ignore_ascii_case(&cat_key))
                    });
                    let block = if group_empty {
                        Some(DesignerItemBlock::UncheckedGroup)
                    } else if already_added {
                        Some(DesignerItemBlock::AlreadyAdded)
                    } else if canvas_full {
                        Some(DesignerItemBlock::CanvasFull)
                    } else {
                        None
                    };
                    let is_expanded = state.expanded_group.as_deref() == Some(cat_key.as_str());
                    let configured_list = if group_empty {
                        expand_hint.clone()
                    } else {
                        tr!(
                            "components.alcor.designer.configuredSummary",
                            items = group_items.join(" · ")
                        )
                    };

                    let cat_for_add = cat_key.clone();
                    let add_control: AnyElement = if let Some(reason) = block {
                        let tip = reason.hover_tip();
                        div()
                            .id(SharedString::from(format!("designer-grp-badge-{cat_key}")))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(p.stroke)
                            .text_size(theme::font(10.5))
                            .line_height(px(14.))
                            .text_color(p.muted)
                            .flex_shrink_0()
                            .when(!tip.is_empty(), |d| {
                                d.tooltip(move |window, cx| {
                                    widgets::tooltip(tip.clone(), window, cx)
                                })
                            })
                            .child(reason.badge_text())
                            .into_any_element()
                    } else {
                        Button::new(SharedString::from(format!("designer-add-grp-{cat_key}")))
                            .px(px(8.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(p.accent.opacity(0.45))
                            .bg(p.accent.opacity(0.12))
                            .hover(move |s| s.bg(p.accent.opacity(0.22)))
                            .text_size(theme::font(11.))
                            .line_height(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.accent)
                            .flex_shrink_0()
                            .cursor_pointer()
                            .child(label("components.alcor.designer.addAction"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let rtss_now = this.designer_rtss_live();
                                let row_cnt = this.designer_group_row_count(&cat_for_add, rtss_now);
                                let (min_w, min_h) = desk_group_min_size(row_cnt, 1);
                                let add_w = min_w.min(DESK_GRID_MAX_W);
                                let add_h = min_h.min(DESK_GRID_MAX_H);
                                if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                    if ds.modules.len() >= DESK_MAX_MODULES {
                                        return;
                                    }
                                    ds.push_undo();
                                    let (fx, fy) = find_free_desk_slot(&ds.modules, add_w, add_h);
                                    ds.next_id += 1;
                                    ds.modules.push(DeskModule {
                                        id: format!("m{}", ds.next_id),
                                        kind: DeskModuleKind::Group {
                                            cat: cat_for_add.clone(),
                                            cols: 1,
                                        },
                                        x: fx,
                                        y: fy,
                                        w: add_w,
                                        h: add_h,
                                    });
                                    ds.sync_dirty();
                                    cx.notify();
                                }
                            }))
                            .into_any_element()
                    };

                    let expanded_body: Option<AnyElement> = is_expanded.then(|| {
                        let mut rows_ui: Vec<AnyElement> = Vec::new();
                        let move_btn =
                            |btn_id: String,
                             glyph: &'static str,
                             enabled_mv: bool,
                             on_press: Box<dyn Fn(&mut Desktop, &mut Context<Desktop>)>|
                             -> AnyElement {
                                Button::new(SharedString::from(btn_id))
                                    .size(px(20.))
                                    .rounded(px(4.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(theme::font(10.5))
                                    .text_color(if enabled_mv {
                                        p.muted
                                    } else {
                                        p.muted.opacity(0.3)
                                    })
                                    .when(enabled_mv, |b| {
                                        b.cursor_pointer()
                                            .hover(move |s| s.bg(p.hover).text_color(p.ink))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                on_press(this, cx);
                                            }))
                                    })
                                    .when(!enabled_mv, |b| b.disabled(true).cursor_default())
                                    .child(glyph)
                                    .into_any_element()
                            };

                        let gpu_cat_idx: Option<usize> = cat_key
                            .strip_prefix("gpu:")
                            .and_then(|s| s.parse::<usize>().ok());
                        let base_kind_key: &str = if gpu_cat_idx.is_some() {
                            "gpu"
                        } else {
                            cat_key.as_str()
                        };

                        if cat_key == "fps" {
                            let total_fps = state.draft_fps_order.len();
                            for (f_idx, key) in state.draft_fps_order.iter().enumerate() {
                                let item_disabled = fps_metric_is_rtss_only(key) && !rtss_live;
                                let on = state.fps_enabled(key) && !item_disabled;
                                let lbl = fps_metric_label(key);
                                let key_toggle = key.clone();
                                let key_up = key.clone();
                                let key_dn = key.clone();
                                let tip = if item_disabled {
                                    label("components.alcor.designer.tipNeedsRtss")
                                } else {
                                    label(&format!("components.alcor.metricTip.{key}"))
                                };
                                let check_row = Button::new(SharedString::from(format!(
                                    "designer-grp-fps-chk-{key}"
                                )))
                                .flex_1()
                                .min_w_0()
                                .h(px(26.))
                                .px(px(6.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_start()
                                .gap(px(7.))
                                .text_size(theme::font(12.))
                                .text_color(if item_disabled {
                                    p.muted
                                } else if on {
                                    p.ink
                                } else {
                                    p.muted
                                })
                                .tooltip(move |window, cx| {
                                    widgets::tooltip(tip.clone(), window, cx)
                                })
                                .when(item_disabled, |b| {
                                    b.disabled(true).opacity(0.45).cursor_default()
                                })
                                .when(!item_disabled, |b| {
                                    b.cursor_pointer().hover(move |s| s.bg(p.hover)).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let rtss_now = this.designer_rtss_live();
                                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                                ds.push_undo();
                                                ds.toggle_fps_key(&key_toggle);
                                                let metrics = ds.draft_metrics.clone();
                                                let sf = ds.draft_show_fps;
                                                let sl = ds.draft_show_low_fps;
                                                let rft = ds.draft_rtss_frametime;
                                                let r01 = ds.draft_rtss_low_01;
                                                let ravg = ds.draft_rtss_avg;
                                                let rapi = ds.draft_rtss_api;
                                                let gkeys = ds.gpu_keys.clone();
                                                let mgk = ds.main_gpu_key.clone();
                                                enforce_desk_group_min_sizes(
                                                    &mut ds.modules,
                                                    |c| {
                                                        count_group_rows(
                                                            c, &metrics, sf, sl, rtss_now, rft,
                                                            r01, ravg, rapi, &gkeys, &mgk,
                                                        )
                                                    },
                                                );
                                                resolve_desk_collisions(&mut ds.modules, None);
                                                ds.sync_dirty();
                                                cx.notify();
                                            }
                                        }),
                                    )
                                })
                                .child(self.check_box(on, item_disabled))
                                .child(div().min_w_0().truncate().child(lbl));

                                let up_b = move_btn(
                                    format!("designer-grp-fps-up-{key}"),
                                    "↑",
                                    f_idx > 0,
                                    Box::new(move |this, cx| {
                                        if let Some(ds) = this.monitors.desk_designer.as_mut()
                                            && let Some(pos) =
                                                ds.draft_fps_order.iter().position(|k| *k == key_up)
                                            && pos > 0
                                        {
                                            ds.push_undo();
                                            ds.draft_fps_order.swap(pos, pos - 1);
                                            ds.sync_dirty();
                                            cx.notify();
                                        }
                                    }),
                                );
                                let dn_b = move_btn(
                                    format!("designer-grp-fps-dn-{key}"),
                                    "↓",
                                    f_idx + 1 < total_fps,
                                    Box::new(move |this, cx| {
                                        if let Some(ds) = this.monitors.desk_designer.as_mut()
                                            && let Some(pos) =
                                                ds.draft_fps_order.iter().position(|k| *k == key_dn)
                                            && pos + 1 < ds.draft_fps_order.len()
                                        {
                                            ds.push_undo();
                                            ds.draft_fps_order.swap(pos, pos + 1);
                                            ds.sync_dirty();
                                            cx.notify();
                                        }
                                    }),
                                );
                                rows_ui.push(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.))
                                        .child(check_row)
                                        .child(up_b)
                                        .child(dn_b)
                                        .into_any_element(),
                                );
                            }
                            if !rtss_live {
                                rows_ui.push(
                                    div()
                                        .mt(px(4.))
                                        .px(px(8.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(p.background)
                                        .border_1()
                                        .border_color(p.stroke)
                                        .text_size(theme::font(11.))
                                        .line_height(px(16.))
                                        .text_color(p.muted)
                                        .child(label("components.alcor.designer.rtssGroupHint"))
                                        .into_any_element(),
                                );
                            }
                        } else if let Some(kind) = all_kinds.iter().find(|k| k.key == base_kind_key)
                        {
                            let all_opt_rows = self.option_rows(kind, &state.draft_metrics);
                            // For a specific GPU card (`gpu:0`, `gpu:1`), show ONLY that GPU's row!
                            let opt_rows: Vec<&OptionRow> = if let Some(gi) = gpu_cat_idx {
                                all_opt_rows.get(gi).into_iter().collect()
                            } else {
                                all_opt_rows.iter().collect()
                            };
                            let multi_dev = opt_rows.len() > 1;
                            let reorder_kind_key = kind.key;
                            for (row_idx, row) in opt_rows.iter().enumerate() {
                                if multi_dev {
                                    rows_ui.push(
                                        div()
                                            .pt(px(if row_idx == 0 { 0. } else { 6. }))
                                            .px(px(6.))
                                            .text_size(theme::font(11.))
                                            .line_height(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.muted)
                                            .truncate()
                                            .child(row.title.clone())
                                            .into_any_element(),
                                    );
                                }
                                let total_m = row.metrics.len();
                                let can_reorder = row_idx == 0 && total_m > 1;
                                let positions = crate::frontend::monitors::DeviceOrder::saved(
                                    &state.draft_order,
                                    &state.draft_metrics,
                                );
                                for (m_idx, &metric) in row.metrics.iter().enumerate() {
                                    let (_, on, next_texts) = self.toggled(
                                        &state.draft_metrics,
                                        &state.draft_order,
                                        &positions,
                                        row,
                                        metric,
                                    );
                                    let m_key = metric_key(metric);
                                    let opt_lbl =
                                        label(&format!("components.metric.{m_key}.option"));
                                    let tip = label(&format!("components.alcor.metricTip.{m_key}"));
                                    let check_row = Button::new(SharedString::from(format!(
                                        "designer-grp-chk-{cat_key}-{row_idx}-{m_key}"
                                    )))
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(26.))
                                    .px(px(6.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .justify_start()
                                    .gap(px(7.))
                                    .text_size(theme::font(12.))
                                    .text_color(if on { p.ink } else { p.muted })
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.hover))
                                    .tooltip(move |window, cx| {
                                        widgets::tooltip(tip.clone(), window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let rtss_now = this.designer_rtss_live();
                                        let next_readings: Vec<Reading> = next_texts
                                            .iter()
                                            .filter_map(|t| Reading::parse(t))
                                            .collect();
                                        if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                            ds.push_undo();
                                            ds.draft_metrics = next_readings;
                                            let metrics = ds.draft_metrics.clone();
                                            let sf = ds.draft_show_fps;
                                            let sl = ds.draft_show_low_fps;
                                            let rft = ds.draft_rtss_frametime;
                                            let r01 = ds.draft_rtss_low_01;
                                            let ravg = ds.draft_rtss_avg;
                                            let rapi = ds.draft_rtss_api;
                                            let gkeys = ds.gpu_keys.clone();
                                            let mgk = ds.main_gpu_key.clone();
                                            enforce_desk_group_min_sizes(&mut ds.modules, |c| {
                                                count_group_rows(
                                                    c, &metrics, sf, sl, rtss_now, rft, r01, ravg,
                                                    rapi, &gkeys, &mgk,
                                                )
                                            });
                                            resolve_desk_collisions(&mut ds.modules, None);
                                            ds.sync_dirty();
                                            cx.notify();
                                        }
                                    }))
                                    .child(self.check_box(on, false))
                                    .child(div().min_w_0().truncate().child(opt_lbl));

                                    let mut line = div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.))
                                        .child(check_row);
                                    if can_reorder {
                                        let up_b = move_btn(
                                            format!("designer-grp-up-{cat_key}-{m_key}"),
                                            "↑",
                                            m_idx > 0,
                                            Box::new(move |this, cx| {
                                                let snap = this.snapshot.clone();
                                                if let Some(ds) =
                                                    this.monitors.desk_designer.as_mut()
                                                {
                                                    ds.push_undo();
                                                    if move_metric_within_kind(
                                                        &mut ds.draft_order,
                                                        reorder_kind_key,
                                                        metric,
                                                        -1,
                                                    ) {
                                                        ds.draft_metrics = arrange(
                                                            snap.as_deref(),
                                                            &ds.draft_order,
                                                            ds.draft_metrics.clone(),
                                                        );
                                                        ds.sync_dirty();
                                                        cx.notify();
                                                    }
                                                }
                                            }),
                                        );
                                        let dn_b = move_btn(
                                            format!("designer-grp-dn-{cat_key}-{m_key}"),
                                            "↓",
                                            m_idx + 1 < total_m,
                                            Box::new(move |this, cx| {
                                                let snap = this.snapshot.clone();
                                                if let Some(ds) =
                                                    this.monitors.desk_designer.as_mut()
                                                {
                                                    ds.push_undo();
                                                    if move_metric_within_kind(
                                                        &mut ds.draft_order,
                                                        reorder_kind_key,
                                                        metric,
                                                        1,
                                                    ) {
                                                        ds.draft_metrics = arrange(
                                                            snap.as_deref(),
                                                            &ds.draft_order,
                                                            ds.draft_metrics.clone(),
                                                        );
                                                        ds.sync_dirty();
                                                        cx.notify();
                                                    }
                                                }
                                            }),
                                        );
                                        line = line.child(up_b).child(dn_b);
                                    }
                                    rows_ui.push(line.into_any_element());
                                }
                                if cat_key == "time" {
                                    let sec_on = state.draft_clock_show_seconds;
                                    rows_ui.push(
                                        Button::new("designer-grp-time-seconds")
                                            .w_full()
                                            .h(px(26.))
                                            .px(px(6.))
                                            .rounded(px(5.))
                                            .flex()
                                            .items_center()
                                            .justify_start()
                                            .gap(px(7.))
                                            .text_size(theme::font(12.))
                                            .text_color(if sec_on { p.ink } else { p.muted })
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(p.hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(ds) =
                                                    this.monitors.desk_designer.as_mut()
                                                {
                                                    ds.push_undo();
                                                    ds.draft_clock_show_seconds =
                                                        !ds.draft_clock_show_seconds;
                                                    ds.sync_dirty();
                                                    cx.notify();
                                                }
                                            }))
                                            .child(self.check_box(sec_on, false))
                                            .child(
                                                div().min_w_0().truncate().child(label(
                                                    "components.alcor.clock.showSeconds",
                                                )),
                                            )
                                            .into_any_element(),
                                    );
                                }
                            }
                        }

                        div()
                            .w_full()
                            .pt(px(8.))
                            .mt(px(4.))
                            .border_t_1()
                            .border_color(p.stroke)
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(rows_ui)
                            .into_any_element()
                    });

                    let cat_for_hdr = cat_key.clone();
                    out.push(
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(9.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(if is_expanded {
                                p.accent.opacity(0.45)
                            } else {
                                p.stroke
                            })
                            .bg(p.layer)
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "designer-grp-hdr-{cat_key}"
                                            )))
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(ds) =
                                                    this.monitors.desk_designer.as_mut()
                                                {
                                                    ds.expanded_group = if ds
                                                        .expanded_group
                                                        .as_deref()
                                                        == Some(cat_for_hdr.as_str())
                                                    {
                                                        None
                                                    } else {
                                                        Some(cat_for_hdr.clone())
                                                    };
                                                    cx.notify();
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .w(px(12.))
                                                    .text_size(theme::font(11.))
                                                    .text_color(p.muted)
                                                    .flex_shrink_0()
                                                    .child(if is_expanded { "▾" } else { "▸" }),
                                            )
                                            .child(
                                                div()
                                                    .size(px(8.))
                                                    .rounded_full()
                                                    .bg(if group_empty { p.muted } else { accent })
                                                    .flex_shrink_0(),
                                            )
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.5))
                                                    .line_height(px(18.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.ink)
                                                    .flex_shrink_0()
                                                    .child(display_title),
                                            )
                                            .when(!hw_sub.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .min_w_0()
                                                        .text_size(theme::font(10.5))
                                                        .text_color(p.muted)
                                                        .truncate()
                                                        .child(hw_sub),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .text_size(theme::font(10.5))
                                                    .text_color(p.muted)
                                                    .flex_shrink_0()
                                                    .child(if group_empty {
                                                        label("components.alcor.designer.badgeUnchecked")
                                                    } else {
                                                        tr!(
                                                            "components.alcor.designer.selectedCount",
                                                            n = group_items.len()
                                                        )
                                                    }),
                                            ),
                                    )
                                    .child(add_control),
                            )
                            .when(!is_expanded, |d| {
                                d.child(
                                    div()
                                        .w_full()
                                        .pl(px(18.))
                                        .text_size(theme::font(11.))
                                        .line_height(px(16.))
                                        .text_color(p.muted)
                                        .child(configured_list),
                                )
                            })
                            .children(expanded_body)
                            .into_any_element(),
                    );
                }
                out
            }
            DesignerPaletteTab::Curve | DesignerPaletteTab::Kpi => {
                let is_curve = state.palette_tab == DesignerPaletteTab::Curve;
                let main_gpu_idx = state
                    .gpu_keys
                    .iter()
                    .position(|k| k == &state.main_gpu_key)
                    .unwrap_or(0);
                // Unified hardware category sections across Curve & KPI tabs, matching Group tab:
                // on multi-GPU systems each GPU (`GPU 0 · <full name>`, `GPU 1 · <full name>`)
                // appears directly as its own section with no separate target-GPU switcher.
                let mut sections: Vec<(String, String, String, Option<usize>)> =
                    Vec::with_capacity(10);
                sections.push((
                    "cpu".to_string(),
                    "cpu".to_string(),
                    label("components.metrics.group.cpu"),
                    None,
                ));
                if multi_gpu {
                    for (gi, dev) in gpu_devs.iter().enumerate() {
                        let hdr = if dev.title.is_empty() {
                            format!("GPU {gi}")
                        } else {
                            format!("GPU {gi} · {}", dev.title)
                        };
                        sections.push((format!("gpu:{gi}"), "gpu".to_string(), hdr, Some(gi)));
                    }
                } else {
                    let hdr = gpu_devs
                        .first()
                        .filter(|d| !d.title.is_empty())
                        .map(|d| format!("{} · {}", label("components.metrics.group.gpu"), d.title))
                        .unwrap_or_else(|| label("components.metrics.group.gpu"));
                    sections.push(("gpu".to_string(), "gpu".to_string(), hdr, None));
                }
                sections.push((
                    "memory".to_string(),
                    "memory".to_string(),
                    label("components.metrics.group.memory"),
                    None,
                ));
                sections.push((
                    "disk".to_string(),
                    "disk".to_string(),
                    label("components.metrics.group.disk"),
                    None,
                ));
                sections.push((
                    "network".to_string(),
                    "network".to_string(),
                    label("components.metrics.group.network"),
                    None,
                ));
                if self.held.settings.alcor.game_features_enabled {
                    sections.push((
                        "fps".to_string(),
                        "fps".to_string(),
                        label("components.metrics.fpsGroup"),
                        None,
                    ));
                }
                if has_battery {
                    sections.push((
                        "battery".to_string(),
                        "battery".to_string(),
                        label("components.metrics.group.battery"),
                        None,
                    ));
                }
                if !is_curve {
                    sections.push((
                        "time".to_string(),
                        "time".to_string(),
                        label("components.metrics.group.time"),
                        None,
                    ));
                }

                let mut items_out: Vec<AnyElement> =
                    Vec::with_capacity(PALETTE_METRICS.len() + sections.len() + 6);
                for (sec_key, base_cat, sec_title, gpu_idx_opt) in sections {
                    let sec_entries: Vec<&PaletteEntry> = PALETTE_METRICS
                        .iter()
                        .filter(|e| {
                            e.cat == base_cat.as_str()
                                && !(is_curve && matches!(e.key, "batteryRemaining" | "clock"))
                        })
                        .collect();
                    if sec_entries.is_empty() {
                        continue;
                    }
                    let sec_accent = designer_cat_color(&sec_key);
                    let collapsed = state.collapsed_palette_cats.contains(&sec_key);
                    let sec_key_toggle = sec_key.clone();
                    items_out.push(
                        div()
                            .id(SharedString::from(format!(
                                "designer-pal-sec-{}-{sec_key}",
                                if is_curve { "c" } else { "k" }
                            )))
                            .w_full()
                            .pt(px(if items_out.is_empty() { 0. } else { 6. }))
                            .pb(px(2.))
                            .px(px(4.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                    if !ds.collapsed_palette_cats.remove(&sec_key_toggle) {
                                        ds.collapsed_palette_cats.insert(sec_key_toggle.clone());
                                    }
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .w(px(10.))
                                    .text_size(theme::font(10.5))
                                    .text_color(p.muted)
                                    .flex_shrink_0()
                                    .child(if collapsed { "▸" } else { "▾" }),
                            )
                            .child(
                                div()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(sec_accent)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(theme::font(11.5))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(sec_title),
                            )
                            .into_any_element(),
                    );
                    if collapsed {
                        continue;
                    }
                    for entry in sec_entries {
                        let effective_key = if let Some(gi) = gpu_idx_opt {
                            format!("{}:{gi}", entry.key)
                        } else {
                            entry.key.to_string()
                        };
                        let display_title = if let Some(gi) = gpu_idx_opt {
                            let base_lbl = label(entry.title_key);
                            let sub = base_lbl
                                .strip_prefix("GPU ")
                                .or_else(|| base_lbl.strip_prefix("GPU"))
                                .unwrap_or(&base_lbl)
                                .trim();
                            format!("GPU {gi} {sub}")
                        } else {
                            label(entry.title_key)
                        };
                        let accent = sec_accent;
                        let unavail = self.designer_metric_unavailable(entry.key, rtss_live);
                        let already_added = state.modules.iter().any(|m| match &m.kind {
                            DeskModuleKind::Curve { metric } if is_curve => {
                                metric.eq_ignore_ascii_case(&effective_key)
                                    || (gpu_idx_opt == Some(main_gpu_idx)
                                        && metric.eq_ignore_ascii_case(entry.key))
                            }
                            DeskModuleKind::Kpi { metric } if !is_curve => {
                                metric.eq_ignore_ascii_case(&effective_key)
                                    || (gpu_idx_opt == Some(main_gpu_idx)
                                        && metric.eq_ignore_ascii_case(entry.key))
                            }
                            _ => false,
                        });
                        let block = unavail
                            .or_else(|| already_added.then_some(DesignerItemBlock::AlreadyAdded))
                            .or_else(|| canvas_full.then_some(DesignerItemBlock::CanvasFull));
                        let disabled = block.is_some();
                        let right_badge: AnyElement = if let Some(reason) = block {
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(p.stroke)
                                .text_size(theme::font(10.5))
                                .line_height(px(15.))
                                .text_color(p.muted)
                                .flex_shrink_0()
                                .child(reason.badge_text())
                                .into_any_element()
                        } else {
                            div()
                                .text_size(theme::font(11.5))
                                .line_height(px(16.))
                                .text_color(p.accent)
                                .flex_shrink_0()
                                .child(format!("{} +", entry.unit))
                                .into_any_element()
                        };
                        let key_for_click = effective_key.clone();
                        items_out.push(
                            Button::new(SharedString::from(format!(
                                "designer-add-{}-{}",
                                if is_curve { "curve" } else { "kpi" },
                                effective_key
                            )))
                            .w_full()
                            .px(px(11.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(p.stroke)
                            .bg(p.layer)
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(5.))
                            .when(disabled, |b| {
                                let tip =
                                    block.map(DesignerItemBlock::hover_tip).unwrap_or_default();
                                b.disabled(true).opacity(0.48).cursor_default().when(
                                    !tip.is_empty(),
                                    |b| {
                                        b.tooltip(move |window, cx| {
                                            widgets::tooltip(tip.clone(), window, cx)
                                        })
                                    },
                                )
                            })
                            .when(!disabled, |b| {
                                b.cursor_pointer()
                                    .hover(move |s| s.border_color(p.accent).bg(p.hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                            if ds.modules.len() >= DESK_MAX_MODULES {
                                                return;
                                            }
                                            ds.push_undo();
                                            let (w, h) = if is_curve { (5, 5) } else { (3, 3) };
                                            let (fx, fy) = find_free_desk_slot(&ds.modules, w, h);
                                            ds.next_id += 1;
                                            let kind = if is_curve {
                                                DeskModuleKind::Curve {
                                                    metric: key_for_click.clone(),
                                                }
                                            } else {
                                                DeskModuleKind::Kpi {
                                                    metric: key_for_click.clone(),
                                                }
                                            };
                                            ds.modules.push(DeskModule {
                                                id: format!("m{}", ds.next_id),
                                                kind,
                                                x: fx,
                                                y: fy,
                                                w,
                                                h,
                                            });
                                            ds.sync_dirty();
                                            cx.notify();
                                        }
                                    }))
                            })
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .size(px(8.))
                                                    .rounded_full()
                                                    .bg(if disabled { p.muted } else { accent })
                                                    .flex_shrink_0(),
                                            )
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.5))
                                                    .line_height(px(18.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(if disabled {
                                                        p.muted
                                                    } else {
                                                        p.ink
                                                    })
                                                    .truncate()
                                                    .child(display_title),
                                            ),
                                    )
                                    .child(right_badge),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_size(theme::font(11.5))
                                    .line_height(px(17.5))
                                    .text_color(p.muted)
                                    .child(label(entry.tip_key)),
                            )
                            .into_any_element(),
                        );
                        if entry.key == "clock" {
                            let sec_on = state.draft_clock_show_seconds;
                            items_out.push(
                                Button::new("designer-kpi-time-seconds")
                                    .w_full()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(p.stroke)
                                    .bg(p.layer)
                                    .flex()
                                    .items_center()
                                    .justify_start()
                                    .gap(px(7.))
                                    .text_size(theme::font(12.))
                                    .text_color(if sec_on { p.ink } else { p.muted })
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                            ds.push_undo();
                                            ds.draft_clock_show_seconds =
                                                !ds.draft_clock_show_seconds;
                                            ds.sync_dirty();
                                            cx.notify();
                                        }
                                    }))
                                    .child(self.check_box(sec_on, false))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(label("components.alcor.clock.showSeconds")),
                                    )
                                    .into_any_element(),
                            );
                        }
                    }
                }
                items_out
            }
        };

        let is_dragging = state.drag.is_some();
        let _dirty = state.is_dirty();

        let mode_switcher: Option<AnyElement> = embedded.then(|| {
            let cur_idx = if !state.minimal_mode {
                0usize
            } else if state.minimal_form == MinimalLayoutForm::Grid {
                1usize
            } else {
                2usize
            };
            let modes = [
                (0usize, label("components.alcor.minimal.styleStandard")),
                (1usize, label("components.alcor.minimal.styleGrid")),
                (2usize, label("components.alcor.minimal.styleStrip")),
            ];
            div()
                .flex()
                .items_center()
                .p(px(2.))
                .gap(px(2.))
                .rounded(px(7.))
                .bg(p.layer_strong)
                .border_1()
                .border_color(p.stroke)
                .children(modes.into_iter().map(|(idx, text)| {
                    let sel = idx == cur_idx;
                    div()
                        .id(SharedString::from(format!("designer-emb-mode-{idx}")))
                        .px(px(11.))
                        .py(px(4.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(if sel { p.accent } else { hsla(0., 0., 0., 0.) })
                        .bg(if sel {
                            p.accent.opacity(if dark_app { 0.24 } else { 0.14 })
                        } else {
                            hsla(0., 0., 0., 0.)
                        })
                        .text_size(theme::font(12.))
                        .font_weight(if sel {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if sel { p.accent } else { p.muted })
                        .cursor_pointer()
                        .hover(move |s| {
                            if sel {
                                s
                            } else {
                                s.bg(p.hover).text_color(p.ink)
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if idx == cur_idx {
                                return;
                            }
                            let (min_mode, min_form) = match idx {
                                0 => (false, MinimalLayoutForm::Grid),
                                1 => (true, MinimalLayoutForm::Grid),
                                _ => (true, MinimalLayoutForm::Strip),
                            };
                            let fallback_mods = if min_mode {
                                this.held.settings.alcor.desktop_minimal_modules.clone()
                            } else {
                                this.held.settings.alcor.desktop_modules.clone()
                            };
                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                ds.push_undo();
                                let switching_minimal = ds.minimal_mode != min_mode;
                                ds.minimal_mode = min_mode;
                                if min_mode {
                                    ds.minimal_form = min_form;
                                }
                                if switching_minimal {
                                    ds.modules = if fallback_mods.is_empty() {
                                        if min_mode {
                                            crate::settings::default_minimal_grid_modules()
                                        } else {
                                            desk_template_modules("classic")
                                        }
                                    } else {
                                        fallback_mods
                                    };
                                    sanitize_desk_modules(&mut ds.modules);
                                    ds.hidden_fps_modules.clear();
                                    ds.hidden_fps_modules_anchor = None;
                                    if !ds.show_fps_modules {
                                        let mut visible = Vec::with_capacity(ds.modules.len());
                                        for m in std::mem::take(&mut ds.modules) {
                                            if is_fps_desk_module(&m) {
                                                ds.hidden_fps_modules.push(m);
                                            } else {
                                                visible.push(m);
                                            }
                                        }
                                        ds.modules = visible;
                                        if !ds.hidden_fps_modules.is_empty() {
                                            ds.hidden_fps_modules_anchor = Some(ds.modules.clone());
                                        }
                                    }
                                }
                                ds.sync_dirty();
                            }
                            this.sync_desk_monitor(cx);
                            this.notify_editor(cx);
                            cx.notify();
                        }))
                        .child(text)
                }))
                .into_any_element()
        });

        let dialog = div()
            .id("desk-designer-dialog")
            .occlude()
            .map(|d| {
                if embedded {
                    d.size_full().bg(p.background)
                } else {
                    d.w(px(980.))
                        .max_w(relative(0.96))
                        .h(px(660.))
                        .max_h(relative(0.92))
                        .rounded(px(14.))
                        .border_1()
                        .border_color(p.stroke_strong)
                        .bg(widgets::solid(p.background))
                }
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if this.handle_strip_drag_move(ev, cx) {
                    cx.stop_propagation();
                    return;
                }
                if this
                    .monitors
                    .desk_designer
                    .as_ref()
                    .and_then(|ds| ds.drag.as_ref())
                    .is_none_or(|d| d.is_touch)
                {
                    return;
                }
                // If left button was released outside the dialog, finish drag immediately instead of sticking!
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.commit_bento_drag(cx);
                    return;
                }
                this.update_bento_drag(ev.position, step_x, step_y, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.handle_strip_drag_up(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if this
                        .monitors
                        .desk_designer
                        .as_ref()
                        .and_then(|ds| ds.drag.as_ref())
                        .is_some_and(|d| !d.is_touch)
                    {
                        this.commit_bento_drag(cx);
                    }
                }),
            )
            // Global capture-phase touch drag handler for Bento Move & Resize
            .child({
                let touch_owner = cx.entity().downgrade();
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let owner = touch_owner.clone();
                        window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let _ = owner.update(cx, |this, cx| {
                                if this
                                    .monitors
                                    .desk_designer
                                    .as_ref()
                                    .and_then(|ds| ds.drag.as_ref())
                                    .is_none_or(|d| !d.is_touch)
                                {
                                    return;
                                }
                                match ev.phase {
                                    TouchPhase::Moved => {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                        this.update_bento_drag(ev.position, step_x, step_y, cx);
                                    }
                                    TouchPhase::Ended => {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                        this.commit_bento_drag(cx);
                                    }
                                    TouchPhase::Cancelled => {
                                        this.cancel_bento_drag(cx);
                                    }
                                    TouchPhase::Started => {}
                                }
                            });
                        });
                    },
                )
                .absolute()
                .size_0()
            })
            // Header — only shown in legacy modal overlay; in the standalone Monitor Editor,
            // mode switcher & preset badge blend into the single compact toolbar below and
            // Save / Save As live uniformly in the window titlebar.
            .when(!embedded, |d| {
                d.child(
                    div()
                        .rounded_t(px(13.))
                        .px(px(16.))
                        .py(px(12.))
                        .border_b_1()
                        .border_color(p.stroke)
                        .bg(p.layer)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .text_size(theme::font(15.))
                                                .line_height(px(21.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.ink)
                                                .child(label("components.alcor.designer.title")),
                                        )
                                        .child(
                                            div()
                                                .px(px(7.))
                                                .py(px(2.))
                                                .rounded(px(4.))
                                                .border_1()
                                                .border_color(p.stroke)
                                                .bg(p.layer)
                                                .text_size(theme::font(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.muted)
                                                .child(state.editing_preset_name.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(12.))
                                        .line_height(px(18.))
                                        .text_color(p.muted)
                                        .child(label(
                                            if state.minimal_mode
                                                && state.minimal_form == MinimalLayoutForm::Strip
                                            {
                                                "components.alcor.minimal.stripSubtitle"
                                            } else {
                                                "components.alcor.designer.subtitle"
                                            },
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .flex_shrink_0()
                                .child(
                                    self.btn_small(
                                        "designer-cancel",
                                        label("components.alcor.designer.cancel"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.request_close_desk_designer(cx);
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        "designer-save-as",
                                        label("components.alcor.designer.saveAsPreset"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.open_designer_save_as(window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        "designer-save",
                                        label("components.alcor.designer.saveCurrentPreset"),
                                        None,
                                        Tone::Accent,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.commit_desk_designer_ex(false, window, cx);
                                        },
                                    )),
                                ),
                        ),
                )
            })
            // Single blended toolbar — fixed 44px height across all 3 modes so switching
            // between Standard / Grid / Strip never shifts vertical layout.
            .child(
                div()
                    .h(px(44.))
                    .flex_shrink_0()
                    .px(px(16.))
                    .border_b_1()
                    .border_color(p.stroke)
                    .bg(p.background)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(if embedded {
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(mode_switcher)
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(p.stroke)
                                    .bg(p.layer)
                                    .text_size(theme::font(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(state.editing_preset_name.clone()),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .min_w_0()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .truncate()
                            .child(label(
                                if state.minimal_mode
                                    && state.minimal_form == MinimalLayoutForm::Strip
                                {
                                    "components.alcor.minimal.stripHint"
                                } else {
                                    "components.alcor.designer.canvasHint"
                                },
                            ))
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(
                                !(state.minimal_mode
                                    && state.minimal_form == MinimalLayoutForm::Strip),
                                |d| {
                                    let zoom_pct = (zoom * 100.0).round() as i32;
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.))
                                            .px(px(4.))
                                            .py(px(2.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(p.stroke)
                                            .bg(p.layer)
                                            .child(
                                                Button::new("designer-zoom-out")
                                                    .size(px(22.))
                                                    .rounded(px(4.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(theme::font(13.))
                                                    .text_color(p.ink)
                                                    .hover(move |s| s.bg(p.hover))
                                                    .cursor_pointer()
                                                    .child("−")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(ds) =
                                                            this.monitors.desk_designer.as_mut()
                                                        {
                                                            ds.zoom = ((ds.zoom - 0.1) * 10.0)
                                                                .round()
                                                                .clamp(5.0, 15.0)
                                                                / 10.0;
                                                            cx.notify();
                                                        }
                                                    })),
                                            )
                                            .child(
                                                Button::new("designer-zoom-reset")
                                                    .h(px(22.))
                                                    .px(px(6.))
                                                    .rounded(px(4.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(theme::font(11.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.ink)
                                                    .hover(move |s| s.bg(p.hover))
                                                    .cursor_pointer()
                                                    .child(format!("{zoom_pct}%"))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(ds) =
                                                            this.monitors.desk_designer.as_mut()
                                                        {
                                                            ds.zoom = 1.0;
                                                            cx.notify();
                                                        }
                                                    })),
                                            )
                                            .child(
                                                Button::new("designer-zoom-in")
                                                    .size(px(22.))
                                                    .rounded(px(4.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(theme::font(13.))
                                                    .text_color(p.ink)
                                                    .hover(move |s| s.bg(p.hover))
                                                    .cursor_pointer()
                                                    .child("+")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(ds) =
                                                            this.monitors.desk_designer.as_mut()
                                                        {
                                                            ds.zoom = ((ds.zoom + 0.1) * 10.0)
                                                                .round()
                                                                .clamp(5.0, 15.0)
                                                                / 10.0;
                                                            cx.notify();
                                                        }
                                                    })),
                                            )
                                            .child(
                                                Button::new("designer-zoom-fit")
                                                    .h(px(22.))
                                                    .px(px(7.))
                                                    .rounded(px(4.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(theme::font(11.))
                                                    .text_color(p.accent)
                                                    .hover(move |s| s.bg(p.hover))
                                                    .cursor_pointer()
                                                    .child(label(
                                                        "components.alcor.designer.zoomFit",
                                                    ))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(ds) =
                                                            this.monitors.desk_designer.as_mut()
                                                        {
                                                            let max_c = ds
                                                                .modules
                                                                .iter()
                                                                .map(|m| m.x.saturating_add(m.w))
                                                                .max()
                                                                .unwrap_or(DESK_GRID_COLS)
                                                                .max(4);
                                                            let max_r = ds
                                                                .modules
                                                                .iter()
                                                                .map(|m| m.y.saturating_add(m.h))
                                                                .max()
                                                                .unwrap_or(8)
                                                                .max(4);
                                                            let base_w = max_c as f32 * D_CELL_W
                                                                + (max_c - 1) as f32 * D_GAP
                                                                + D_PAD * 2.0;
                                                            let base_h = max_r as f32 * D_CELL_H
                                                                + (max_r - 1) as f32 * D_GAP
                                                                + D_PAD * 2.0;
                                                            let vp = ds.canvas_scroll.bounds();
                                                            let avail_w =
                                                                if f32::from(vp.size.width) > 120.0
                                                                {
                                                                    f32::from(vp.size.width) - 48.0
                                                                } else {
                                                                    560.0
                                                                };
                                                            let avail_h = if f32::from(
                                                                vp.size.height,
                                                            ) > 120.0
                                                            {
                                                                f32::from(vp.size.height) - 48.0
                                                            } else {
                                                                460.0
                                                            };
                                                            let fit = (avail_w / base_w)
                                                                .min(avail_h / base_h)
                                                                .clamp(0.5, 1.5);
                                                            ds.zoom = (fit * 20.0).floor() / 20.0;
                                                            ds.canvas_scroll
                                                                .set_offset(point(px(0.), px(0.)));
                                                            cx.notify();
                                                        }
                                                    })),
                                            ),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .text_size(theme::font(11.5))
                                    .text_color(p.muted)
                                    .child(
                                        if state.minimal_mode
                                            && state.minimal_form == MinimalLayoutForm::Strip
                                        {
                                            tr!(
                                                "components.alcor.minimal.stripGroupCount",
                                                count = state.strip_groups.len()
                                            )
                                        } else {
                                            tr!(
                                                "components.alcor.designer.moduleCount",
                                                count = state.modules.len(),
                                                max = DESK_MAX_MODULES
                                            )
                                        },
                                    ),
                            )
                            .when(!embedded, |d| {
                                let can_undo = !state.undo_stack.is_empty();
                                d.child(
                                    self.btn_small(
                                        "designer-undo",
                                        label("components.alcor.designer.undo"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .when(!can_undo, |b| {
                                        b.disabled(true).opacity(0.45).cursor_default()
                                    })
                                    .when(can_undo, |b| {
                                        b.cursor_pointer().on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.undo_desk_designer(cx);
                                            },
                                        ))
                                    }),
                                )
                            })
                            .child(
                                self.btn_small(
                                    "designer-reset",
                                    label("components.alcor.desk.resetDefault"),
                                    None,
                                    Tone::Plain,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if this.monitors.desk_designer.as_ref().is_some_and(|ds| {
                                            ds.minimal_mode
                                                && ds.minimal_form == MinimalLayoutForm::Strip
                                        }) {
                                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                                ds.push_undo();
                                                let mut groups = default_minimal_strip_groups();
                                                ds.hidden_fps_strip_group = None;
                                                ds.hidden_fps_strip_anchor = None;
                                                if !this.held.settings.alcor.game_features_enabled {
                                                    let mut visible =
                                                        Vec::with_capacity(groups.len());
                                                    for g in groups {
                                                        if g.cat.eq_ignore_ascii_case("fps") {
                                                            ds.hidden_fps_strip_group = Some(g);
                                                        } else {
                                                            visible.push(g);
                                                        }
                                                    }
                                                    groups = visible;
                                                    if ds.hidden_fps_strip_group.is_some() {
                                                        ds.hidden_fps_strip_anchor =
                                                            Some(groups.clone());
                                                    }
                                                }
                                                ds.strip_groups = groups;
                                                ds.strip_separator = true;
                                                ds.strip_selected_idx = 0;
                                                ds.strip_expanded_cat =
                                                    ds.strip_groups.first().map(|g| g.cat.clone());
                                                ds.strip_group_drag = None;
                                                ds.strip_metric_drag = None;
                                                ds.strip_preview_scroll
                                                    .set_offset(point(px(0.), px(0.)));
                                                ds.strip_list_scroll
                                                    .set_offset(point(px(0.), px(0.)));
                                                ds.sync_dirty();
                                                cx.notify();
                                            }
                                            return;
                                        }
                                        let is_min_grid = this
                                            .monitors
                                            .desk_designer
                                            .as_ref()
                                            .is_some_and(|ds| ds.minimal_mode);
                                        let rtss_now = this.designer_rtss_live();
                                        let mut next = if is_min_grid {
                                            crate::settings::default_minimal_grid_modules()
                                        } else {
                                            desk_template_modules("classic")
                                        };
                                        if let Some(ds) = this.monitors.desk_designer.as_ref()
                                            && ds.gpu_keys.len() > 1
                                        {
                                            let main_idx = ds
                                                .gpu_keys
                                                .iter()
                                                .position(|k| k == &ds.main_gpu_key)
                                                .unwrap_or(0);
                                            let target = format!("gpu:{main_idx}");
                                            for m in &mut next {
                                                if let DeskModuleKind::Group { cat, .. } =
                                                    &mut m.kind
                                                    && cat == "gpu"
                                                {
                                                    *cat = target.clone();
                                                }
                                            }
                                        }
                                        let mut hidden_fps = Vec::new();
                                        if !this.held.settings.alcor.game_features_enabled {
                                            let mut visible = Vec::with_capacity(next.len());
                                            for m in next {
                                                if is_fps_desk_module(&m) {
                                                    hidden_fps.push(m);
                                                } else {
                                                    visible.push(m);
                                                }
                                            }
                                            next = visible;
                                        }
                                        enforce_desk_group_min_sizes(&mut next, |cat| {
                                            this.designer_group_row_count(cat, rtss_now)
                                        });
                                        let hidden_anchor =
                                            (!hidden_fps.is_empty()).then(|| next.clone());
                                        if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                            ds.push_undo();
                                            ds.modules = next;
                                            ds.hidden_fps_modules = hidden_fps;
                                            ds.hidden_fps_modules_anchor = hidden_anchor;
                                            ds.drag = None;
                                            ds.canvas_scroll.set_offset(point(px(0.), px(0.)));
                                            ds.sync_dirty();
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    ),
            )
            // Split body: Minimal Strip Designer OR Bento Canvas (with zoom + scrollbars) + Right Palette
            .child(
                if state.minimal_mode && state.minimal_form == MinimalLayoutForm::Strip {
                    self.minimal_strip_designer_body(
                        state,
                        dark_app,
                        has_battery,
                        rtss_live,
                        &gpu_devs,
                        p,
                        cx,
                    )
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(
                            div()
                                .relative()
                                .when(!embedded, |d| d.rounded_bl(px(13.)))
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .overflow_hidden()
                                .child(crate::frontend::monitor_editor::backdrop(
                                    self.stage_backdrop(),
                                    px(0.),
                                    dark_app,
                                ))
                                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                                    if ev.modifiers.control
                                        && let Some(ds) = this.monitors.desk_designer.as_mut()
                                    {
                                        let dy = match ev.delta {
                                            gpui_kit::gpui::ScrollDelta::Lines(pt) => pt.y,
                                            gpui_kit::gpui::ScrollDelta::Pixels(pt) => {
                                                f32::from(pt.y) / 40.0
                                            }
                                            gpui_kit::gpui::ScrollDelta::Pages(pt) => pt.y * 3.0,
                                        };
                                        if dy.abs() > 0.01 {
                                            let step = if dy > 0.0 { 0.1 } else { -0.1 };
                                            ds.zoom =
                                                ((ds.zoom + step) * 10.0).round().clamp(5.0, 15.0)
                                                    / 10.0;
                                            cx.stop_propagation();
                                            cx.notify();
                                        }
                                    }
                                }))
                                .child(
                                    div()
                                        .id("designer-canvas-scroll")
                                        .size_full()
                                        .overflow_scroll()
                                        .track_scroll(&state.canvas_scroll)
                                        .pt(px(16.))
                                        .pl(px(16.))
                                        .pr(px(16. + scrollbar::SIZE))
                                        .pb(px(16. + scrollbar::SIZE))
                                        .flex()
                                        .flex_col()
                                        .items_start()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .p(px(D_PAD))
                                                .rounded(px(14.))
                                                .border_1()
                                                .border_color(if is_dragging {
                                                    p.accent
                                                } else {
                                                    p.stroke_strong
                                                })
                                                .bg(if dark_app {
                                                    hsla(222. / 360., 0.28, 0.11, 0.92)
                                                } else {
                                                    hsla(0., 0., 1., 0.85)
                                                })
                                                .child(
                                                    div()
                                                        .relative()
                                                        .w(px(canvas_w))
                                                        .h(px(canvas_h))
                                                        .children(grid_cells)
                                                        .children(snap_ghost)
                                                        .children(mod_cards),
                                                ),
                                        ),
                                )
                                .child(
                                    scrollbar::scrollbar(
                                        "designer-canvas-vscroll",
                                        &state.canvas_scroll,
                                        p.dark,
                                    )
                                    .track_margin(4.),
                                )
                                .child(
                                    scrollbar::scrollbar(
                                        "designer-canvas-hscroll",
                                        &state.canvas_scroll,
                                        p.dark,
                                    )
                                    .horizontal()
                                    .track_margin(4.),
                                ),
                        )
                        // Right add-module palette
                        .child(
                            div()
                                .rounded_br(px(13.))
                                .w(px(336.))
                                .flex_shrink_0()
                                .border_l_1()
                                .border_color(p.stroke)
                                .bg(p.background)
                                .p(px(14.))
                                .flex()
                                .flex_col()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .text_size(theme::font(13.))
                                        .line_height(px(18.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.ink)
                                        .child(label("components.alcor.designer.paletteTitle")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(5.))
                                        .child(tab_btn(
                                            DesignerPaletteTab::Curve,
                                            "designer-tab-curve",
                                            "components.alcor.designer.tabCurve",
                                        ))
                                        .child(tab_btn(
                                            DesignerPaletteTab::Group,
                                            "designer-tab-group",
                                            "components.alcor.designer.tabGroup",
                                        ))
                                        .child(tab_btn(
                                            DesignerPaletteTab::Kpi,
                                            "designer-tab-kpi",
                                            "components.alcor.designer.tabKpi",
                                        )),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .child(
                                            div()
                                                .id("designer-palette-list")
                                                .size_full()
                                                .overflow_y_scroll()
                                                .track_scroll(&state.palette_scroll)
                                                .pr(px(4. + scrollbar::SIZE))
                                                .flex()
                                                .flex_col()
                                                .gap(px(8.))
                                                .children(palette_items),
                                        )
                                        .child(
                                            scrollbar::scrollbar(
                                                "designer-palette-vscroll",
                                                &state.palette_scroll,
                                                p.dark,
                                            )
                                            .track_margin(2.),
                                        ),
                                ),
                        )
                        .into_any_element()
                },
            );

        let confirm_modal: Option<AnyElement> = state.confirm_discard.then(|| {
            div()
                .id("designer-confirm-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(hsla(0., 0., 0., 0.45))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .w(px(360.))
                        .p(px(20.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(p.stroke_strong)
                        .bg(widgets::solid(p.background))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(theme::font(15.))
                                .line_height(px(21.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.ink)
                                .child(label("components.alcor.designer.unsavedTitle")),
                        )
                        .child(
                            div()
                                .text_size(theme::font(12.5))
                                .line_height(px(19.))
                                .text_color(p.muted)
                                .child(label("components.alcor.designer.unsavedDesc")),
                        )
                        .child(
                            div()
                                .pt(px(4.))
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    self.btn_small(
                                        "designer-unsaved-keep",
                                        label("components.alcor.designer.unsavedContinue"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                                ds.confirm_discard = false;
                                                ds.pending = None;
                                                cx.notify();
                                            }
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        "designer-unsaved-discard",
                                        label("components.alcor.designer.unsavedDiscard"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.discard_desk_designer(window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        "designer-unsaved-save",
                                        label("components.alcor.designer.unsavedSave"),
                                        None,
                                        Tone::Accent,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.commit_desk_designer(window, cx);
                                        },
                                    )),
                                ),
                        ),
                )
                .into_any_element()
        });

        let save_as_modal: Option<AnyElement> = (!embedded)
            .then(|| self.desk_designer_save_as_modal(window, cx))
            .flatten();

        let lifted_bg = if dark_app {
            hsla(222. / 360., 0.24, 0.21, 0.98)
        } else {
            hsla(0., 0., 1., 0.98)
        };
        let lifted_pill_bg = if dark_app {
            hsla(0., 0., 1., 0.08)
        } else {
            hsla(214. / 360., 0.28, 0.93, 1.0)
        };
        let (emb_ox, emb_oy) = if embedded {
            state.embedded_origin.get()
        } else {
            (0.0, 0.0)
        };
        let lifted_strip_overlay: Option<AnyElement> = if let Some(ref dg) = state.strip_group_drag
            && dg.active
            && let Some(grp) = state.strip_groups.get(dg.idx)
        {
            let accent = designer_cat_color(&grp.cat);
            let ghost_left = (dg.fixed_left - emb_ox).max(0.0);
            let ghost_top = (dg.cur_y - dg.offset_y - emb_oy).max(4.0);
            let clock_sec = state.draft_clock_show_seconds;
            let tags: Vec<AnyElement> = grp
                .metrics
                .iter()
                .map(|mk| {
                    div()
                        .flex_shrink_0()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(lifted_pill_bg)
                        .whitespace_nowrap()
                        .text_size(theme::font(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(live_metric_reading(self.snapshot.as_deref(), mk, clock_sec))
                        .into_any_element()
                })
                .collect();
            Some(
                div()
                    .absolute()
                    .left(px(ghost_left))
                    .top(px(ghost_top))
                    .w(px(dg.width))
                    .min_h(px(dg.height))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .border_2()
                    .border_color(p.accent)
                    .bg(lifted_bg)
                    .shadow_lg()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(p.accent)
                            .flex_shrink_0()
                            .child("⋮⋮"),
                    )
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .min_w(px(26.))
                            .rounded(px(5.))
                            .bg(p.accent.opacity(if dark_app { 0.20 } else { 0.12 }))
                            .text_center()
                            .text_size(theme::font(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent)
                            .flex_shrink_0()
                            .child(format!("#{}", dg.idx + 1)),
                    )
                    .child(icon(strip_cat_icon_name(&grp.cat), accent).size(px(15.)))
                    .child(
                        div()
                            .min_w(px(54.))
                            .text_size(theme::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.ink)
                            .flex_shrink_0()
                            .child(dg.title.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.))
                            .children(tags),
                    )
                    .into_any_element(),
            )
        } else if let Some(ref md) = state.strip_metric_drag
            && md.active
        {
            let ghost_left = (md.fixed_left - emb_ox).max(0.0);
            let ghost_top = (md.cur_y - md.offset_y - emb_oy).max(4.0);
            let clock_sec = state.draft_clock_show_seconds;
            Some(
                div()
                    .absolute()
                    .left(px(ghost_left))
                    .top(px(ghost_top))
                    .w(px(md.width))
                    .h(px(md.height))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_2()
                    .border_color(p.accent)
                    .bg(lifted_bg)
                    .shadow_lg()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(theme::font(10.5))
                                    .text_color(p.accent)
                                    .child("⋮⋮"),
                            )
                            .child(self.check_box(true, false))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(theme::font(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.ink)
                                    .child(md.metric_label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(theme::font(11.))
                            .text_color(p.muted)
                            .child(live_metric_reading(
                                self.snapshot.as_deref(),
                                &md.metric_key,
                                clock_sec,
                            )),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        if embedded {
            let emb_origin_store = state.embedded_origin.clone();
            let root = div()
                .id("desk-designer-embedded")
                .relative()
                .size_full()
                .child(
                    canvas(
                        move |bounds, _, _| {
                            emb_origin_store
                                .set((f32::from(bounds.origin.x), f32::from(bounds.origin.y)));
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                    let _ = this.handle_strip_drag_move(ev, cx);
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _, cx| {
                        if this.handle_strip_drag_up(cx) {
                            return;
                        }
                        if let Some(ds) = this.monitors.desk_designer.as_mut()
                            && let Some(drag) = ds.drag.take()
                        {
                            let moved = drag.target_x != drag.orig_x
                                || drag.target_y != drag.orig_y
                                || drag.target_w != drag.orig_w
                                || drag.target_h != drag.orig_h;
                            if moved {
                                ds.push_undo();
                                if let Some(m) = ds.modules.iter_mut().find(|m| m.id == drag.mod_id)
                                {
                                    m.x = drag.target_x;
                                    m.y = drag.target_y;
                                    m.w = drag.target_w;
                                    m.h = drag.target_h;
                                }
                                resolve_desk_collisions(&mut ds.modules, Some(&drag.mod_id));
                                ds.sync_dirty();
                            }
                            cx.notify();
                        }
                    }),
                )
                .child(dialog)
                .children(lifted_strip_overlay)
                .children(confirm_modal)
                .children(save_as_modal);
            return Some(root.into_any_element());
        }

        let scrim = div()
            .id("desk-designer-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .bg(hsla(0., 0., 0., 0.52))
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let _ = this.handle_strip_drag_move(ev, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.handle_strip_drag_up(cx) {
                        return;
                    }
                    if let Some(ds) = this.monitors.desk_designer.as_mut()
                        && let Some(drag) = ds.drag.take()
                    {
                        let moved = drag.target_x != drag.orig_x
                            || drag.target_y != drag.orig_y
                            || drag.target_w != drag.orig_w
                            || drag.target_h != drag.orig_h;
                        if moved {
                            ds.push_undo();
                            if let Some(m) = ds.modules.iter_mut().find(|m| m.id == drag.mod_id) {
                                m.x = drag.target_x;
                                m.y = drag.target_y;
                                m.w = drag.target_w;
                                m.h = drag.target_h;
                            }
                            resolve_desk_collisions(&mut ds.modules, Some(&drag.mod_id));
                            ds.sync_dirty();
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    // Clicking outside closes (or prompts if dirty) only if not mid-drag
                    if this.monitors.desk_designer.as_ref().is_some_and(|ds| {
                        ds.drag.is_none()
                            && ds.strip_group_drag.is_none()
                            && ds.strip_metric_drag.is_none()
                            && !ds.save_as_open
                    }) {
                        this.request_close_desk_designer(cx);
                    }
                }),
            )
            .child(dialog)
            .children(lifted_strip_overlay)
            .children(confirm_modal)
            .children(save_as_modal);

        // Mount via `deferred` with high priority so Performance page charts can never paint over it.
        Some(deferred(scrim).with_priority(10).into_any_element())
    }

    /// Full-window "Save As New Preset" modal overlay, mounted at the `MonitorEditor`
    /// window root when embedded so its scrim dims the titlebar and tab bar cleanly.
    pub(in crate::frontend) fn desk_designer_save_as_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.monitors.desk_designer.as_ref()?;
        if !state.save_as_open {
            return None;
        }
        let input = state.save_as_input.as_ref()?;
        let p = self.nav.palette;
        let scrim = hsla(0., 0., 0., if p.dark { 0.56 } else { 0.42 });
        let shadow = BoxShadow {
            color: hsla(0., 0., 0., if p.dark { 0.55 } else { 0.18 }),
            offset: point(px(0.), px(12.)),
            blur_radius: px(28.),
            spread_radius: px(-4.),
            inset: false,
        };
        Some(
            div()
                .id("designer-save-as-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(scrim)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .w(px(380.))
                        .max_w(relative(0.9))
                        .p(px(20.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(p.stroke_strong)
                        .bg(widgets::solid(p.background))
                        .shadow(vec![shadow])
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(theme::font(15.))
                                .line_height(px(21.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.ink)
                                .child(label("components.alcor.presets.saveAsTitle")),
                        )
                        .child(
                            div()
                                .text_size(theme::font(12.5))
                                .line_height(px(18.))
                                .text_color(p.muted)
                                .child(label("components.alcor.presets.saveAsDesc")),
                        )
                        .child(self.text_field(
                            input,
                            widgets::input(input),
                            label("components.alcor.presets.namePlaceholder").into(),
                            true,
                            window,
                            cx,
                        ))
                        .when_some(state.save_as_error.clone(), |d, err| {
                            d.child(
                                div()
                                    .text_size(theme::font(12.))
                                    .text_color(p.danger)
                                    .child(err),
                            )
                        })
                        .child(
                            div()
                                .pt(px(4.))
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    self.btn_small(
                                        "designer-save-as-cancel",
                                        label("common.cancel"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                                ds.save_as_open = false;
                                                ds.save_as_input = None;
                                                ds.save_as_error = None;
                                            }
                                            this.notify_editor(cx);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        "designer-save-as-ok",
                                        label("components.alcor.presets.saveAsConfirm"),
                                        None,
                                        Tone::Accent,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.commit_designer_save_as(window, cx);
                                        },
                                    )),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn handle_strip_drag_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(ds) = self.monitors.desk_designer.as_mut() else {
            return false;
        };
        if let Some(mut dg) = ds.strip_group_drag.take() {
            if ev.pressed_button != Some(MouseButton::Left) {
                if dg.active && ds.snapshot() != dg.snapshot_before {
                    ds.push_undo_snapshot(dg.snapshot_before);
                    ds.sync_dirty();
                }
                cx.notify();
                return true;
            }
            dg.cur_y = f32::from(ev.position.y);
            if !dg.active && (dg.cur_y - dg.start_y).abs() >= 4.0 {
                dg.active = true;
                ds.strip_expanded_cat = Some(dg.cat.clone());
            }
            if dg.active {
                let vp = ds.strip_list_scroll.bounds();
                if vp.size.height > px(0.) {
                    let edge = px(28.);
                    let nudge = px(12.);
                    let cur = ds.strip_list_scroll.offset();
                    let max_off = ds.strip_list_scroll.max_offset();
                    let mut next = cur;
                    if ev.position.y > vp.bottom() - edge {
                        next.y = (next.y - nudge).max(-max_off.y);
                    } else if ev.position.y < vp.top() + edge {
                        next.y = (next.y + nudge).min(px(0.));
                    }
                    if next != cur {
                        ds.strip_list_scroll.set_offset(next);
                    }
                }
                let center_y = (dg.cur_y - dg.offset_y) + dg.height * 0.5;
                let mut target = dg.idx;
                for &(i, b) in ds.strip_tile_bounds.borrow().iter() {
                    if i == dg.idx {
                        continue;
                    }
                    let mid = f32::from(b.origin.y) + f32::from(b.size.height) * 0.5;
                    if i < dg.idx && center_y < mid {
                        target = target.min(i);
                    } else if i > dg.idx && center_y > mid {
                        target = target.max(i);
                    }
                }
                if target != dg.idx && target < ds.strip_groups.len() {
                    let item = ds.strip_groups.remove(dg.idx);
                    ds.strip_groups.insert(target, item);
                    dg.idx = target;
                    ds.strip_selected_idx = target;
                    ds.live_rev.set(ds.live_rev.get().wrapping_add(1));
                }
                ds.strip_group_drag = Some(dg);
                cx.notify();
                return true;
            }
            ds.strip_group_drag = Some(dg);
            return true;
        }
        if let Some(mut md) = ds.strip_metric_drag.take() {
            if ev.pressed_button != Some(MouseButton::Left) {
                if md.active && ds.snapshot() != md.snapshot_before {
                    ds.push_undo_snapshot(md.snapshot_before);
                    ds.sync_dirty();
                }
                cx.notify();
                return true;
            }
            md.cur_y = f32::from(ev.position.y);
            if !md.active && (md.cur_y - md.start_y).abs() >= 4.0 {
                md.active = true;
            }
            if md.active {
                let vp = ds.palette_scroll.bounds();
                if vp.size.height > px(0.) {
                    let edge = px(28.);
                    let nudge = px(12.);
                    let cur = ds.palette_scroll.offset();
                    let max_off = ds.palette_scroll.max_offset();
                    let mut next = cur;
                    if ev.position.y > vp.bottom() - edge {
                        next.y = (next.y - nudge).max(-max_off.y);
                    } else if ev.position.y < vp.top() + edge {
                        next.y = (next.y + nudge).min(px(0.));
                    }
                    if next != cur {
                        ds.palette_scroll.set_offset(next);
                    }
                }
                let center_y = (md.cur_y - md.offset_y) + md.height * 0.5;
                let mut target = md.metric_idx;
                for &(gi, pos, b) in ds.strip_metric_bounds.borrow().iter() {
                    if gi != md.group_idx || pos == md.metric_idx {
                        continue;
                    }
                    let mid = f32::from(b.origin.y) + f32::from(b.size.height) * 0.5;
                    if pos < md.metric_idx && center_y < mid {
                        target = target.min(pos);
                    } else if pos > md.metric_idx && center_y > mid {
                        target = target.max(pos);
                    }
                }
                if target != md.metric_idx
                    && let Some(g) = ds.strip_groups.get_mut(md.group_idx)
                    && md.metric_idx < g.metrics.len()
                    && target < g.metrics.len()
                {
                    let item = g.metrics.remove(md.metric_idx);
                    g.metrics.insert(target, item);
                    md.metric_idx = target;
                    ds.live_rev.set(ds.live_rev.get().wrapping_add(1));
                }
                ds.strip_metric_drag = Some(md);
                cx.notify();
                return true;
            }
            ds.strip_metric_drag = Some(md);
            return true;
        }
        false
    }

    fn handle_strip_drag_up(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(ds) = self.monitors.desk_designer.as_mut() else {
            return false;
        };
        if let Some(dg) = ds.strip_group_drag.take() {
            if !dg.active {
                ds.strip_selected_idx = dg.idx;
                ds.strip_expanded_cat = Some(dg.cat);
            } else if ds.snapshot() != dg.snapshot_before {
                ds.push_undo_snapshot(dg.snapshot_before);
                ds.sync_dirty();
            }
            cx.notify();
            return true;
        }
        if let Some(md) = ds.strip_metric_drag.take() {
            if !md.active {
                // Short click on an active metric row -> toggle it off cleanly.
                if let Some(gi) = ds.strip_groups.iter().position(|g| {
                    g.cat.eq_ignore_ascii_case(&md.cat)
                        || (!md.multi_gpu
                            && md.cat.eq_ignore_ascii_case("gpu")
                            && g.cat.eq_ignore_ascii_case("gpu:0"))
                }) && let Some(pos) = ds.strip_groups[gi]
                    .metrics
                    .iter()
                    .position(|x| x == &md.metric_key)
                {
                    if ds.strip_groups[gi].metrics.len() <= 1 {
                        if ds.strip_groups.len() > 1 {
                            ds.push_undo();
                            ds.strip_groups.remove(gi);
                            ds.strip_selected_idx = ds
                                .strip_selected_idx
                                .min(ds.strip_groups.len().saturating_sub(1));
                            ds.sync_dirty();
                        }
                    } else {
                        ds.push_undo();
                        ds.strip_groups[gi].metrics.remove(pos);
                        ds.sync_dirty();
                    }
                }
            } else if ds.snapshot() != md.snapshot_before {
                ds.push_undo_snapshot(md.snapshot_before);
                ds.sync_dirty();
            }
            cx.notify();
            return true;
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn minimal_strip_designer_body(
        &self,
        state: &DeskDesignerState,
        dark_app: bool,
        has_battery: bool,
        rtss_live: bool,
        gpu_devs: &[crate::frontend::monitors::Device],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let multi_gpu = gpu_devs.len() > 1;
        let show_sep = state.strip_separator;
        let clock_sec = state.draft_clock_show_seconds;

        // Clear measured bounds before this frame's prepaint repopulates them cleanly.
        state.strip_tile_bounds.borrow_mut().clear();
        state.strip_metric_bounds.borrow_mut().clear();

        let cat_display = strip_cat_display;
        let available_metrics_for_cat = |cat: &str| -> Vec<(&'static str, String)> {
            let base = if cat.starts_with("gpu:") { "gpu" } else { cat };
            match base {
                "cpu" => vec![
                    ("cpu", label("components.alcor.designer.mCpu")),
                    (
                        "cpuTemperature",
                        label("components.alcor.designer.mCpuTemp"),
                    ),
                    ("cpuClock", label("components.alcor.designer.mCpuClock")),
                    ("cpuPower", label("components.alcor.designer.mCpuPower")),
                ],
                "gpu" => vec![
                    ("gpu", label("components.alcor.designer.mGpu")),
                    (
                        "gpuTemperature",
                        label("components.alcor.designer.mGpuTemp"),
                    ),
                    ("gpuHotspot", label("components.metric.gpuHotspot.option")),
                    (
                        "gpuMemoryTemperature",
                        label("components.metric.gpuMemoryTemperature.option"),
                    ),
                    ("gpuMemory", label("components.alcor.designer.mGpuMem")),
                    ("gpuClock", label("components.alcor.designer.mGpuClock")),
                    ("gpuPower", label("components.alcor.designer.mGpuPower")),
                    ("gpuFan", label("components.alcor.designer.mGpuFan")),
                ],
                "memory" => vec![
                    ("memory", label("components.alcor.designer.mMem")),
                    ("memoryUsed", label("components.alcor.designer.mMemUsed")),
                    (
                        "memoryTemperature",
                        label("components.metric.memoryTemperature.option"),
                    ),
                ],
                "disk" => vec![
                    ("disk", label("components.alcor.designer.mDisk")),
                    ("diskActive", label("components.alcor.designer.mDiskActive")),
                    (
                        "diskTemperature",
                        label("components.alcor.designer.mDiskTemp"),
                    ),
                ],
                "network" => vec![("network", label("components.alcor.designer.mNet"))],
                "time" => vec![("clock", label("components.metric.clock.name"))],
                "board" => vec![("boardFan", label("components.metric.boardFan.name"))],
                "fps" => {
                    let mut v = vec![
                        ("fps", label("components.metrics.fpsLive")),
                        ("fps_low", "1% Low".into()),
                    ];
                    if rtss_live {
                        v.push(("fps_frametime", label("components.metrics.fpsFrametime")));
                        v.push(("fps_low_01", "0.1% Low".into()));
                        v.push(("fps_avg", label("components.metrics.fpsAvg")));
                        v.push(("fps_api", label("components.metrics.fpsApi")));
                    }
                    v
                }
                "battery" => vec![
                    ("battery", label("components.alcor.designer.mBattery")),
                    (
                        "batteryPower",
                        label("components.alcor.designer.mBatteryPower"),
                    ),
                    (
                        "batteryRemaining",
                        label("components.alcor.designer.mBatteryRemaining"),
                    ),
                ],
                _ => Vec::new(),
            }
        };

        // Left panel (Scheme B):
        // 1) Top compact theme-matched horizontal live strip preview (click to select/expand).
        // 2) Bottom spacious vertical group list (top-to-bottom = left-to-right on strip)
        //    with whole-row live-lift and real-time automatic neighbor shifting.
        let total_grps = state.strip_groups.len();
        let active_expanded = state.strip_expanded_cat.as_deref();
        let active_grp_drag = state.strip_group_drag.as_ref().filter(|d| d.active);
        let row_bg = if dark_app {
            hsla(222. / 360., 0.24, 0.15, 1.0)
        } else {
            hsla(0., 0., 1., 0.98)
        };
        let row_sel_bg = if dark_app {
            hsla(210. / 360., 0.34, 0.19, 1.0)
        } else {
            hsla(207. / 360., 0.65, 0.97, 1.0)
        };
        let tag_bg = if dark_app {
            hsla(0., 0., 1., 0.07)
        } else {
            hsla(214. / 360., 0.28, 0.93, 1.0)
        };
        let sep_color = if dark_app {
            hsla(0., 0., 1., 0.22)
        } else {
            hsla(0., 0., 0., 0.16)
        };

        let mut preview_els: Vec<AnyElement> = Vec::new();
        let mut vlist_rows: Vec<AnyElement> = Vec::with_capacity(total_grps);

        for (idx, grp) in state.strip_groups.iter().enumerate() {
            if grp.metrics.is_empty() {
                continue;
            }
            let is_sel = active_expanded.is_some_and(|c| c.eq_ignore_ascii_case(&grp.cat));
            let accent = designer_cat_color(&grp.cat);
            let title_str = cat_display(&grp.cat);

            // Top compact live horizontal preview chip
            if !preview_els.is_empty() && show_sep {
                preview_els.push(
                    div()
                        .w(px(1.5))
                        .h(px(16.))
                        .rounded(px(1.))
                        .bg(sep_color)
                        .flex_shrink_0()
                        .into_any_element(),
                );
            }
            let chip_cat = grp.cat.clone();
            let chip_vals: Vec<AnyElement> = grp
                .metrics
                .iter()
                .map(|mk| {
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_size(theme::font(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .child(live_metric_reading(self.snapshot.as_deref(), mk, clock_sec))
                        .into_any_element()
                })
                .collect();
            preview_els.push(
                div()
                    .id(SharedString::from(format!("strip-prev-chip-{idx}")))
                    .flex_shrink_0()
                    .px(px(7.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if is_sel {
                        p.accent.opacity(0.55)
                    } else {
                        Hsla::transparent_black()
                    })
                    .bg(if is_sel {
                        p.accent.opacity(if dark_app { 0.16 } else { 0.10 })
                    } else {
                        Hsla::transparent_black()
                    })
                    .hover(move |s| {
                        s.bg(if is_sel {
                            p.accent.opacity(if dark_app { 0.20 } else { 0.14 })
                        } else {
                            p.hover
                        })
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ds) = this.monitors.desk_designer.as_mut() {
                            ds.strip_selected_idx = idx;
                            ds.strip_expanded_cat = Some(chip_cat.clone());
                            cx.notify();
                        }
                    }))
                    .child(icon(strip_cat_icon_name(&grp.cat), accent).size(px(14.)))
                    .children(chip_vals)
                    .into_any_element(),
            );

            // Bottom vertical reorder row (or dashed placeholder while dragged)
            if let Some(dg) = active_grp_drag
                && dg.idx == idx
            {
                let bounds_ref = state.strip_tile_bounds.clone();
                vlist_rows.push(
                    div()
                        .id(SharedString::from(format!("strip-vrow-ph-{idx}")))
                        .w_full()
                        .h(px(dg.height))
                        .flex_shrink_0()
                        .rounded(px(10.))
                        .border_1()
                        .border_dashed()
                        .border_color(p.accent)
                        .bg(p.accent.opacity(if dark_app { 0.14 } else { 0.10 }))
                        .on_prepaint(move |bounds, _, _| {
                            bounds_ref.borrow_mut().push((idx, bounds));
                        })
                        .into_any_element(),
                );
                continue;
            }

            let grp_cat_down = grp.cat.clone();
            let grp_title_down = title_str.clone();
            let grp_cat_touch = grp.cat.clone();
            let grp_title_touch = title_str.clone();
            let bounds_ref = state.strip_tile_bounds.clone();
            let touch_owner = cx.entity().downgrade();
            let tags: Vec<AnyElement> = grp
                .metrics
                .iter()
                .map(|mk| {
                    div()
                        .flex_shrink_0()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(tag_bg)
                        .whitespace_nowrap()
                        .text_size(theme::font(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(live_metric_reading(self.snapshot.as_deref(), mk, clock_sec))
                        .into_any_element()
                })
                .collect();

            vlist_rows.push(
                div()
                    .id(SharedString::from(format!("strip-vrow-grp-{idx}")))
                    .relative()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if is_sel { p.accent } else { p.stroke_strong })
                    .bg(if is_sel { row_sel_bg } else { row_bg })
                    .hover(move |s| {
                        s.border_color(if is_sel {
                            p.accent
                        } else {
                            p.accent.opacity(0.55)
                        })
                    })
                    .cursor_grab()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .on_prepaint(move |bounds, _, _| {
                        bounds_ref.borrow_mut().push((idx, bounds));
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                let b = ds
                                    .strip_tile_bounds
                                    .borrow()
                                    .iter()
                                    .find(|(i, _)| *i == idx)
                                    .map(|(_, b)| *b);
                                let (bx, by, bw, bh) = b.map_or(
                                    (
                                        f32::from(ev.position.x) - 200.,
                                        f32::from(ev.position.y) - 22.,
                                        520.,
                                        44.,
                                    ),
                                    |b| {
                                        (
                                            f32::from(b.origin.x),
                                            f32::from(b.origin.y),
                                            f32::from(b.size.width),
                                            f32::from(b.size.height),
                                        )
                                    },
                                );
                                let snap = ds.snapshot();
                                ds.strip_group_drag = Some(StripGroupLiveDrag {
                                    idx,
                                    cat: grp_cat_down.clone(),
                                    title: grp_title_down.clone(),
                                    start_y: f32::from(ev.position.y),
                                    offset_y: f32::from(ev.position.y) - by,
                                    fixed_left: bx,
                                    width: bw,
                                    height: bh,
                                    cur_y: f32::from(ev.position.y),
                                    active: false,
                                    snapshot_before: snap,
                                });
                            }
                        }),
                    )
                    .child(
                        canvas(
                            |bounds, _, _| bounds,
                            move |bounds, _, window, _| {
                                let owner = touch_owner.clone();
                                let cat_t = grp_cat_touch.clone();
                                let title_t = grp_title_touch.clone();
                                window.on_mouse_event(
                                    move |ev: &TouchDragEvent, phase, window, cx| match ev.phase {
                                        TouchPhase::Started if phase == DispatchPhase::Bubble => {
                                            if !window.default_prevented()
                                                && bounds.contains(&ev.position)
                                            {
                                                let right_guard = if total_grps > 1 {
                                                    f32::from(bounds.right()) - 34.0
                                                } else {
                                                    f32::MAX
                                                };
                                                if f32::from(ev.position.x) >= right_guard {
                                                    return;
                                                }
                                                let mut claimed = false;
                                                let _ = owner.update(cx, |this, cx| {
                                                    if let Some(ds) =
                                                        this.monitors.desk_designer.as_mut()
                                                    {
                                                        let vp = ds.strip_list_scroll.bounds();
                                                        if vp.size.width > px(0.)
                                                            && !vp.contains(&ev.position)
                                                        {
                                                            return;
                                                        }
                                                        let b = ds
                                                            .strip_tile_bounds
                                                            .borrow()
                                                            .iter()
                                                            .find(|(i, _)| *i == idx)
                                                            .map(|(_, b)| *b);
                                                        let (bx, by, bw, bh) = b.map_or(
                                                            (
                                                                f32::from(ev.position.x) - 200.,
                                                                f32::from(ev.position.y) - 22.,
                                                                520.,
                                                                44.,
                                                            ),
                                                            |b| {
                                                                (
                                                                    f32::from(b.origin.x),
                                                                    f32::from(b.origin.y),
                                                                    f32::from(b.size.width),
                                                                    f32::from(b.size.height),
                                                                )
                                                            },
                                                        );
                                                        let snap = ds.snapshot();
                                                        ds.strip_selected_idx = idx;
                                                        ds.strip_expanded_cat = Some(cat_t.clone());
                                                        ds.strip_group_drag =
                                                            Some(StripGroupLiveDrag {
                                                                idx,
                                                                cat: cat_t.clone(),
                                                                title: title_t.clone(),
                                                                start_y: f32::from(ev.position.y),
                                                                offset_y: f32::from(ev.position.y)
                                                                    - by,
                                                                fixed_left: bx,
                                                                width: bw,
                                                                height: bh,
                                                                cur_y: f32::from(ev.position.y),
                                                                active: false,
                                                                snapshot_before: snap,
                                                            });
                                                        claimed = true;
                                                        cx.notify();
                                                    }
                                                });
                                                if claimed {
                                                    window.prevent_default();
                                                    cx.stop_propagation();
                                                }
                                            }
                                        }
                                        TouchPhase::Moved if phase == DispatchPhase::Capture => {
                                            let cur_y = f32::from(ev.position.y);
                                            let _ = owner.update(cx, |this, cx| {
                                                if let Some(ds) =
                                                    this.monitors.desk_designer.as_mut()
                                                    && let Some(mut dg) = ds.strip_group_drag.take()
                                                {
                                                    dg.cur_y = cur_y;
                                                    if !dg.active
                                                        && (dg.cur_y - dg.start_y).abs() >= 6.0
                                                    {
                                                        dg.active = true;
                                                    }
                                                    if dg.active {
                                                        let center_y = (dg.cur_y - dg.offset_y)
                                                            + dg.height * 0.5;
                                                        let mut target = dg.idx;
                                                        for &(i, b) in
                                                            ds.strip_tile_bounds.borrow().iter()
                                                        {
                                                            if i == dg.idx {
                                                                continue;
                                                            }
                                                            let mid = f32::from(b.origin.y)
                                                                + f32::from(b.size.height) * 0.5;
                                                            if i < dg.idx && center_y < mid {
                                                                target = target.min(i);
                                                            } else if i > dg.idx && center_y > mid {
                                                                target = target.max(i);
                                                            }
                                                        }
                                                        if target != dg.idx
                                                            && target < ds.strip_groups.len()
                                                        {
                                                            let item =
                                                                ds.strip_groups.remove(dg.idx);
                                                            ds.strip_groups.insert(target, item);
                                                            dg.idx = target;
                                                            ds.strip_selected_idx = target;
                                                        }
                                                        ds.strip_group_drag = Some(dg);
                                                        cx.notify();
                                                        return;
                                                    }
                                                    ds.strip_group_drag = Some(dg);
                                                }
                                            });
                                        }
                                        TouchPhase::Ended | TouchPhase::Cancelled
                                            if phase == DispatchPhase::Capture =>
                                        {
                                            let _ = owner.update(cx, |this, cx| {
                                                if let Some(ds) =
                                                    this.monitors.desk_designer.as_mut()
                                                    && let Some(dg) = ds.strip_group_drag.take()
                                                {
                                                    if ds.snapshot() != dg.snapshot_before {
                                                        ds.push_undo_snapshot(dg.snapshot_before);
                                                        ds.sync_dirty();
                                                    }
                                                    cx.notify();
                                                }
                                            });
                                        }
                                        _ => {}
                                    },
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(p.faint)
                            .flex_shrink_0()
                            .child("⋮⋮"),
                    )
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .min_w(px(26.))
                            .rounded(px(5.))
                            .bg(if is_sel {
                                p.accent.opacity(if dark_app { 0.20 } else { 0.12 })
                            } else {
                                tag_bg
                            })
                            .text_center()
                            .text_size(theme::font(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_sel { p.accent } else { p.muted })
                            .flex_shrink_0()
                            .child(format!("#{}", idx + 1)),
                    )
                    .child(icon(strip_cat_icon_name(&grp.cat), accent).size(px(15.)))
                    .child(
                        div()
                            .min_w(px(54.))
                            .text_size(theme::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.ink)
                            .flex_shrink_0()
                            .child(title_str),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.))
                            .children(tags),
                    )
                    .when(total_grps > 1, |d| {
                        d.child(
                            Button::new(SharedString::from(format!("strip-vrow-del-{idx}")))
                                .size(px(22.))
                                .rounded(px(5.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(theme::font(13.))
                                .text_color(p.faint)
                                .hover(move |s| s.bg(p.danger.opacity(0.14)).text_color(p.danger))
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(ds) = this.monitors.desk_designer.as_mut()
                                        && ds.strip_groups.len() > 1
                                        && idx < ds.strip_groups.len()
                                    {
                                        ds.push_undo();
                                        ds.strip_groups.remove(idx);
                                        ds.strip_selected_idx = ds
                                            .strip_selected_idx
                                            .min(ds.strip_groups.len().saturating_sub(1));
                                        ds.sync_dirty();
                                        cx.notify();
                                    }
                                }))
                                .child("×"),
                        )
                    })
                    .into_any_element(),
            );
        }

        // Right panel: full collapsible hardware group library (matching Standard/Minimal Grid Groups tab)
        let mut all_cats: Vec<String> = vec!["cpu".into()];
        if multi_gpu {
            for idx in 0..gpu_devs.len() {
                all_cats.push(format!("gpu:{idx}"));
            }
        } else {
            all_cats.push("gpu".into());
        }
        all_cats.push("memory".into());
        all_cats.push("disk".into());
        all_cats.push("network".into());
        if crate::frontend::monitors::offered_anywhere(self.snapshot.as_deref(), Metric::BoardFan) {
            all_cats.push("board".into());
        }
        if self.held.settings.alcor.game_features_enabled {
            all_cats.push("fps".into());
        }
        if has_battery {
            all_cats.push("battery".into());
        }
        all_cats.push("time".into());

        let active_v_drag = state.strip_metric_drag.as_ref().filter(|d| d.active);
        let mut library_cards: Vec<AnyElement> = Vec::with_capacity(all_cats.len());
        for cat_key in all_cats {
            let accent = designer_cat_color(&cat_key);
            let title_str = cat_display(&cat_key);
            let active_group_idx = state.strip_groups.iter().position(|g| {
                g.cat.eq_ignore_ascii_case(&cat_key)
                    || (!multi_gpu
                        && cat_key.eq_ignore_ascii_case("gpu")
                        && g.cat.eq_ignore_ascii_case("gpu:0"))
            });
            let active_metrics: &[String] = active_group_idx
                .and_then(|i| state.strip_groups.get(i))
                .map(|g| g.metrics.as_slice())
                .unwrap_or(&[]);
            let active_count = active_metrics.len();
            let is_expanded = active_expanded.is_some_and(|c| c.eq_ignore_ascii_case(&cat_key));

            let expanded_body: Option<AnyElement> = is_expanded.then(|| {
                let options = available_metrics_for_cat(&cat_key);
                let mut ordered: Vec<(&'static str, String, Option<usize>)> =
                    Vec::with_capacity(options.len());
                for (pos, mk) in active_metrics.iter().enumerate() {
                    if let Some((k, lbl)) = options.iter().find(|(k, _)| *k == mk.as_str()) {
                        ordered.push((*k, lbl.clone(), Some(pos)));
                    }
                }
                for (k, lbl) in &options {
                    if !ordered.iter().any(|(ek, _, _)| ek == k) {
                        ordered.push((*k, lbl.clone(), None));
                    }
                }
                let mut rows_ui: Vec<AnyElement> = Vec::with_capacity(ordered.len() + 1);
                for (mk, lbl, active_pos) in ordered {
                    let on = active_pos.is_some();
                    let mk_owned = mk.to_owned();
                    let cat_for_toggle = cat_key.clone();
                    let unavailable_tip = self.designer_metric_unavailable(mk, rtss_live);
                    let is_unavailable = !on && unavailable_tip.is_some();
                    let is_only_metric_in_strip = on && active_count <= 1 && total_grps <= 1;
                    let can_v_drag = on && active_count > 1;
                    let tip_msg = unavailable_tip;

                    if let (Some(gi), Some(pos), Some(md)) =
                        (active_group_idx, active_pos, active_v_drag)
                        && md.group_idx == gi
                        && md.metric_idx == pos
                    {
                        let m_bounds_ref = state.strip_metric_bounds.clone();
                        rows_ui.push(
                            div()
                                .id(SharedString::from(format!("strip-lib-ph-{cat_key}-{mk}")))
                                .w_full()
                                .h(px(30.))
                                .rounded(px(6.))
                                .border_1()
                                .border_dashed()
                                .border_color(p.accent)
                                .bg(p.accent.opacity(0.10))
                                .on_prepaint(move |bounds, _, _| {
                                    m_bounds_ref.borrow_mut().push((gi, pos, bounds));
                                })
                                .into_any_element(),
                        );
                        continue;
                    }

                    let mut row = div()
                        .id(SharedString::from(format!("strip-lib-chk-{cat_key}-{mk}")))
                        .relative()
                        .w_full()
                        .h(px(30.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if on { p.accent.opacity(0.35) } else { p.stroke })
                        .bg(if on {
                            p.accent.opacity(if dark_app { 0.12 } else { 0.07 })
                        } else if dark_app {
                            hsla(0., 0., 1., 0.03)
                        } else {
                            hsla(0., 0., 1., 0.65)
                        })
                        .when(is_unavailable, |d| d.opacity(0.48))
                        .when(!is_unavailable && !is_only_metric_in_strip, |d| {
                            d.hover(move |s| s.bg(p.hover)).cursor_pointer()
                        })
                        .when(can_v_drag, |d| d.cursor_grab())
                        .when_some(tip_msg.filter(|_| is_unavailable), |d, block| {
                            let tip = block.hover_tip();
                            d.tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx))
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .min_w_0()
                                .when(can_v_drag, |d| {
                                    d.child(
                                        div()
                                            .text_size(theme::font(10.5))
                                            .text_color(p.faint)
                                            .child("⋮⋮"),
                                    )
                                })
                                .child(
                                    self.check_box(on, is_unavailable || is_only_metric_in_strip),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(theme::font(12.))
                                        .text_color(if on { p.ink } else { p.muted })
                                        .child(lbl.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(theme::font(11.))
                                .text_color(p.muted)
                                .child(live_metric_reading(self.snapshot.as_deref(), mk, clock_sec)),
                        );

                    if let (Some(gi), Some(pos)) =
                        (active_group_idx, active_pos.filter(|_| can_v_drag))
                    {
                        let m_bounds_ref = state.strip_metric_bounds.clone();
                        let cat_m = cat_key.clone();
                        let mk_m = mk_owned.clone();
                        let lbl_m = lbl.clone();
                        let cat_t = cat_key.clone();
                        let mk_t = mk_owned.clone();
                        let lbl_t = lbl.clone();
                        let metric_touch_owner = cx.entity().downgrade();
                        row = row
                            .on_prepaint(move |bounds, _, _| {
                                m_bounds_ref.borrow_mut().push((gi, pos, bounds));
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                        let b = ds
                                            .strip_metric_bounds
                                            .borrow()
                                            .iter()
                                            .find(|(g, p, _)| *g == gi && *p == pos)
                                            .map(|(_, _, b)| *b);
                                        let (bx, by, bw, bh) = b.map_or(
                                            (
                                                f32::from(ev.position.x) - 100.,
                                                f32::from(ev.position.y) - 15.,
                                                260.,
                                                30.,
                                            ),
                                            |b| {
                                                (
                                                    f32::from(b.origin.x),
                                                    f32::from(b.origin.y),
                                                    f32::from(b.size.width),
                                                    f32::from(b.size.height),
                                                )
                                            },
                                        );
                                        let snap = ds.snapshot();
                                        ds.strip_metric_drag = Some(StripMetricLiveDrag {
                                            group_idx: gi,
                                            cat: cat_m.clone(),
                                            metric_idx: pos,
                                            metric_key: mk_m.clone(),
                                            metric_label: lbl_m.clone(),
                                            start_y: f32::from(ev.position.y),
                                            offset_y: f32::from(ev.position.y) - by,
                                            fixed_left: bx,
                                            width: bw,
                                            height: bh,
                                            cur_y: f32::from(ev.position.y),
                                            active: false,
                                            multi_gpu,
                                            snapshot_before: snap,
                                        });
                                    }
                                }),
                            )
                            .child(
                                canvas(
                                    |bounds, _, _| bounds,
                                    move |bounds, _, window, _| {
                                        let owner = metric_touch_owner.clone();
                                        let cat_t = cat_t.clone();
                                        let mk_t = mk_t.clone();
                                        let lbl_t = lbl_t.clone();
                                        window.on_mouse_event(
                                            move |ev: &TouchDragEvent, phase, window, cx| match ev
                                                .phase
                                            {
                                                TouchPhase::Started
                                                    if phase == DispatchPhase::Bubble =>
                                                {
                                                    if !window.default_prevented()
                                                        && bounds.contains(&ev.position)
                                                        && f32::from(ev.position.x)
                                                            > f32::from(bounds.left()) + 30.0
                                                    {
                                                        window.prevent_default();
                                                        cx.stop_propagation();
                                                        let _ = owner.update(cx, |this, _cx| {
                                                            if let Some(ds) =
                                                                this.monitors.desk_designer.as_mut()
                                                            {
                                                                let b = ds
                                                                    .strip_metric_bounds
                                                                    .borrow()
                                                                    .iter()
                                                                    .find(|(g, p, _)| {
                                                                        *g == gi && *p == pos
                                                                    })
                                                                    .map(|(_, _, b)| *b);
                                                                let (bx, by, bw, bh) = b.map_or(
                                                                    (
                                                                        f32::from(ev.position.x)
                                                                            - 100.,
                                                                        f32::from(ev.position.y)
                                                                            - 15.,
                                                                        260.,
                                                                        30.,
                                                                    ),
                                                                    |b| {
                                                                        (
                                                                            f32::from(b.origin.x),
                                                                            f32::from(b.origin.y),
                                                                            f32::from(b.size.width),
                                                                            f32::from(
                                                                                b.size.height,
                                                                            ),
                                                                        )
                                                                    },
                                                                );
                                                                let snap = ds.snapshot();
                                                                ds.strip_metric_drag =
                                                                    Some(StripMetricLiveDrag {
                                                                        group_idx: gi,
                                                                        cat: cat_t.clone(),
                                                                        metric_idx: pos,
                                                                        metric_key: mk_t.clone(),
                                                                        metric_label: lbl_t.clone(),
                                                                        start_y: f32::from(
                                                                            ev.position.y,
                                                                        ),
                                                                        offset_y: f32::from(
                                                                            ev.position.y,
                                                                        ) - by,
                                                                        fixed_left: bx,
                                                                        width: bw,
                                                                        height: bh,
                                                                        cur_y: f32::from(
                                                                            ev.position.y,
                                                                        ),
                                                                        active: false,
                                                                        multi_gpu,
                                                                        snapshot_before: snap,
                                                                    });
                                                            }
                                                        });
                                                    }
                                                }
                                                TouchPhase::Moved
                                                    if phase == DispatchPhase::Capture =>
                                                {
                                                    let cur_y = f32::from(ev.position.y);
                                                    let _ = owner.update(cx, |this, cx| {
                                                        if let Some(ds) =
                                                            this.monitors.desk_designer.as_mut()
                                                            && let Some(mut md) =
                                                                ds.strip_metric_drag.take()
                                                        {
                                                            md.cur_y = cur_y;
                                                            if !md.active
                                                                && (md.cur_y - md.start_y).abs()
                                                                    >= 6.0
                                                            {
                                                                md.active = true;
                                                            }
                                                            if md.active {
                                                                let center_y =
                                                                    (md.cur_y - md.offset_y)
                                                                        + md.height * 0.5;
                                                                let mut target = md.metric_idx;
                                                                for &(g_i, p_i, b) in ds
                                                                    .strip_metric_bounds
                                                                    .borrow()
                                                                    .iter()
                                                                {
                                                                    if g_i != md.group_idx
                                                                        || p_i == md.metric_idx
                                                                    {
                                                                        continue;
                                                                    }
                                                                    let mid = f32::from(b.origin.y)
                                                                        + f32::from(b.size.height)
                                                                            * 0.5;
                                                                    if p_i < md.metric_idx
                                                                        && center_y < mid
                                                                    {
                                                                        target = target.min(p_i);
                                                                    } else if p_i > md.metric_idx
                                                                        && center_y > mid
                                                                    {
                                                                        target = target.max(p_i);
                                                                    }
                                                                }
                                                                if target != md.metric_idx
                                                                    && let Some(g) = ds
                                                                        .strip_groups
                                                                        .get_mut(md.group_idx)
                                                                    && md.metric_idx
                                                                        < g.metrics.len()
                                                                    && target < g.metrics.len()
                                                                {
                                                                    let item = g
                                                                        .metrics
                                                                        .remove(md.metric_idx);
                                                                    g.metrics.insert(target, item);
                                                                    md.metric_idx = target;
                                                                }
                                                                ds.strip_metric_drag = Some(md);
                                                                cx.notify();
                                                                return;
                                                            }
                                                            ds.strip_metric_drag = Some(md);
                                                        }
                                                    });
                                                }
                                                TouchPhase::Ended | TouchPhase::Cancelled
                                                    if phase == DispatchPhase::Capture =>
                                                {
                                                    let ended = matches!(
                                                        ev.phase,
                                                        TouchPhase::Ended
                                                    );
                                                    let _ = owner.update(cx, |this, cx| {
                                                        if let Some(ds) =
                                                            this.monitors.desk_designer.as_mut()
                                                            && let Some(md) =
                                                                ds.strip_metric_drag.take()
                                                        {
                                                            if !md.active && ended {
                                                                if let Some(gi) = ds
                                                                    .strip_groups
                                                                    .iter()
                                                                    .position(|g| {
                                                                        g.cat.eq_ignore_ascii_case(
                                                                            &md.cat,
                                                                        ) || (!md.multi_gpu
                                                                            && md
                                                                                .cat
                                                                                .eq_ignore_ascii_case(
                                                                                    "gpu",
                                                                                )
                                                                            && g.cat
                                                                                .eq_ignore_ascii_case(
                                                                                    "gpu:0",
                                                                                ))
                                                                    })
                                                                    && let Some(pos) = ds
                                                                        .strip_groups[gi]
                                                                        .metrics
                                                                        .iter()
                                                                        .position(|x| {
                                                                            x == &md.metric_key
                                                                        })
                                                                {
                                                                    if ds.strip_groups[gi]
                                                                        .metrics
                                                                        .len()
                                                                        <= 1
                                                                    {
                                                                        if ds.strip_groups.len()
                                                                            > 1
                                                                        {
                                                                            ds.push_undo();
                                                                            ds.strip_groups
                                                                                .remove(gi);
                                                                            ds.strip_selected_idx = ds
                                                                                .strip_selected_idx
                                                                                .min(
                                                                                    ds.strip_groups
                                                                                        .len()
                                                                                        .saturating_sub(
                                                                                            1,
                                                                                        ),
                                                                                );
                                                                            ds.sync_dirty();
                                                                        }
                                                                    } else {
                                                                        ds.push_undo();
                                                                        ds.strip_groups[gi]
                                                                            .metrics
                                                                            .remove(pos);
                                                                        ds.sync_dirty();
                                                                    }
                                                                }
                                                            } else if ds.snapshot()
                                                                != md.snapshot_before
                                                            {
                                                                if ds.undo_stack.len() >= 30 {
                                                                    ds.undo_stack.remove(0);
                                                                }
                                                                ds.undo_stack
                                                                    .push(md.snapshot_before);
                                                                ds.sync_dirty();
                                                            }
                                                            cx.notify();
                                                        }
                                                    });
                                                }
                                                _ => {}
                                            },
                                        );
                                    },
                                )
                                .absolute()
                                .inset_0(),
                            );
                    } else {
                        row = row.on_click(cx.listener(move |this, _, _, cx| {
                            if is_unavailable {
                                return;
                            }
                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                let g_idx = ds.strip_groups.iter().position(|g| {
                                    g.cat.eq_ignore_ascii_case(&cat_for_toggle)
                                        || (!multi_gpu
                                            && cat_for_toggle.eq_ignore_ascii_case("gpu")
                                            && g.cat.eq_ignore_ascii_case("gpu:0"))
                                });
                                if let Some(gi) = g_idx {
                                    if let Some(pos) = ds.strip_groups[gi]
                                        .metrics
                                        .iter()
                                        .position(|x| x == &mk_owned)
                                    {
                                        if ds.strip_groups[gi].metrics.len() <= 1 {
                                            if ds.strip_groups.len() <= 1 {
                                                return;
                                            }
                                            ds.push_undo();
                                            ds.strip_groups.remove(gi);
                                            ds.strip_selected_idx = ds
                                                .strip_selected_idx
                                                .min(ds.strip_groups.len().saturating_sub(1));
                                        } else {
                                            ds.push_undo();
                                            ds.strip_groups[gi].metrics.remove(pos);
                                        }
                                    } else {
                                        ds.push_undo();
                                        ds.strip_groups[gi].metrics.push(mk_owned.clone());
                                        ds.strip_selected_idx = gi;
                                    }
                                } else {
                                    ds.push_undo();
                                    ds.strip_groups.push(MinimalStripGroup {
                                        cat: cat_for_toggle.clone(),
                                        metrics: vec![mk_owned.clone()],
                                    });
                                    ds.strip_selected_idx = ds.strip_groups.len().saturating_sub(1);
                                }
                                ds.sync_dirty();
                                cx.notify();
                            }
                        }));
                    }
                    rows_ui.push(row.into_any_element());
                }

                if cat_key == "time" {
                    rows_ui.push(
                        Button::new("strip-lib-time-seconds")
                            .w_full()
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_start()
                            .gap(px(7.))
                            .text_size(theme::font(12.))
                            .text_color(if clock_sec { p.ink } else { p.muted })
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                    ds.push_undo();
                                    ds.draft_clock_show_seconds = !ds.draft_clock_show_seconds;
                                    ds.sync_dirty();
                                    cx.notify();
                                }
                            }))
                            .child(self.check_box(clock_sec, false))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(label("components.alcor.clock.showSeconds")),
                            )
                            .into_any_element(),
                    );
                }

                div()
                    .w_full()
                    .pt(px(8.))
                    .mt(px(4.))
                    .border_t_1()
                    .border_color(p.stroke)
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .children(rows_ui)
                    .into_any_element()
            });

            let cat_for_hdr = cat_key.clone();
            let badge: AnyElement = if active_count > 0 {
                div()
                    .px(px(6.))
                    .py(px(1.5))
                    .rounded(px(4.))
                    .bg(p.accent.opacity(0.14))
                    .text_size(theme::font(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.accent)
                    .flex_shrink_0()
                    .child(tr!(
                        "components.alcor.minimal.stripCount",
                        count = active_count
                    ))
                    .into_any_element()
            } else {
                div()
                    .px(px(6.))
                    .py(px(1.5))
                    .rounded(px(4.))
                    .bg(p.stroke)
                    .text_size(theme::font(10.5))
                    .text_color(p.muted)
                    .flex_shrink_0()
                    .child(label("components.alcor.minimal.stripInactive"))
                    .into_any_element()
            };

            library_cards.push(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(9.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if is_expanded {
                        p.accent.opacity(0.45)
                    } else {
                        p.stroke
                    })
                    .bg(p.layer)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(format!("strip-lib-hdr-{cat_key}")))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                    if ds
                                        .strip_expanded_cat
                                        .as_deref()
                                        .is_some_and(|c| c.eq_ignore_ascii_case(&cat_for_hdr))
                                    {
                                        ds.strip_expanded_cat = None;
                                    } else {
                                        ds.strip_expanded_cat = Some(cat_for_hdr.clone());
                                        if let Some(i) = ds
                                            .strip_groups
                                            .iter()
                                            .position(|g| g.cat.eq_ignore_ascii_case(&cat_for_hdr))
                                        {
                                            ds.strip_selected_idx = i;
                                        }
                                    }
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .w(px(10.))
                                            .text_size(theme::font(10.5))
                                            .text_color(p.muted)
                                            .flex_shrink_0()
                                            .child(if is_expanded { "▾" } else { "▸" }),
                                    )
                                    .child(
                                        icon(strip_cat_icon_name(&cat_key), accent).size(px(14.)),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::font(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.ink)
                                            .truncate()
                                            .child(title_str),
                                    ),
                            )
                            .child(badge),
                    )
                    .children(expanded_body)
                    .into_any_element(),
            );
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(crate::frontend::monitor_editor::backdrop(
                        self.stage_backdrop(),
                        px(0.),
                        dark_app,
                    ))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .p(px(18.))
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(
                                div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(theme::font(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.muted)
                                    .child(label("components.alcor.minimal.stripPreview")),
                            )
                            .child(
                                Button::new("strip-preview-sep-toggle")
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(if show_sep {
                                        p.accent.opacity(0.45)
                                    } else {
                                        p.stroke
                                    })
                                    .bg(if show_sep {
                                        p.accent.opacity(0.10)
                                    } else {
                                        p.layer
                                    })
                                    .hover(move |s| s.bg(p.hover))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(theme::font(11.5))
                                    .text_color(if show_sep { p.accent } else { p.muted })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                            ds.push_undo();
                                            ds.strip_separator = !ds.strip_separator;
                                            ds.sync_dirty();
                                            cx.notify();
                                        }
                                    }))
                                    .child(self.check_box(show_sep, false))
                                    .child(label("components.alcor.minimal.stripSepTitle")),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .flex_shrink_0()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(p.stroke_strong)
                            .bg(if dark_app {
                                hsla(222. / 360., 0.26, 0.13, 0.98)
                            } else {
                                hsla(0., 0., 1., 0.98)
                            })
                            .shadow_sm()
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("strip-preview-scroll")
                                    .w_full()
                                    .px(px(10.))
                                    .pt(px(8.))
                                    .pb(px(8. + scrollbar::SIZE))
                                    .overflow_x_scroll()
                                    .track_scroll(&state.strip_preview_scroll)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.))
                                    .children(preview_els),
                            )
                            .child(
                                scrollbar::scrollbar(
                                    "strip-preview-hscroll",
                                    &state.strip_preview_scroll,
                                    dark_app,
                                )
                                .horizontal()
                                .track_margin(4.),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.muted)
                                                    .child(label(
                                                        "components.alcor.minimal.stripOrderTitle",
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .px(px(8.))
                                                    .py(px(2.))
                                                    .rounded(px(99.))
                                                    .bg(p.accent.opacity(if dark_app {
                                                        0.16
                                                    } else {
                                                        0.10
                                                    }))
                                                    .text_size(theme::font(11.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.accent)
                                                    .child(label(
                                                        "components.alcor.minimal.stripOrderDirection",
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::font(11.5))
                                            .text_color(p.faint)
                                            .child(label("components.alcor.minimal.stripDragHint")),
                                    ),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        div()
                                            .id("strip-vlist-scroll")
                                            .size_full()
                                            .overflow_y_scroll()
                                            .track_scroll(&state.strip_list_scroll)
                                            .pr(px(4. + scrollbar::SIZE))
                                            .pb(px(6.))
                                            .flex()
                                            .flex_col()
                                            .gap(px(7.))
                                            .children(vlist_rows),
                                    )
                                    .child(
                                        scrollbar::scrollbar(
                                            "strip-vlist-vscroll",
                                            &state.strip_list_scroll,
                                            dark_app,
                                        )
                                        .track_margin(2.),
                                    ),
                            ),
                    ),
                ),
            )
            .child(
                div()
                    .w(px(310.))
                    .flex_shrink_0()
                    .border_l_1()
                    .border_color(p.stroke)
                    .bg(p.background)
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(theme::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.ink)
                            .child(label("components.alcor.minimal.stripLibraryTitle")),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("strip-right-library-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&state.palette_scroll)
                                    .pr(px(4. + scrollbar::SIZE))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .children(library_cards),
                            )
                            .child(
                                scrollbar::scrollbar(
                                    "strip-lib-vscroll",
                                    &state.palette_scroll,
                                    dark_app,
                                )
                                .track_margin(2.),
                            ),
                    ),
            )
            .into_any_element()
    }
}
