//! Dedicated interactive GPUI Bento Layout Designer panel for the Desktop Monitor.
//! Only openable while Desktop Monitor is turned off; saves directly into `alcor.desktop_modules`.

use super::*;
use crate::settings::{
    DESK_GRID_COLS, DeskModule, DeskModuleKind, compact_desk_top_rows, desk_group_min_size,
    desk_template_modules, enforce_desk_group_min_sizes, find_free_desk_slot,
    resolve_desk_collisions, sanitize_desk_modules,
};
use gpui_kit::gpui::{MouseMoveEvent, MouseUpEvent, PathBuilder, deferred};
use std::sync::atomic::{AtomicBool, Ordering};

static DESIGNER_DIRTY: AtomicBool = AtomicBool::new(false);

/// Fast atomic check used by `main_wndproc` (`WM_CLOSE`) to decide whether closing
/// the main window should pause and ask the user about unsaved layout changes.
pub(crate) fn desk_designer_is_dirty() -> bool {
    DESIGNER_DIRTY.load(Ordering::Acquire)
}

const D_CELL_W: f32 = 62.;
const D_CELL_H: f32 = 52.;
const D_GAP: f32 = 8.;
const D_PAD: f32 = 12.;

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

#[derive(Clone, Debug)]
struct DesignerDrag {
    mod_id: String,
    mode: DesignerDragMode,
    start_pointer: Point<Pixels>,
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

#[derive(Clone, Debug)]
pub(in crate::frontend) struct DeskDesignerState {
    pub modules: Vec<DeskModule>,
    initial_modules: Vec<DeskModule>,
    pub active_template: Option<String>,
    pub palette_tab: DesignerPaletteTab,
    drag: Option<DesignerDrag>,
    next_id: usize,
    confirm_discard: bool,
    pending: Option<DesignerPending>,
}

impl DeskDesignerState {
    pub(in crate::frontend) fn from_modules(
        initial: &[DeskModule],
        count_for_cat: impl Fn(&str) -> usize,
    ) -> Self {
        let mut modules = if initial.is_empty() {
            desk_template_modules("classic")
        } else {
            initial.to_vec()
        };
        sanitize_desk_modules(&mut modules);
        enforce_desk_group_min_sizes(&mut modules, count_for_cat);
        let initial_modules = modules.clone();
        let next_id = modules.len() + 10;
        DESIGNER_DIRTY.store(false, Ordering::Release);
        Self {
            modules,
            initial_modules,
            active_template: None,
            palette_tab: DesignerPaletteTab::Curve,
            drag: None,
            next_id,
            confirm_discard: false,
            pending: None,
        }
    }

    pub(in crate::frontend) fn is_dirty(&self) -> bool {
        self.modules != self.initial_modules
    }

    fn sync_dirty(&self) {
        DESIGNER_DIRTY.store(self.is_dirty(), Ordering::Release);
    }
}

struct PaletteEntry {
    key: &'static str,
    cat: &'static str,
    title_key: &'static str,
    unit: &'static str,
    tip_key: &'static str,
    rtss_only: bool,
}

const PALETTE_METRICS: &[PaletteEntry] = &[
    PaletteEntry {
        key: "cpu",
        cat: "cpu",
        title_key: "components.alcor.designer.mCpu",
        unit: "%",
        tip_key: "components.alcor.metricTip.cpu",
        rtss_only: false,
    },
    PaletteEntry {
        key: "cpuTemperature",
        cat: "cpu",
        title_key: "components.alcor.designer.mCpuTemp",
        unit: "°C",
        tip_key: "components.alcor.metricTip.cpuTemperature",
        rtss_only: false,
    },
    PaletteEntry {
        key: "cpuClock",
        cat: "cpu",
        title_key: "components.alcor.designer.mCpuClock",
        unit: "GHz",
        tip_key: "components.alcor.metricTip.cpuClock",
        rtss_only: false,
    },
    PaletteEntry {
        key: "cpuPower",
        cat: "cpu",
        title_key: "components.alcor.designer.mCpuPower",
        unit: "W",
        tip_key: "components.alcor.metricTip.cpuPower",
        rtss_only: false,
    },
    PaletteEntry {
        key: "gpu",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpu",
        unit: "%",
        tip_key: "components.alcor.metricTip.gpu",
        rtss_only: false,
    },
    PaletteEntry {
        key: "gpuTemperature",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuTemp",
        unit: "°C",
        tip_key: "components.alcor.metricTip.gpuTemperature",
        rtss_only: false,
    },
    PaletteEntry {
        key: "gpuMemory",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuMem",
        unit: "%",
        tip_key: "components.alcor.metricTip.gpuMemory",
        rtss_only: false,
    },
    PaletteEntry {
        key: "gpuClock",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuClock",
        unit: "MHz",
        tip_key: "components.alcor.metricTip.gpuClock",
        rtss_only: false,
    },
    PaletteEntry {
        key: "gpuPower",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuPower",
        unit: "W",
        tip_key: "components.alcor.metricTip.gpuPower",
        rtss_only: false,
    },
    PaletteEntry {
        key: "gpuFan",
        cat: "gpu",
        title_key: "components.alcor.designer.mGpuFan",
        unit: "%",
        tip_key: "components.alcor.metricTip.gpuFan",
        rtss_only: false,
    },
    PaletteEntry {
        key: "memory",
        cat: "memory",
        title_key: "components.alcor.designer.mMem",
        unit: "%",
        tip_key: "components.alcor.metricTip.memory",
        rtss_only: false,
    },
    PaletteEntry {
        key: "memoryUsed",
        cat: "memory",
        title_key: "components.alcor.designer.mMemUsed",
        unit: "GB",
        tip_key: "components.alcor.metricTip.memoryUsed",
        rtss_only: false,
    },
    PaletteEntry {
        key: "disk",
        cat: "disk",
        title_key: "components.alcor.designer.mDisk",
        unit: "MB/s",
        tip_key: "components.alcor.metricTip.disk",
        rtss_only: false,
    },
    PaletteEntry {
        key: "diskActive",
        cat: "disk",
        title_key: "components.alcor.designer.mDiskActive",
        unit: "%",
        tip_key: "components.alcor.metricTip.diskActive",
        rtss_only: false,
    },
    PaletteEntry {
        key: "diskTemperature",
        cat: "disk",
        title_key: "components.alcor.designer.mDiskTemp",
        unit: "°C",
        tip_key: "components.alcor.metricTip.diskTemperature",
        rtss_only: false,
    },
    PaletteEntry {
        key: "network",
        cat: "network",
        title_key: "components.alcor.designer.mNet",
        unit: "I/O",
        tip_key: "components.alcor.metricTip.network",
        rtss_only: false,
    },
    PaletteEntry {
        key: "fps",
        cat: "fps",
        title_key: "components.alcor.designer.mFps",
        unit: "FPS",
        tip_key: "components.alcor.metricTip.fps",
        rtss_only: false,
    },
    PaletteEntry {
        key: "fps_low",
        cat: "fps",
        title_key: "components.alcor.designer.mFpsLow",
        unit: "FPS",
        tip_key: "components.alcor.metricTip.fps_low",
        rtss_only: false,
    },
    PaletteEntry {
        key: "fps_frametime",
        cat: "fps",
        title_key: "components.alcor.designer.mFrametime",
        unit: "ms",
        tip_key: "components.alcor.metricTip.fps_frametime",
        rtss_only: true,
    },
    PaletteEntry {
        key: "fps_low_01",
        cat: "fps",
        title_key: "components.alcor.designer.mFps01",
        unit: "FPS",
        tip_key: "components.alcor.metricTip.fps_low_01",
        rtss_only: true,
    },
    PaletteEntry {
        key: "fps_avg",
        cat: "fps",
        title_key: "components.alcor.designer.mFpsAvg",
        unit: "FPS",
        tip_key: "components.alcor.metricTip.fps_avg",
        rtss_only: true,
    },
    PaletteEntry {
        key: "battery",
        cat: "other",
        title_key: "components.alcor.designer.mBattery",
        unit: "%",
        tip_key: "components.alcor.metricTip.battery",
        rtss_only: false,
    },
];

const PALETTE_GROUPS: &[(&str, &str, &str)] = &[
    (
        "cpu",
        "components.metrics.group.cpu",
        "components.alcor.designer.grpCpuDesc",
    ),
    (
        "gpu",
        "components.metrics.group.gpu",
        "components.alcor.designer.grpGpuDesc",
    ),
    (
        "memory",
        "components.metrics.group.memory",
        "components.alcor.designer.grpMemDesc",
    ),
    (
        "disk",
        "components.metrics.group.disk",
        "components.alcor.designer.grpDiskDesc",
    ),
    (
        "network",
        "components.metrics.group.network",
        "components.alcor.designer.grpNetDesc",
    ),
    (
        "fps",
        "components.metrics.fpsGroup",
        "components.alcor.designer.grpFpsDesc",
    ),
    (
        "other",
        "components.metrics.group.other",
        "components.alcor.designer.grpSysDesc",
    ),
];

fn designer_cat_color(cat: &str) -> Hsla {
    match cat {
        "cpu" => hsla(199. / 360., 0.88, 0.54, 1.0),
        "gpu" => hsla(160. / 360., 0.72, 0.46, 1.0),
        "memory" => hsla(258. / 360., 0.80, 0.64, 1.0),
        "disk" => hsla(38. / 360., 0.92, 0.50, 1.0),
        "network" => hsla(215. / 360., 0.88, 0.58, 1.0),
        "fps" => hsla(350. / 360., 0.85, 0.58, 1.0),
        _ => hsla(175. / 360., 0.72, 0.44, 1.0),
    }
}

fn designer_metric_info(key: &str) -> (String, &'static str, &'static str) {
    if let Some(entry) = PALETTE_METRICS
        .iter()
        .find(|e| e.key.eq_ignore_ascii_case(key))
    {
        return (label(entry.title_key), entry.cat, entry.unit);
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
    } else {
        "cpu"
    };
    (key.to_string(), cat, "")
}

fn designer_kpi_sample(key: &str, unit: &str) -> String {
    match key {
        "cpu" => "28%".into(),
        "cpuTemperature" => "56 °C".into(),
        "cpuClock" => "4.8 GHz".into(),
        "cpuPower" => "48 W".into(),
        "gpu" => "64%".into(),
        "gpuTemperature" => "62 °C".into(),
        "gpuMemory" => "52%".into(),
        "gpuClock" => "2480 MHz".into(),
        "gpuPower" => "185 W".into(),
        "gpuFan" => "45%".into(),
        "memory" => "46%".into(),
        "memoryUsed" => "14.5 GB".into(),
        "disk" => "128 MB/s".into(),
        "diskActive" => "12%".into(),
        "diskTemperature" => "42 °C".into(),
        "network" => "24.6 MB/s".into(),
        "fps" => "144 FPS".into(),
        "fps_low" => "118 FPS".into(),
        "fps_frametime" => "6.9 ms".into(),
        "fps_low_01" => "96 FPS".into(),
        "fps_avg" => "138 FPS".into(),
        "battery" => "86%".into(),
        _ if !unit.is_empty() => format!("-- {unit}"),
        _ => "--".into(),
    }
}

impl Desktop {
    /// Collects the user's currently checked desktop-monitor readings per group
    /// category in configured order so the designer canvas & palette show real items.
    fn designer_group_items(&self, rtss_live: bool) -> std::collections::HashMap<&'static str, Vec<String>> {
        let mut map: std::collections::HashMap<&'static str, Vec<String>> =
            std::collections::HashMap::with_capacity(8);
        let chosen = &self.held.settings.desktop_monitor.metrics;
        let kinds = arranged(&self.held.settings.desktop_monitor.order);
        for kind in kinds {
            let mut items: Vec<String> = Vec::new();
            for metric in &kind.metrics {
                if chosen.iter().any(|r| r.metric == *metric) {
                    let opt = label(&format!("components.metric.{}.option", metric_key(*metric)));
                    if !items.contains(&opt) {
                        items.push(opt);
                    }
                }
            }
            map.insert(kind.key, items);
        }

        // FPS & RTSS metrics in configured order
        let a = &self.held.settings.alcor;
        const ALL_FPS: [&str; 6] = [
            "fps",
            "fps_low",
            "fps_frametime",
            "fps_low_01",
            "fps_avg",
            "fps_api",
        ];
        let mut fps_order: Vec<&str> = Vec::with_capacity(ALL_FPS.len());
        for k in &a.desktop_fps_order {
            if let Some(&known) = ALL_FPS.iter().find(|&&x| x == k.as_str())
                && !fps_order.contains(&known)
            {
                fps_order.push(known);
            }
        }
        for k in ALL_FPS {
            if !fps_order.contains(&k) {
                fps_order.push(k);
            }
        }
        let mut fps_items: Vec<String> = Vec::new();
        for k in fps_order {
            let enabled = match k {
                "fps" => a.gamebar_show_fps,
                "fps_low" => a.gamebar_show_low_fps,
                "fps_frametime" => rtss_live && a.rtss.show_frametime,
                "fps_low_01" => rtss_live && a.rtss.show_low_01_fps,
                "fps_avg" => rtss_live && a.rtss.show_avg_fps,
                "fps_api" => rtss_live && a.rtss.show_api,
                _ => false,
            };
            if enabled {
                let text = match k {
                    "fps_low" => "1% Low".into(),
                    "fps_frametime" => label("components.metrics.fpsFrametime"),
                    "fps_low_01" => "0.1% Low".into(),
                    "fps_avg" => label("components.metrics.fpsAvg"),
                    "fps_api" => label("components.metrics.fpsApi"),
                    _ => label("components.metrics.fpsLive"),
                };
                fps_items.push(text);
            }
        }
        map.insert("fps", fps_items);
        map
    }

    /// Counts actual rendered metric rows for a group category (Disk/Network count as 2 rows).
    fn designer_group_row_count(&self, cat: &str, rtss_live: bool) -> usize {
        if cat.eq_ignore_ascii_case("fps") {
            let a = &self.held.settings.alcor;
            let mut n = 0usize;
            if a.gamebar_show_fps {
                n += 1;
            }
            if a.gamebar_show_low_fps {
                n += 1;
            }
            if rtss_live {
                if a.rtss.show_frametime {
                    n += 1;
                }
                if a.rtss.show_low_01_fps {
                    n += 1;
                }
                if a.rtss.show_avg_fps {
                    n += 1;
                }
                if a.rtss.show_api {
                    n += 1;
                }
            }
            return n.max(1);
        }
        let mut n = 0usize;
        for r in &self.held.settings.desktop_monitor.metrics {
            let c = match r.metric {
                Metric::Cpu | Metric::CpuTemperature | Metric::CpuClock | Metric::CpuPower => "cpu",
                Metric::Gpu
                | Metric::GpuTemperature
                | Metric::GpuMemory
                | Metric::GpuClock
                | Metric::GpuPower
                | Metric::GpuFan => "gpu",
                Metric::Memory | Metric::MemoryUsed => "memory",
                Metric::Disk | Metric::DiskActive | Metric::DiskTemperature => "disk",
                Metric::Network => "network",
                Metric::Battery | Metric::Uptime => "other",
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

    fn designer_rtss_live(&self) -> bool {
        self.held.settings.alcor.rtss.enabled
            && crate::shell::alcor_rtss::status(&self.held.settings.alcor.rtss).is_connected()
    }

    /// Opens the dedicated Bento Layout Designer panel (only allowed while Desktop Monitor is off).
    pub(in crate::frontend) fn open_desk_designer(&mut self, cx: &mut Context<Self>) {
        if self.held.settings.desktop_monitor.enabled {
            return;
        }
        let rtss_live = self.designer_rtss_live();
        let initial = self.held.settings.alcor.desktop_modules.clone();
        let state = DeskDesignerState::from_modules(&initial, |cat| {
            self.designer_group_row_count(cat, rtss_live)
        });
        self.monitors.desk_designer = Some(state);
        cx.notify();
    }

    /// Unconditionally closes the Layout Designer and clears the dirty flag.
    pub(in crate::frontend) fn close_desk_designer(&mut self, cx: &mut Context<Self>) {
        self.monitors.desk_designer = None;
        DESIGNER_DIRTY.store(false, Ordering::Release);
        cx.notify();
    }

    /// Requests closing the Layout Designer: closes immediately if clean, or opens
    /// the save-changes confirmation prompt if there are unsaved edits.
    pub(in crate::frontend) fn request_close_desk_designer(&mut self, cx: &mut Context<Self>) {
        let Some(ds) = self.monitors.desk_designer.as_mut() else {
            return;
        };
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

    fn commit_desk_designer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rtss_live = self.designer_rtss_live();
        if let Some(mut ds) = self.monitors.desk_designer.take() {
            DESIGNER_DIRTY.store(false, Ordering::Release);
            let pending = ds.pending.take();
            sanitize_desk_modules(&mut ds.modules);
            enforce_desk_group_min_sizes(&mut ds.modules, |cat| {
                self.designer_group_row_count(cat, rtss_live)
            });
            let next_mods = ds.modules;
            self.send_alcor_update(|a| a.desktop_modules = next_mods, window, cx);
            self.finish_designer_pending(pending, window, cx);
        }
    }

    fn discard_desk_designer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut ds) = self.monitors.desk_designer.take() {
            DESIGNER_DIRTY.store(false, Ordering::Release);
            let pending = ds.pending.take();
            cx.notify();
            self.finish_designer_pending(pending, window, cx);
        }
    }

    /// Renders the full-window Bento Layout Designer overlay when open.
    pub(in crate::frontend) fn desk_designer_overlay(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.monitors.desk_designer.as_ref()?;
        let p = self.nav.palette;
        let dark_app = p.ink.l > 0.5;
        let step_x = D_CELL_W + D_GAP;
        let step_y = D_CELL_H + D_GAP;

        let max_row = state
            .modules
            .iter()
            .map(|m| m.y.saturating_add(m.h))
            .max()
            .unwrap_or(4)
            .max(5)
            + 1;
        let canvas_w = DESK_GRID_COLS as f32 * D_CELL_W + (DESK_GRID_COLS - 1) as f32 * D_GAP;
        let canvas_h = max_row as f32 * D_CELL_H + (max_row - 1) as f32 * D_GAP;

        let rtss_live = self.held.settings.alcor.rtss.enabled
            && crate::shell::alcor_rtss::status(&self.held.settings.alcor.rtss).is_connected();
        let group_items_map = self.designer_group_items(rtss_live);
        let empty_group_hint = label("components.alcor.designer.emptyGroup");

        // Subtle grid guide cells — skip cells covered by a stationary card so
        // no square/smaller-radius grid corners poke out behind rounded module cards.
        let mut grid_cells: Vec<AnyElement> =
            Vec::with_capacity((DESK_GRID_COLS as usize) * (max_row as usize));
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
        let dragging_id = state.drag.as_ref().map(|d| d.mod_id.as_str());
        for r in 0..max_row {
            for c in 0..DESK_GRID_COLS {
                let covered = state.modules.iter().any(|m| {
                    if dragging_id == Some(m.id.as_str()) {
                        return false;
                    }
                    c >= m.x && c < m.x.saturating_add(m.w) && r >= m.y && r < m.y.saturating_add(m.h)
                });
                if covered {
                    continue;
                }
                grid_cells.push(
                    div()
                        .absolute()
                        .left(px(c as f32 * step_x))
                        .top(px(r as f32 * step_y))
                        .w(px(D_CELL_W))
                        .h(px(D_CELL_H))
                        .rounded(px(10.))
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
            let gw = d.target_w as f32 * D_CELL_W + (d.target_w.saturating_sub(1)) as f32 * D_GAP;
            let gh = d.target_h as f32 * D_CELL_H + (d.target_h.saturating_sub(1)) as f32 * D_GAP;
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
            .map(|m| {
                let dragging_this = state.drag.as_ref().filter(|d| d.mod_id == m.id);
                let base_x = m.x as f32 * step_x;
                let base_y = m.y as f32 * step_y;
                let base_w = m.w as f32 * D_CELL_W + (m.w.saturating_sub(1)) as f32 * D_GAP;
                let base_h = m.h as f32 * D_CELL_H + (m.h.saturating_sub(1)) as f32 * D_GAP;
                let (mod_min_w, mod_min_h) = match &m.kind {
                    DeskModuleKind::Group { cat, cols } => {
                        desk_group_min_size(self.designer_group_row_count(cat, rtss_live), *cols)
                    }
                    DeskModuleKind::Curve { .. } => (2, 1),
                    DeskModuleKind::Kpi { .. } => (2, 1),
                };
                let (left, top, width, height) = if let Some(d) = dragging_this {
                    match d.mode {
                        DesignerDragMode::Move => (
                            (base_x + d.delta_x).clamp(0.0, canvas_w - base_w),
                            (base_y + d.delta_y).max(0.0),
                            base_w,
                            base_h,
                        ),
                        DesignerDragMode::Resize => {
                            let min_px_w = d.min_w as f32 * D_CELL_W
                                + (d.min_w.saturating_sub(1)) as f32 * D_GAP;
                            let min_px_h = d.min_h as f32 * D_CELL_H
                                + (d.min_h.saturating_sub(1)) as f32 * D_GAP;
                            (
                                base_x,
                                base_y,
                                (base_w + d.delta_x).clamp(min_px_w, canvas_w - base_x),
                                (base_h + d.delta_y)
                                    .clamp(min_px_h, D_CELL_H * 6.0 + D_GAP * 5.0),
                            )
                        }
                    }
                } else {
                    (base_x, base_y, base_w, base_h)
                };

                let (title, cat, group_cols) = match &m.kind {
                    DeskModuleKind::Group { cat, cols } => {
                        let t = match cat.as_str() {
                            "fps" => label("components.metrics.fpsGroup"),
                            other => label(&format!("components.metrics.group.{other}")),
                        };
                        (t, cat.as_str(), Some((*cols).clamp(1, 4)))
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
                let accent = designer_cat_color(cat);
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
                                        let pts =
                                            [0.28f32, 0.42, 0.36, 0.58, 0.52, 0.74, 0.64, 0.80, 0.68];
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
                        let (_, _, unit) = designer_metric_info(metric);
                        let sample = designer_kpi_sample(metric, unit);
                        div()
                            .flex_1()
                            .pr(px(14.))
                            .flex()
                            .items_center()
                            .text_size(theme::font(if mh >= 2 { 17. } else { 14. }))
                            .font_weight(FontWeight::BOLD)
                            .line_height(px(20.))
                            .text_color(accent)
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
                                    let row_cnt = this.designer_group_row_count(&cat_name, rtss_now);
                                    let max_cols = (row_cnt.clamp(1, 4)) as u8;
                                    let next_cols = if cur_cols >= max_cols {
                                        1
                                    } else {
                                        cur_cols + 1
                                    };
                                    let (req_w, req_h) = desk_group_min_size(row_cnt, next_cols);
                                    if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                        if let Some(item) =
                                            ds.modules.iter_mut().find(|item| item.id == id_cols)
                                        {
                                            if let DeskModuleKind::Group { cols, .. } =
                                                &mut item.kind
                                            {
                                                *cols = next_cols;
                                            }
                                            item.w = item.w.max(req_w).min(DESK_GRID_COLS);
                                            item.h = item.h.max(req_h).min(6);
                                            item.x =
                                                item.x.min(DESK_GRID_COLS.saturating_sub(item.w));
                                        }
                                        resolve_desk_collisions(
                                            &mut ds.modules,
                                            Some(&id_cols),
                                        );
                                        ds.active_template = None;
                                        ds.sync_dirty();
                                        cx.notify();
                                    }
                                }
                            }),
                        )
                        .into_any_element()
                });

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
                    } else {
                        accent.opacity(0.55)
                    })
                    .px(px(9.))
                    .py(px(7.))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                ds.drag = Some(DesignerDrag {
                                    mod_id: id_move.clone(),
                                    mode: DesignerDragMode::Move,
                                    start_pointer: ev.position,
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
                            .pr(px(20.))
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
                                            .bg(accent)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::font(12.))
                                            .line_height(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.ink)
                                            .truncate()
                                            .child(title),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .children(cols_pill)
                                    .child(
                                        div()
                                            .text_size(theme::font(10.5))
                                            .line_height(px(14.))
                                            .text_color(p.muted)
                                            .child(format!("{mw}×{mh}")),
                                    ),
                            ),
                    )
                    .child(preview_body)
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
                            .hover(|s| s.bg(hsla(354. / 360., 0.80, 0.54, 1.0)).text_color(hsla(0., 0., 1., 1.)))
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
                                        ds.modules.retain(|item| item.id != id_del);
                                        compact_desk_top_rows(&mut ds.modules);
                                        ds.active_template = None;
                                        ds.sync_dirty();
                                        cx.notify();
                                    }
                                }),
                            ),
                    )
                    // Subtle resize corner grip (bottom-right)
                    .child(
                        div()
                            .id(SharedString::from(format!("designer-rsz-{}", m.id)))
                            .absolute()
                            .bottom(px(2.))
                            .right(px(3.))
                            .size(px(15.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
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
                                        ds.drag = Some(DesignerDrag {
                                            mod_id: id_resize.clone(),
                                            mode: DesignerDragMode::Resize,
                                            start_pointer: ev.position,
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
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        // Template pills bar
        let templates = [
            ("classic", "components.alcor.designer.tplClassic"),
            ("bento_pro", "components.alcor.designer.tplBentoPro"),
            ("compact_bar", "components.alcor.designer.tplCompactBar"),
            ("top_bottom", "components.alcor.designer.tplTopBottom"),
        ];
        let tpl_btns: Vec<AnyElement> = templates
            .into_iter()
            .map(|(tpl_id, lbl_key)| {
                let active = state.active_template.as_deref() == Some(tpl_id);
                let tone = if active { Tone::Accent } else { Tone::Plain };
                self.btn_small(
                    SharedString::from(format!("designer-tpl-{tpl_id}")),
                    label(lbl_key),
                    None,
                    tone,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let rtss_now = this.designer_rtss_live();
                    let mut next = desk_template_modules(tpl_id);
                    enforce_desk_group_min_sizes(&mut next, |cat| {
                        this.designer_group_row_count(cat, rtss_now)
                    });
                    if let Some(ds) = this.monitors.desk_designer.as_mut() {
                        ds.modules = next;
                        ds.active_template = Some(tpl_id.to_string());
                        ds.drag = None;
                        ds.sync_dirty();
                        cx.notify();
                    }
                }))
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
                        cx.notify();
                    }
                }))
        };

        let palette_items: Vec<AnyElement> = match state.palette_tab {
            DesignerPaletteTab::Group => PALETTE_GROUPS
                .iter()
                .map(|&(cat, name_key, desc_key)| {
                    let accent = designer_cat_color(cat);
                    let configured_list = group_items_map
                        .get(cat)
                        .map(|items| {
                            if items.is_empty() {
                                empty_group_hint.clone()
                            } else {
                                tr!(
                                    "components.alcor.designer.configuredSummary",
                                    items = items.join(" · ")
                                )
                            }
                        })
                        .unwrap_or_else(|| label(desc_key));
                    Button::new(SharedString::from(format!("designer-add-grp-{cat}")))
                        .w_full()
                        .px(px(11.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.layer)
                        .hover(move |s| s.border_color(p.accent).bg(p.hover))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(5.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let rtss_now = this.designer_rtss_live();
                            let row_cnt = this.designer_group_row_count(cat, rtss_now);
                            let (min_w, min_h) = desk_group_min_size(row_cnt, 1);
                            let add_w = min_w.max(3).min(DESK_GRID_COLS);
                            let add_h = min_h.max(2).min(6);
                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                if ds.modules.len() >= 16 {
                                    return;
                                }
                                let (fx, fy) = find_free_desk_slot(&ds.modules, add_w, add_h);
                                ds.next_id += 1;
                                ds.modules.push(DeskModule {
                                    id: format!("m{}", ds.next_id),
                                    kind: DeskModuleKind::Group {
                                        cat: cat.to_string(),
                                        cols: 1,
                                    },
                                    x: fx,
                                    y: fy,
                                    w: add_w,
                                    h: add_h,
                                });
                                ds.active_template = None;
                                ds.sync_dirty();
                                cx.notify();
                            }
                        }))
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
                                        .child(div().size(px(8.)).rounded_full().bg(accent))
                                        .child(
                                            div()
                                                .text_size(theme::font(12.5))
                                                .line_height(px(18.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.ink)
                                                .child(label(name_key)),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(11.5))
                                        .line_height(px(16.))
                                        .text_color(p.accent)
                                        .child(label("components.alcor.designer.addAction")),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(theme::font(11.5))
                                .line_height(px(17.5))
                                .text_color(p.muted)
                                .child(configured_list),
                        )
                        .into_any_element()
                })
                .collect(),
            DesignerPaletteTab::Curve | DesignerPaletteTab::Kpi => {
                let is_curve = state.palette_tab == DesignerPaletteTab::Curve;
                PALETTE_METRICS
                    .iter()
                    .map(|entry| {
                        let accent = designer_cat_color(entry.cat);
                        let key_str = entry.key;
                        let needs_rtss = entry.rtss_only && !rtss_live;
                        Button::new(SharedString::from(format!(
                            "designer-add-{}-{}",
                            if is_curve { "curve" } else { "kpi" },
                            key_str
                        )))
                        .w_full()
                        .px(px(11.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.layer)
                        .hover(move |s| s.border_color(p.accent).bg(p.hover))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(5.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                if ds.modules.len() >= 16 {
                                    return;
                                }
                                let (w, h) = if is_curve { (3, 2) } else { (2, 2) };
                                let (fx, fy) = find_free_desk_slot(&ds.modules, w, h);
                                ds.next_id += 1;
                                let kind = if is_curve {
                                    DeskModuleKind::Curve {
                                        metric: key_str.to_string(),
                                    }
                                } else {
                                    DeskModuleKind::Kpi {
                                        metric: key_str.to_string(),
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
                                ds.active_template = None;
                                ds.sync_dirty();
                                cx.notify();
                            }
                        }))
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
                                                .bg(accent)
                                                .flex_shrink_0(),
                                        )
                                        .child(
                                            div()
                                                .text_size(theme::font(12.5))
                                                .line_height(px(18.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.ink)
                                                .truncate()
                                                .child(label(entry.title_key)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .flex_shrink_0()
                                        .when(needs_rtss, |d| {
                                            d.child(
                                                div()
                                                    .px(px(4.))
                                                    .py(px(1.))
                                                    .rounded(px(3.))
                                                    .bg(p.stroke)
                                                    .text_size(theme::font(10.5))
                                                    .line_height(px(14.))
                                                    .text_color(p.muted)
                                                    .child("RTSS"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_size(theme::font(11.5))
                                                .line_height(px(16.))
                                                .text_color(p.accent)
                                                .child(format!("{} · +", entry.unit)),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(theme::font(11.5))
                                .line_height(px(17.5))
                                .text_color(p.muted)
                                .child(label(entry.tip_key)),
                        )
                        .into_any_element()
                    })
                    .collect()
            }
        };

        let is_dragging = state.drag.is_some();

        let dialog = div()
            .id("desk-designer-dialog")
            .occlude()
            .w(px(944.))
            .max_w(relative(0.96))
            .h(px(660.))
            .max_h(relative(0.92))
            .rounded(px(14.))
            .border_1()
            .border_color(p.stroke_strong)
            .bg(widgets::solid(p.background))
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                let Some(ds) = this.monitors.desk_designer.as_mut() else {
                    return;
                };
                let Some(drag) = ds.drag.as_mut() else {
                    return;
                };
                let dx = f32::from(ev.position.x - drag.start_pointer.x);
                let dy = f32::from(ev.position.y - drag.start_pointer.y);
                drag.delta_x = dx;
                drag.delta_y = dy;
                match drag.mode {
                    DesignerDragMode::Move => {
                        let raw_x = drag.orig_x as f32 + dx / step_x;
                        let raw_y = drag.orig_y as f32 + dy / step_y;
                        drag.target_x =
                            raw_x.round().clamp(0.0, (DESK_GRID_COLS - drag.orig_w) as f32) as u8;
                        drag.target_y = raw_y.round().clamp(0.0, 20.0) as u8;
                    }
                    DesignerDragMode::Resize => {
                        let raw_w = drag.orig_w as f32 + dx / step_x;
                        let raw_h = drag.orig_h as f32 + dy / step_y;
                        let max_w = (DESK_GRID_COLS - drag.orig_x).max(drag.min_w) as f32;
                        drag.target_w = raw_w.round().clamp(drag.min_w as f32, max_w) as u8;
                        drag.target_h = raw_h.round().clamp(drag.min_h as f32, 6.0) as u8;
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    let Some(ds) = this.monitors.desk_designer.as_mut() else {
                        return;
                    };
                    if let Some(drag) = ds.drag.take() {
                        if let Some(m) = ds.modules.iter_mut().find(|m| m.id == drag.mod_id) {
                            m.x = drag.target_x;
                            m.y = drag.target_y;
                            m.w = drag.target_w;
                            m.h = drag.target_h;
                        }
                        resolve_desk_collisions(&mut ds.modules, Some(&drag.mod_id));
                        ds.active_template = None;
                        ds.sync_dirty();
                        cx.notify();
                    }
                }),
            )
            // Header — explicit top corner radius so child bg never pokes outside dialog corners
            .child(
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
                                    .text_size(theme::font(15.))
                                    .line_height(px(21.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.ink)
                                    .child(label("components.alcor.designer.title")),
                            )
                            .child(
                                div()
                                    .text_size(theme::font(12.))
                                    .line_height(px(18.))
                                    .text_color(p.muted)
                                    .child(label("components.alcor.designer.subtitle")),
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
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_close_desk_designer(cx);
                                })),
                            )
                            .child(
                                self.btn_small(
                                    "designer-save",
                                    label("components.alcor.designer.save"),
                                    None,
                                    Tone::Accent,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.commit_desk_designer(window, cx);
                                })),
                            ),
                    ),
            )
            // Template bar
            .child(
                div()
                    .px(px(16.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(p.stroke)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(theme::font(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.muted)
                                    .child(label("components.alcor.designer.templatesLabel")),
                            )
                            .children(tpl_btns),
                    )
                    .child(
                        self.btn_small(
                            "designer-reset",
                            label("components.alcor.desk.resetDefault"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let rtss_now = this.designer_rtss_live();
                            let mut next = desk_template_modules("classic");
                            enforce_desk_group_min_sizes(&mut next, |cat| {
                                this.designer_group_row_count(cat, rtss_now)
                            });
                            if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                ds.modules = next;
                                ds.active_template = Some("classic".into());
                                ds.drag = None;
                                ds.sync_dirty();
                                cx.notify();
                            }
                        })),
                    ),
            )
            // Split body: Left Bento Canvas + Right Add-Module Palette
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .id("designer-canvas-scroll")
                            .rounded_bl(px(13.))
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_scroll()
                            .p(px(16.))
                            .bg(if dark_app {
                                hsla(224. / 360., 0.28, 0.08, 1.0)
                            } else {
                                hsla(214. / 360., 0.25, 0.94, 1.0)
                            })
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(
                                div()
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
                            )
                            .child(
                                div()
                                    .mt(px(10.))
                                    .text_size(theme::font(11.5))
                                    .text_color(p.muted)
                                    .child(label("components.alcor.designer.canvasHint")),
                            ),
                    )
                    // Right add-module palette
                    .child(
                        div()
                            .rounded_br(px(13.))
                            .w(px(304.))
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
                                    .id("designer-palette-list")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .pr(px(4.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .children(palette_items),
                            ),
                    ),
            );

        let confirm_modal: Option<AnyElement> = state.confirm_discard.then(|| {
            div()
                .id("designer-confirm-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .rounded(px(14.))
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
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(ds) = this.monitors.desk_designer.as_mut() {
                                            ds.confirm_discard = false;
                                            ds.pending = None;
                                            cx.notify();
                                        }
                                    })),
                                )
                                .child(
                                    self.btn_small(
                                        "designer-unsaved-discard",
                                        label("components.alcor.designer.unsavedDiscard"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.discard_desk_designer(window, cx);
                                    })),
                                )
                                .child(
                                    self.btn_small(
                                        "designer-unsaved-save",
                                        label("components.alcor.designer.unsavedSave"),
                                        None,
                                        Tone::Accent,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.commit_desk_designer(window, cx);
                                    })),
                                ),
                        ),
                )
                .into_any_element()
        });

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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    // Clicking outside closes (or prompts if dirty) only if not mid-drag
                    if this
                        .monitors
                        .desk_designer
                        .as_ref()
                        .is_some_and(|ds| ds.drag.is_none())
                    {
                        this.request_close_desk_designer(cx);
                    }
                }),
            )
            .child(dialog.relative().children(confirm_modal));

        // Mount via `deferred` with high priority so Performance page charts can never paint over it.
        Some(deferred(scrim).with_priority(10).into_any_element())
    }
}
