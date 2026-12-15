//! Alcor Desktop Monitor HUD (Xbox Game Bar inspired performance overlay).
//! - Pure transparent mode (`pure_transparent = true`) completely disables DWM blur & background fill.
//! - Frosted glass mode respects Light/Dark/System theme, opacity 15%..100%, and live Windows Accent Color.
//! - Categorized left pane: CPU / GPU 0 / GPU 1 (Task Manager order) / Memory / Disk (Read & Write split) /
//!   Network (Download & Upload split) / System / Frame Rate (FPS & 1% Low).
//! - Clean Chinese labels with no duplicated unit/prefix clutter; device hardware model sits neatly below
//!   the giant primary readout (never "gpu:").
//! - Supports user-adjustable left/right split ratio, custom dragged size, and font scaling.

use super::*;
use crate::settings::{DeskGrouping, DeskLayout, DeskStyle, Metric};
use argus_service::FpsSnapshot;
use gpui_kit::gpui::{PathBuilder, fill};
use std::cell::RefCell;
use std::rc::Rc;

pub(in crate::frontend) use argus_view_logic::monitor_projection::{Curve, groups};

pub(in crate::frontend) const PANEL_WIDTH_SINGLE: f32 = 352.;
pub(in crate::frontend) const PANEL_WIDTH_DOUBLE: f32 = 508.;

pub(in crate::frontend) fn panel_width(_style: DeskStyle) -> f32 {
    PANEL_WIDTH_SINGLE
}

/// Live readings & visual prefs rendered in Desktop Monitor.
#[derive(Clone, Default, PartialEq)]
pub(in crate::frontend) struct XboxExtras {
    pub cpu_model: String,
    /// Task-Manager-ordered `(reading_device_key, clean_model_name)` for each GPU.
    pub gpu_devices: Vec<(String, String)>,
    /// `(reading_device_key, clean_model_name)` for each disk & NIC.
    pub disk_devices: Vec<(String, String)>,
    pub nic_devices: Vec<(String, String)>,
    pub main_gpu_key: String,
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
    pub selected_key: String,
    pub show_fps: bool,
    pub show_low_fps: bool,
    pub show_frametime: bool,
    pub show_low_01_fps: bool,
    pub show_avg_fps: bool,
    pub show_api: bool,
    pub show_chart: bool,
    /// When true, background & borders are 100% transparent without frost blur.
    pub pure_transparent: bool,
    /// "system" | "dark" | "light"
    pub bg_theme: String,
    pub opacity: u8,
    pub left_ratio_pct: u8,
    pub custom_width: Option<f32>,
    pub custom_height: Option<f32>,
    pub font_scale_pct: u8,
    pub locked: bool,
    pub cat_order: Vec<String>,
    pub fps_order: Vec<String>,
}

pub(in crate::frontend) fn panel_width_for(gauges_len: usize, extras: Option<&XboxExtras>) -> f32 {
    if let Some(w) = extras.and_then(|e| e.custom_width) {
        return w.clamp(130., 1280.);
    }
    let scale = extras.map_or(1.0, |e| (e.font_scale_pct.clamp(80, 150) as f32) / 100.0);
    let extra_rows = extras.map_or(0, |e| {
        let rtss_rows = if e.rtss_connected {
            usize::from(e.show_frametime)
                + usize::from(e.show_low_01_fps)
                + usize::from(e.show_avg_fps)
                + usize::from(e.show_api)
        } else {
            0
        };
        usize::from(e.show_fps) + usize::from(e.show_low_fps) + rtss_rows
    });
    let show_chart = extras.map_or(true, |e| e.show_chart);
    let many_rows = gauges_len + extra_rows > 4;
    if !show_chart {
        let base = if many_rows { 268. } else { 154. };
        return (base * scale).clamp(130., 560.);
    }
    let base = if many_rows {
        PANEL_WIDTH_DOUBLE
    } else {
        PANEL_WIDTH_SINGLE
    };
    (base * scale).clamp(300., 1200.)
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
    let alpha = (f32::from(opacity) / 100.0 * if dark { 0.68 } else { 0.72 }).clamp(0.05, 0.92);
    if dark {
        hsla(220. / 360., 0.14, 0.11, alpha)
    } else {
        hsla(210. / 360., 0.16, 0.96, alpha)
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

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum MetricCat {
    Cpu,
    Gpu(usize),
    Memory,
    Disk,
    Network,
    System,
    FrameRate,
}

impl MetricCat {
    fn title(&self, multi_gpu: bool) -> String {
        match self {
            MetricCat::Cpu => "CPU".into(),
            MetricCat::Gpu(idx) => {
                if multi_gpu {
                    format!("GPU {idx}")
                } else {
                    "GPU".into()
                }
            }
            MetricCat::Memory => crate::frontend::theme::label("components.alcor.desk.catMemory"),
            MetricCat::Disk => crate::frontend::theme::label("components.alcor.desk.catDisk"),
            MetricCat::Network => crate::frontend::theme::label("components.alcor.desk.catNetwork"),
            MetricCat::System => crate::frontend::theme::label("components.alcor.desk.catSystem"),
            MetricCat::FrameRate => crate::frontend::theme::label("components.alcor.desk.catFps"),
        }
    }
}

#[derive(Clone)]
struct GameBarRow {
    key: String,
    cat: MetricCat,
    label: String,
    value_short: String,
    big_value: String,
    subtitle: String,
    y_max_label: String,
    y_max: f32,
    samples: Vec<f32>,
    level: Level,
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

fn gpu_index_and_name(device: Option<&str>, extras: Option<&XboxExtras>) -> (usize, String) {
    let Some(ex) = extras else {
        return (0, String::new());
    };
    if ex.gpu_devices.is_empty() {
        return (0, String::new());
    }
    if let Some(key) = device
        && let Some((idx, (_, name))) = ex
            .gpu_devices
            .iter()
            .enumerate()
            .find(|(_, (k, _))| k == key)
    {
        return (idx, name.clone());
    }
    if !ex.main_gpu_key.is_empty()
        && let Some((idx, (_, name))) = ex
            .gpu_devices
            .iter()
            .enumerate()
            .find(|(_, (k, _))| k == &ex.main_gpu_key)
    {
        return (idx, name.clone());
    }
    (0, ex.gpu_devices[0].1.clone())
}

fn device_model_name(device: Option<&str>, list: &[(String, String)]) -> String {
    if list.is_empty() {
        return String::new();
    }
    if let Some(key) = device
        && let Some((_, name)) = list.iter().find(|(k, _)| k == key)
    {
        return shorten_hw_name(name);
    }
    if list.len() == 1 {
        shorten_hw_name(&list[0].1)
    } else {
        crate::frontend::theme::label("components.alcor.desk.allActive")
    }
}

fn clean_metric_label(metric: Metric) -> String {
    let key = match metric {
        Metric::Cpu => "components.alcor.desk.usage",
        Metric::CpuTemperature => "components.alcor.desk.temp",
        Metric::CpuClock => "components.alcor.desk.clock",
        Metric::CpuPower => "components.alcor.desk.power",
        Metric::Gpu => "components.alcor.desk.usage",
        Metric::GpuTemperature => "components.alcor.desk.temp",
        Metric::GpuMemory => "components.alcor.desk.vram",
        Metric::GpuClock => "components.alcor.desk.clock",
        Metric::GpuPower => "components.alcor.desk.power",
        Metric::GpuFan => "components.alcor.desk.fan",
        Metric::Memory => "components.alcor.desk.usage",
        Metric::MemoryUsed => "components.alcor.desk.used",
        Metric::Disk => "components.alcor.desk.rw",
        Metric::DiskActive => "components.alcor.desk.activeTime",
        Metric::DiskTemperature => "components.alcor.desk.temp",
        Metric::Network => "components.alcor.desk.netIo",
        Metric::Battery => "components.alcor.desk.battery",
        Metric::Uptime => "components.alcor.desk.uptime",
    };
    crate::frontend::theme::label(key)
}

fn format_part_text(p: Option<&Part>) -> String {
    match p {
        Some(part) if !part.text.trim().is_empty() => part.text.clone(),
        _ => "—".to_string(),
    }
}

fn single_gauge_value_text(g: &Gauge) -> String {
    let text = g
        .parts
        .iter()
        .map(|p| p.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if text.trim().is_empty() {
        "—".to_string()
    } else {
        text
    }
}

fn build_rows(drawn: &Drawn<'_>) -> Vec<GameBarRow> {
    let mut rows = Vec::new();
    let extras = drawn.extras;

    for (idx, g) in drawn.gauges.iter().enumerate() {
        let base_key = g.reading.text();
        let dev = g.reading.device.as_deref();

        // Split paired Disk (Read / Write) and Network (Download / Upload) into two distinct rows.
        if g.reading.metric == Metric::Disk {
            let disk_model = extras.map_or_else(String::new, |ex| {
                device_model_name(dev, &ex.disk_devices)
            });
            let read_val = format_part_text(g.parts.first());
            let write_val = format_part_text(g.parts.get(1));
            let read_samples: Vec<f32> = drawn
                .curves
                .get(idx)
                .and_then(|c| c.first())
                .filter(|s| s.len() >= 2)
                .map(|s| s.iter().map(|&v| v * 100.0).collect())
                .unwrap_or_else(|| vec![0.0; 2]);
            let write_samples: Vec<f32> = drawn
                .curves
                .get(idx)
                .and_then(|c| c.get(1))
                .filter(|s| s.len() >= 2)
                .map(|s| s.iter().map(|&v| v * 100.0).collect())
                .unwrap_or_else(|| vec![0.0; 2]);

            rows.push(GameBarRow {
                key: format!("{base_key}:read"),
                cat: MetricCat::Disk,
                label: crate::frontend::theme::label("components.alcor.desk.read"),
                value_short: read_val.clone(),
                big_value: read_val,
                subtitle: disk_model.clone(),
                y_max_label: crate::frontend::theme::label("components.alcor.desk.peak"),
                y_max: 100.0,
                samples: read_samples,
                level: Level::Normal,
            });
            rows.push(GameBarRow {
                key: format!("{base_key}:write"),
                cat: MetricCat::Disk,
                label: crate::frontend::theme::label("components.alcor.desk.write"),
                value_short: write_val.clone(),
                big_value: write_val,
                subtitle: disk_model,
                y_max_label: crate::frontend::theme::label("components.alcor.desk.peak"),
                y_max: 100.0,
                samples: write_samples,
                level: Level::Normal,
            });
            continue;
        }

        if g.reading.metric == Metric::Network {
            let nic_model = extras.map_or_else(String::new, |ex| {
                device_model_name(dev, &ex.nic_devices)
            });
            let rx_val = format_part_text(g.parts.first());
            let tx_val = format_part_text(g.parts.get(1));
            let rx_samples: Vec<f32> = drawn
                .curves
                .get(idx)
                .and_then(|c| c.first())
                .filter(|s| s.len() >= 2)
                .map(|s| s.iter().map(|&v| v * 100.0).collect())
                .unwrap_or_else(|| vec![0.0; 2]);
            let tx_samples: Vec<f32> = drawn
                .curves
                .get(idx)
                .and_then(|c| c.get(1))
                .filter(|s| s.len() >= 2)
                .map(|s| s.iter().map(|&v| v * 100.0).collect())
                .unwrap_or_else(|| vec![0.0; 2]);

            rows.push(GameBarRow {
                key: format!("{base_key}:rx"),
                cat: MetricCat::Network,
                label: crate::frontend::theme::label("components.alcor.desk.download"),
                value_short: rx_val.clone(),
                big_value: rx_val,
                subtitle: nic_model.clone(),
                y_max_label: crate::frontend::theme::label("components.alcor.desk.peak"),
                y_max: 100.0,
                samples: rx_samples,
                level: pair_level(g, 0),
            });
            rows.push(GameBarRow {
                key: format!("{base_key}:tx"),
                cat: MetricCat::Network,
                label: crate::frontend::theme::label("components.alcor.desk.upload"),
                value_short: tx_val.clone(),
                big_value: tx_val,
                subtitle: nic_model,
                y_max_label: crate::frontend::theme::label("components.alcor.desk.peak"),
                y_max: 100.0,
                samples: tx_samples,
                level: pair_level(g, 1),
            });
            continue;
        }

        let samples: Vec<f32> = drawn
            .curves
            .get(idx)
            .and_then(|c| c.first())
            .filter(|s| !s.is_empty())
            .map(|s| s.iter().map(|&v| v * 100.0).collect())
            .unwrap_or_else(|| {
                let pct = (g.fraction.unwrap_or(0.0) as f32) * 100.0;
                vec![pct; 2]
            });

        let (cat, subtitle) = match g.reading.metric {
            Metric::Cpu | Metric::CpuTemperature | Metric::CpuClock | Metric::CpuPower => (
                MetricCat::Cpu,
                extras
                    .map(|e| shorten_hw_name(&e.cpu_model))
                    .unwrap_or_default(),
            ),
            Metric::Gpu
            | Metric::GpuTemperature
            | Metric::GpuMemory
            | Metric::GpuClock
            | Metric::GpuPower
            | Metric::GpuFan => {
                let (gpu_idx, model) = gpu_index_and_name(dev, extras);
                (MetricCat::Gpu(gpu_idx), shorten_hw_name(&model))
            }
            Metric::Memory | Metric::MemoryUsed => {
                let mem_sub = match (
                    extras.and_then(|e| e.ram_used_gb),
                    extras.and_then(|e| e.ram_total_gb),
                ) {
                    (Some(u), Some(t)) if t > 0.0 => argus_core::tr!(
                        "components.alcor.desk.memUsedDetail",
                        used = format!("{u:.1}"),
                        total = format!("{t:.1}")
                    ),
                    _ => String::new(),
                };
                (MetricCat::Memory, mem_sub)
            }
            Metric::DiskActive | Metric::DiskTemperature => {
                let disk_model = extras.map_or_else(String::new, |ex| {
                    device_model_name(dev, &ex.disk_devices)
                });
                (MetricCat::Disk, disk_model)
            }
            Metric::Battery | Metric::Uptime => (MetricCat::System, String::new()),
            Metric::Disk | Metric::Network => unreachable!(),
        };

        let val_s = single_gauge_value_text(g);
        rows.push(GameBarRow {
            key: base_key,
            cat,
            label: clean_metric_label(g.reading.metric),
            value_short: val_s.clone(),
            big_value: val_s,
            subtitle,
            y_max_label: "100".into(),
            y_max: 100.0,
            samples,
            level: g.level,
        });
    }

    // Emit FPS & 1% Low rows in user-configured drag order
    let default_fps_order = ["fps".to_string(), "fps_low".to_string()];
    let fps_order_slice: &[String] = extras
        .map(|e| e.fps_order.as_slice())
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_fps_order);
    let mut fps_emitted = false;
    let mut low_emitted = false;
    for key in fps_order_slice
        .iter()
        .map(String::as_str)
        .chain(["fps", "fps_low"])
    {
        if key == "fps" && !fps_emitted {
            fps_emitted = true;
            if extras.map_or(true, |e| e.show_fps) {
                let (val_s, sub_s, fps_samples, y_max) = if let Some(ex) = extras {
                    if ex.fps.active && ex.fps.fps > 0.5 {
                        let peak = ex
                            .fps_curve
                            .iter()
                            .copied()
                            .fold(60.0f32, f32::max)
                            .max(ex.fps.fps);
                        let ceiling = if peak <= 60.0 {
                            60.0
                        } else if peak <= 120.0 {
                            120.0
                        } else if peak <= 165.0 {
                            165.0
                        } else if peak <= 240.0 {
                            240.0
                        } else {
                            (peak / 60.0).ceil() * 60.0
                        };
                        let sub = format!("{:.1} ms", ex.fps.frametime_ms);
                        let samples = if ex.fps_curve.len() >= 2 {
                            ex.fps_curve.clone()
                        } else {
                            vec![ex.fps.fps; 2]
                        };
                        (format!("{:.0}", ex.fps.fps), sub, samples, ceiling)
                    } else {
                        (
                            "--".into(),
                            crate::frontend::theme::label("components.alcor.desk.waiting3d"),
                            vec![0.0; 2],
                            60.0,
                        )
                    }
                } else {
                    ("--".into(), String::new(), vec![0.0; 2], 60.0)
                };

                rows.push(GameBarRow {
                    key: "fps".into(),
                    cat: MetricCat::FrameRate,
                    label: "FPS".into(),
                    value_short: val_s.clone(),
                    big_value: val_s,
                    subtitle: sub_s,
                    y_max_label: format!("{y_max:.0}"),
                    y_max,
                    samples: fps_samples,
                    level: Level::Normal,
                });
            }
        } else if key == "fps_low" && !low_emitted {
            low_emitted = true;
            if extras.map_or(false, |e| e.show_low_fps) {
                let (val_s, sub_s, low_samples, y_max) = if let Some(ex) = extras {
                    if ex.fps.active && ex.fps.fps_1_percent_low > 0.5 {
                        let peak = ex
                            .low_fps_curve
                            .iter()
                            .copied()
                            .fold(60.0f32, f32::max)
                            .max(ex.fps.fps_1_percent_low);
                        let ceiling = if peak <= 60.0 {
                            60.0
                        } else if peak <= 120.0 {
                            120.0
                        } else if peak <= 240.0 {
                            240.0
                        } else {
                            (peak / 60.0).ceil() * 60.0
                        };
                        let samples = if ex.low_fps_curve.len() >= 2 {
                            ex.low_fps_curve.clone()
                        } else {
                            vec![ex.fps.fps_1_percent_low; 2]
                        };
                        (
                            format!("{:.0}", ex.fps.fps_1_percent_low),
                            crate::frontend::theme::label("components.alcor.desk.fps1Low"),
                            samples,
                            ceiling,
                        )
                    } else {
                        (
                            "--".into(),
                            crate::frontend::theme::label("components.alcor.desk.waiting3d"),
                            vec![0.0; 2],
                            60.0,
                        )
                    }
                } else {
                    ("--".into(), String::new(), vec![0.0; 2], 60.0)
                };

                rows.push(GameBarRow {
                    key: "fps_low".into(),
                    cat: MetricCat::FrameRate,
                    label: "1% Low".into(),
                    value_short: val_s.clone(),
                    big_value: val_s,
                    subtitle: sub_s,
                    y_max_label: format!("{y_max:.0}"),
                    y_max,
                    samples: low_samples,
                    level: Level::Normal,
                });
            }
        }
    }

    // Emit RTSS-exclusive high-precision metrics (Frametime + curve, 0.1% Low, Avg FPS, Graphics API)
    // only while RTSS sampling is actively connected.
    if let Some(ex) = extras
        && ex.rtss_connected
    {
        if ex.show_frametime {
            let (val_s, big_s, sub_s, samples, y_max) = if let Some(ft) = ex.rtss_frametime_ms
                && ft > 0.05
            {
                let peak = ex
                    .frametime_curve
                    .iter()
                    .copied()
                    .fold(16.7f32, f32::max)
                    .max(ft);
                let ceiling = if peak <= 16.7 {
                    20.0
                } else if peak <= 33.4 {
                    40.0
                } else {
                    (peak / 10.0).ceil() * 10.0
                };
                let s = if ex.frametime_curve.len() >= 2 {
                    ex.frametime_curve.clone()
                } else {
                    vec![ft; 2]
                };
                (
                    format!("{ft:.1} ms"),
                    format!("{ft:.1} ms"),
                    crate::frontend::theme::label("components.alcor.desk.frametimeSub"),
                    s,
                    ceiling,
                )
            } else {
                (
                    "--".into(),
                    "--".into(),
                    crate::frontend::theme::label("components.alcor.desk.waiting3d"),
                    vec![0.0; 2],
                    20.0,
                )
            };
            rows.push(GameBarRow {
                key: "fps_frametime".into(),
                cat: MetricCat::FrameRate,
                label: crate::frontend::theme::label("components.alcor.desk.frametime"),
                value_short: val_s,
                big_value: big_s,
                subtitle: sub_s,
                y_max_label: format!("{y_max:.0} ms"),
                y_max,
                samples,
                level: Level::Normal,
            });
        }
        if ex.show_low_01_fps {
            let (val_s, sub_s, samples, y_max) = if let Some(v) = ex.rtss_low_01_fps && v > 0.5 {
                let peak = ex
                    .low_01_fps_curve
                    .iter()
                    .copied()
                    .fold(60.0f32, f32::max)
                    .max(v);
                let ceiling = if peak <= 60.0 {
                    60.0
                } else if peak <= 120.0 {
                    120.0
                } else if peak <= 240.0 {
                    240.0
                } else {
                    (peak / 60.0).ceil() * 60.0
                };
                let s = if ex.low_01_fps_curve.len() >= 2 {
                    ex.low_01_fps_curve.clone()
                } else {
                    vec![v; 2]
                };
                (
                    format!("{v:.0}"),
                    crate::frontend::theme::label("components.alcor.desk.fps01Low"),
                    s,
                    ceiling,
                )
            } else {
                (
                    "--".into(),
                    crate::frontend::theme::label("components.alcor.desk.waiting3d"),
                    vec![0.0; 2],
                    60.0,
                )
            };
            rows.push(GameBarRow {
                key: "fps_low_01".into(),
                cat: MetricCat::FrameRate,
                label: "0.1% Low".into(),
                value_short: val_s.clone(),
                big_value: val_s,
                subtitle: sub_s,
                y_max_label: format!("{y_max:.0}"),
                y_max,
                samples,
                level: Level::Normal,
            });
        }
        if ex.show_avg_fps {
            let (val_s, sub_s, samples, y_max) = if let Some(v) = ex.rtss_avg_fps && v > 0.5 {
                let ceiling = if v <= 60.0 {
                    60.0
                } else if v <= 120.0 {
                    120.0
                } else if v <= 240.0 {
                    240.0
                } else {
                    (v / 60.0).ceil() * 60.0
                };
                let s = if ex.fps_curve.len() >= 2 {
                    ex.fps_curve.clone()
                } else {
                    vec![v; 2]
                };
                (
                    format!("{v:.0}"),
                    crate::frontend::theme::label("components.alcor.desk.fpsAvgSub"),
                    s,
                    ceiling,
                )
            } else {
                (
                    "--".into(),
                    crate::frontend::theme::label("components.alcor.desk.waiting3d"),
                    vec![0.0; 2],
                    60.0,
                )
            };
            rows.push(GameBarRow {
                key: "fps_avg".into(),
                cat: MetricCat::FrameRate,
                label: crate::frontend::theme::label("components.alcor.desk.fpsAvg"),
                value_short: val_s.clone(),
                big_value: val_s,
                subtitle: sub_s,
                y_max_label: format!("{y_max:.0}"),
                y_max,
                samples,
                level: Level::Normal,
            });
        }
        if ex.show_api {
            let api_s = ex.rtss_api.clone().unwrap_or_else(|| "--".into());
            let sub_s = if ex.rtss_api.is_some() {
                crate::frontend::theme::label("components.alcor.desk.graphicsApiSub")
            } else {
                crate::frontend::theme::label("components.alcor.desk.waiting3d")
            };
            let s = if ex.fps_curve.len() >= 2 {
                ex.fps_curve.clone()
            } else {
                vec![0.0; 2]
            };
            rows.push(GameBarRow {
                key: "fps_api".into(),
                cat: MetricCat::FrameRate,
                label: crate::frontend::theme::label("components.alcor.desk.graphicsApi"),
                value_short: api_s.clone(),
                big_value: api_s,
                subtitle: sub_s,
                y_max_label: "FPS".into(),
                y_max: 120.0,
                samples: s,
                level: Level::Normal,
            });
        }
    }

    rows
}

/// Renders the Desktop Monitor HUD panel.
pub(in crate::frontend) fn panel(
    drawn: &Drawn<'_>,
    width: Option<f32>,
    p: &Palette,
    _window: &Window,
    _cx: &App,
) -> Div {
    let rows = build_rows(drawn);
    let dark = effective_dark(drawn.extras, p);
    let pure = drawn.extras.is_some_and(|e| e.pure_transparent);
    let opacity = drawn.extras.map_or(80, |e| e.opacity);
    let font_scale = drawn
        .extras
        .map_or(1.0, |e| (e.font_scale_pct.clamp(80, 150) as f32) / 100.0);
    let left_ratio = drawn
        .extras
        .map_or(0.46, |e| (e.left_ratio_pct.clamp(30, 72) as f32) / 100.0);
    let locked = drawn.extras.is_some_and(|e| e.locked);

    let accent_rgb = crate::shell::alcor_render::system_accent_rgb(dark);
    let curve_stroke = crate::shell::alcor_render::rgb_to_hsla(accent_rgb, 0.96);
    let curve_fill =
        crate::shell::alcor_render::rgb_to_hsla(accent_rgb, if dark { 0.24 } else { 0.20 });

    let ink_hi = if dark {
        hsla(0., 0., 1.0, 0.99)
    } else {
        hsla(220. / 360., 0.16, 0.08, 0.98)
    };
    let ink_high = if dark {
        hsla(38. / 360., 0.90, 0.62, 0.99)
    } else {
        hsla(38. / 360., 1.0, 0.38, 0.99)
    };
    let ink_critical = if dark {
        hsla(0., 1.0, 0.71, 0.99)
    } else {
        hsla(6. / 360., 0.75, 0.44, 0.99)
    };
    let value_color = move |level: Level| match level {
        Level::Normal => ink_hi,
        Level::High => ink_high,
        Level::Critical => ink_critical,
    };
    let ink_sub = if dark {
        hsla(215. / 360., 0.14, 0.90, 0.84)
    } else {
        hsla(220. / 360., 0.14, 0.20, 0.82)
    };
    let ink_dim = if dark {
        hsla(215. / 360., 0.14, 0.85, 0.68)
    } else {
        hsla(220. / 360., 0.12, 0.28, 0.66)
    };
    let pill_bg = if dark {
        hsla(0., 0., 1.0, if pure { 0.22 } else { 0.14 })
    } else {
        hsla(0., 0., 0.0, if pure { 0.14 } else { 0.08 })
    };
    let pill_border = if dark {
        hsla(0., 0., 1.0, 0.24)
    } else {
        hsla(0., 0., 0.0, 0.16)
    };
    let _ = opacity;
    let rule_color = if dark {
        hsla(0., 0., 1.0, 0.20)
    } else {
        hsla(0., 0., 0.0, 0.18)
    };

    let selected_key = drawn
        .extras
        .map(|e| e.selected_key.as_str())
        .unwrap_or("cpu");
    let featured_idx = rows
        .iter()
        .position(|r| r.key.eq_ignore_ascii_case(selected_key))
        .or_else(|| {
            // Handle device-qualified keys cleanly (e.g. "disk:read" -> "disk@0:read",
            // "gpu" -> "gpu@0") without falsely matching "gpuTemperature" or "fps_low".
            rows.iter().position(|r| {
                if let Some((metric_part, suffix)) = selected_key.split_once(':') {
                    let metric_match = r.key.eq_ignore_ascii_case(selected_key)
                        || (r.key.starts_with(metric_part)
                            && r.key.as_bytes().get(metric_part.len()) == Some(&b'@')
                            && r.key.ends_with(&format!(":{suffix}")));
                    metric_match
                } else {
                    r.key.starts_with(selected_key)
                        && matches!(
                            r.key.as_bytes().get(selected_key.len()),
                            Some(b'@' | b':')
                        )
                }
            })
        })
        .unwrap_or(0);

    let show_chart = drawn.extras.map_or(true, |e| e.show_chart);

    let panel_w = width.unwrap_or_else(|| panel_width_for(drawn.gauges.len(), drawn.extras));
    let left_w = if !show_chart {
        panel_w
    } else {
        (panel_w * left_ratio).clamp(112., panel_w - 120.)
    };
    let two_cols = rows.len() > 4 && left_w >= 190.;

    let row_h = (27.0 * font_scale).round();
    let row_fs = (12.0 * font_scale).round();
    let cat_fs = (10.5 * font_scale).round();
    let cat_h = (cat_fs + 5.0).round();

    let make_row_el = |idx: usize, row: &GameBarRow| -> AnyElement {
        let is_sel = show_chart && idx == featured_idx;
        let key_click = row.key.clone();
        let on_select = if show_chart { drawn.on_select.clone() } else { None };
        let mut item = div()
            .id(SharedString::from(format!("desk-row-{idx}-{}", row.key)))
            .w_full()
            .h(px(row_h))
            .px(px(6.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(4.))
            .when(show_chart, |d| d.cursor_pointer())
            .when(is_sel, |d| {
                d.bg(pill_bg).when(!pure, |d| d.border_1().border_color(pill_border))
            })
            .child(
                div()
                    .text_size(px(row_fs))
                    .font_weight(if is_sel {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if is_sel { ink_hi } else { ink_sub })
                    .truncate()
                    .child(row.label.clone()),
            )
            .child(
                div()
                    .text_size(px(row_fs))
                    .font_weight(if is_sel {
                        FontWeight::BOLD
                    } else {
                        FontWeight::SEMIBOLD
                    })
                    .text_color(value_color(row.level))
                    .flex_shrink_0()
                    .child(row.value_short.clone()),
            );

        if let Some(cb) = on_select {
            item = item.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cb(key_click.clone(), window, cx);
            });
        }
        item.into_any_element()
    };

    // Build ordered list of categories present in rows following user-dragged `cat_order`.
    let cat_kind_key = |cat: &MetricCat| -> &'static str {
        match cat {
            MetricCat::Cpu => "cpu",
            MetricCat::Gpu(_) => "gpu",
            MetricCat::Memory => "memory",
            MetricCat::Disk => "disk",
            MetricCat::Network => "network",
            MetricCat::System => "other",
            MetricCat::FrameRate => "fps",
        }
    };
    let cat_order_ref: &[String] = drawn
        .extras
        .map(|e| e.cat_order.as_slice())
        .unwrap_or(&[]);
    let mut cats_present: Vec<MetricCat> = Vec::new();
    for r in &rows {
        if !cats_present.contains(&r.cat) {
            cats_present.push(r.cat.clone());
        }
    }
    cats_present.sort_by_key(|cat| {
        let key = cat_kind_key(cat);
        let rank = cat_order_ref
            .iter()
            .position(|k| k == key)
            .unwrap_or(usize::MAX);
        (rank, cat.clone())
    });

    let multi_gpu = drawn
        .extras
        .is_some_and(|e| e.gpu_devices.len() > 1)
        || cats_present
            .iter()
            .filter(|c| matches!(c, MetricCat::Gpu(_)))
            .count()
            > 1;

    let mut cat_blocks: Vec<AnyElement> = Vec::new();
    let mut cat_rows_count = 0usize;
    for cat in &cats_present {
        let mut members: Vec<(usize, &GameBarRow)> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| &r.cat == cat)
            .collect();
        if members.is_empty() {
            continue;
        }
        let mut grid_rows: Vec<AnyElement> = Vec::new();
        if two_cols {
            let mut iter = members.drain(..);
            while let Some((i1, r1)) = iter.next() {
                cat_rows_count += 1;
                let second = iter.next();
                let mut pair = div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(div().flex_1().min_w_0().child(make_row_el(i1, r1)));
                if let Some((i2, r2)) = second {
                    pair = pair.child(div().flex_1().min_w_0().child(make_row_el(i2, r2)));
                } else {
                    pair = pair.child(div().flex_1().min_w_0());
                }
                grid_rows.push(pair.into_any_element());
            }
        } else {
            for (i, r) in members {
                cat_rows_count += 1;
                grid_rows.push(make_row_el(i, r));
            }
        }

        cat_blocks.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .h(px(cat_h))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .text_size(px(cat_fs))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink_dim)
                        .child(cat.title(multi_gpu)),
                )
                .children(grid_rows)
                .into_any_element(),
        );
    }

    let left_pane = div()
        .w(px(left_w))
        .flex_shrink_0()
        .py(px(10.))
        .pl(px(10.))
        .pr(px(4.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(cat_blocks);

    let featured = rows.get(featured_idx).cloned().unwrap_or(GameBarRow {
        key: "cpu".into(),
        cat: MetricCat::Cpu,
        label: crate::frontend::theme::label("components.alcor.desk.usage"),
        value_short: "0%".into(),
        big_value: "0%".into(),
        subtitle: drawn
            .extras
            .map(|e| shorten_hw_name(&e.cpu_model))
            .unwrap_or_default(),
        y_max_label: "100".into(),
        y_max: 100.0,
        samples: vec![0.0; 2],
        level: Level::Normal,
    });

    let samples = featured.samples.clone();
    let y_max = featured.y_max.max(1.0);

    // Chart automatically expands vertically to fill right_pane's entire lower portion.
    let chart_canvas = canvas(
        move |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            if samples.len() < 2 || f32::from(bounds.size.width) <= 4.0 {
                return;
            }
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let n = samples.len();

            let mut fill_path = PathBuilder::fill();
            fill_path.move_to(point(px(x0), px(y0 + h)));
            let mut stroke_path = PathBuilder::stroke(px(2.0));

            for (i, &val) in samples.iter().enumerate() {
                let frac_x = if n > 1 { i as f32 / (n - 1) as f32 } else { 1.0 };
                let frac_y = (val / y_max).clamp(0.0, 1.0);
                let px_x = x0 + frac_x * w;
                let px_y = y0 + h - frac_y * (h - 4.0) - 2.0;
                let pt = point(px(px_x), px(px_y));
                fill_path.line_to(pt);
                if i == 0 {
                    stroke_path.move_to(pt);
                } else {
                    stroke_path.line_to(pt);
                }
            }
            fill_path.line_to(point(px(x0 + w), px(y0 + h)));
            fill_path.close();

            if let Ok(built_fill) = fill_path.build() {
                window.paint_path(built_fill, curve_fill);
            }
            if let Ok(built_stroke) = stroke_path.build() {
                window.paint_path(built_stroke, curve_stroke);
            }
            window.paint_quad(fill(
                Bounds::new(point(px(x0), px(y0 + h - 1.0)), size(px(w), px(1.0))),
                rule_color,
            ));
        },
    )
    .w_full()
    .flex_1()
    .min_h(px(76.));

    let big_fs = (32.0 * font_scale).round();
    let big_lh = (35.0 * font_scale).round();
    let sub_fs = (12.0 * font_scale).round();

    let exact_left_h = 20.0
        + cats_present.len() as f32 * cat_h
        + cat_rows_count as f32 * (row_h + 2.0)
        + cats_present.len().saturating_sub(1) as f32 * 4.0;
    let panel_h = drawn
        .extras
        .and_then(|e| e.custom_height)
        .unwrap_or(exact_left_h)
        .max(exact_left_h)
        .max(176.0 * font_scale);

    let splitter = div()
        .w(px(5.))
        .h(px(panel_h))
        .flex()
        .items_center()
        .justify_center()
        .when(!locked && !pure, |d| {
            d.child(div().w(px(2.)).h(px(30.)).rounded_full().bg(rule_color))
        });

    let right_pane = div()
        .flex_1()
        .min_w_0()
        .h(px(panel_h))
        .pl(px(8.))
        .pr(px(14.))
        .py(px(10.))
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(big_fs))
                                .line_height(px(big_lh))
                                .font_weight(FontWeight::BOLD)
                                .text_color(value_color(featured.level))
                                .truncate()
                                .child(featured.big_value),
                        )
                        .child(
                            div()
                                .text_size(px(row_fs))
                                .text_color(ink_sub)
                                .flex_shrink_0()
                                .child(featured.y_max_label),
                        ),
                )
                .when(!featured.subtitle.is_empty(), |d| {
                    d.child(
                        div()
                            .mt(px(3.))
                            .text_size(px(sub_fs))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink_sub)
                            .truncate()
                            .child(featured.subtitle),
                    )
                }),
        )
        .child(
            div()
                .mt(px(10.))
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(chart_canvas)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px((11.0 * font_scale).round()))
                        .text_color(ink_sub)
                        .child(crate::frontend::theme::label("components.alcor.desk.window60s"))
                        .child("0"),
                ),
        );

    let mut root = div()
        .w(px(panel_w))
        .h(px(panel_h))
        .when(!pure, |d| d.rounded(px(8.)))
        .flex()
        .items_stretch()
        .child(left_pane);
    if show_chart {
        root = root.child(splitter).child(right_pane);
    }
    root
}
