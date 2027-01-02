//! The monitors outside the main window, fed by the desktop's samples: the
//! desktop monitor, a small window of live readings drawn here (its window
//! as the system sees it is `shell::desk`), and the taskbar monitor, whose
//! readings the shell draws on the taskbar (`shell::taskbar`). Each shows
//! the readings its settings name, in their order: a metric of the
//! default device, or of one GPU, disk or network adapter of several.
use super::pages::components::{TASKBAR_STYLES, TaskbarChoice};
use super::*;
use crate::settings::{
    DeskLayout, DeskStyle, DesktopMonitor, Metric, Reading, TaskbarStyle, ValueFormat,
};
use alcor_view_logic::units::ByteUnit;
use desk::{Curve, Drawn, XboxExtras};
pub(in crate::frontend) use desk::{
    Spots, Staging, custom_hsla, desk_group_key, desk_value_key, editor_ground as desk_ground,
};
use std::collections::BTreeSet;

mod desk;

pub(in crate::frontend) use alcor_view_logic::heat::{Heat, Level};
pub(in crate::frontend) use alcor_view_logic::monitor_projection::*;

static DESK_FPS_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static DESK_ETW_IDLE_PAUSED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);
static DESK_FPS_CTRL_IN_FLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Single lazily-spawned parked EcoQoS worker for non-elevated FPS pipe polling,
/// replacing 1 Hz `std::thread::spawn` churn while coalescing to the latest PID.
fn request_async_fps_poll(pid: u32) {
    use std::sync::{Condvar, Mutex, OnceLock};
    static WORKER: OnceLock<std::sync::Arc<(Mutex<Option<u32>>, Condvar)>> = OnceLock::new();
    let slot = WORKER.get_or_init(|| {
        let shared = std::sync::Arc::new((Mutex::new(None::<u32>), Condvar::new()));
        let worker_slot = shared.clone();
        let _ = std::thread::Builder::new()
            .name("alcor-fps-poll".into())
            .spawn(move || {
                alcor_core::qos::apply_background_eco_qos();
                loop {
                    let next_pid = {
                        let Ok(mut guard) = worker_slot.0.lock() else {
                            break;
                        };
                        while guard.is_none() {
                            guard = match worker_slot.1.wait(guard) {
                                Ok(g) => g,
                                Err(e) => e.into_inner(),
                            };
                        }
                        guard.take()
                    };
                    if let Some(p) = next_pid {
                        let polled = alcor_service::poll_fps_snapshot(Some(p));
                        crate::shell::alcor_telemetry::set_latest_fps(Some(polled));
                    }
                }
            });
        shared
    });
    if let Ok(mut guard) = slot.0.lock() {
        *guard = Some(pid);
        slot.1.notify_one();
    }
}
static DESK_FPS_RING: std::sync::Mutex<std::collections::VecDeque<f32>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
static DESK_LOW_FPS_RING: std::sync::Mutex<std::collections::VecDeque<f32>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
static DESK_FRAMETIME_RING: std::sync::Mutex<std::collections::VecDeque<f32>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
static DESK_LOW_01_FPS_RING: std::sync::Mutex<std::collections::VecDeque<f32>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
static DESK_AVG_FPS_RING: std::sync::Mutex<std::collections::VecDeque<f32>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
static DESK_STICKY_PID: std::sync::Mutex<Option<(u32, std::time::Instant)>> =
    std::sync::Mutex::new(None);
static DESK_LAST_RETRY: std::sync::Mutex<Option<(u32, std::time::Instant, u32)>> =
    std::sync::Mutex::new(None);
static DESK_IDLE_SINCE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Cached derived Desktop Monitor layout (`effective_modules` + `checked_reading_keys`)
/// so unchanged 1–2 Hz telemetry ticks skip re-running `enforce_desk_group_min_sizes`
/// and rebuilding the checked-keys `BTreeSet`.
struct DeskLayoutCache {
    raw_modules: Vec<crate::settings::DeskModule>,
    checked_metrics: Vec<Reading>,
    fps_flags_mask: u8,
    gpu_keys: Vec<String>,
    main_gpu_key: String,
    effective_modules: Vec<crate::settings::DeskModule>,
    checked_reading_keys: std::collections::BTreeSet<String>,
}
static DESK_LAYOUT_CACHE: std::sync::Mutex<Option<DeskLayoutCache>> = std::sync::Mutex::new(None);

/// Stops kernel ETW FPS tracing and clears cached FPS rings whenever Desktop Monitor
/// or its FPS readout is turned off, eliminating orphan background ETW overhead.
fn stop_desk_fps_capture() {
    let was_requested = DESK_FPS_REQUESTED.swap(false, std::sync::atomic::Ordering::AcqRel);
    let was_running = !DESK_ETW_IDLE_PAUSED.swap(true, std::sync::atomic::Ordering::AcqRel);
    if was_requested || was_running {
        std::thread::spawn(|| {
            alcor_core::qos::apply_background_eco_qos();
            let _ = alcor_service::request_fps_control(false, None);
        });
    }
    if let Ok(mut ring) = DESK_FPS_RING.lock() {
        ring.clear();
    }
    if let Ok(mut ring) = DESK_LOW_FPS_RING.lock() {
        ring.clear();
    }
    if let Ok(mut ring) = DESK_FRAMETIME_RING.lock() {
        ring.clear();
    }
    if let Ok(mut ring) = DESK_LOW_01_FPS_RING.lock() {
        ring.clear();
    }
    if let Ok(mut ring) = DESK_AVG_FPS_RING.lock() {
        ring.clear();
    }
    crate::shell::alcor_telemetry::set_latest_fps(None);
    crate::shell::alcor_telemetry::set_latest_rtss(None);
    if let Ok(mut s) = DESK_STICKY_PID.lock() {
        *s = None;
    }
    if let Ok(mut r) = DESK_LAST_RETRY.lock() {
        *r = None;
    }
    if let Ok(mut i) = DESK_IDLE_SINCE.lock() {
        *i = None;
    }
}

/// Returns the latest cached FPS / RTSS readings for the local shared-memory telemetry publisher
/// without triggering any extra ETW or RTSS polls.
pub(crate) fn latest_fps_for_telemetry() -> (
    Option<alcor_service::FpsSnapshot>,
    Option<crate::shell::alcor_rtss::RtssSample>,
) {
    crate::shell::alcor_telemetry::latest_fps_for_telemetry()
}

/// The colour of a metric's bar: its device's.
pub(in crate::frontend) fn metric_color(metric: Metric, p: Palette) -> Hsla {
    match metric {
        Metric::Cpu | Metric::CpuTemperature | Metric::CpuClock | Metric::CpuPower => p.cpu,
        Metric::Memory | Metric::MemoryUsed | Metric::MemoryTemperature => p.memory,
        Metric::Gpu
        | Metric::GpuTemperature
        | Metric::GpuHotspot
        | Metric::GpuMemoryTemperature
        | Metric::GpuMemory
        | Metric::GpuClock
        | Metric::GpuPower
        | Metric::GpuFan => p.gpu,
        Metric::Npu => p.npu,
        Metric::Disk | Metric::DiskActive | Metric::DiskTemperature => p.io,
        Metric::Network => p.network,
        Metric::Battery | Metric::BatteryPower | Metric::BatteryRemaining => p.battery,
        Metric::Frametime => hsla(350. / 360., 0.85, 0.58, 1.0),
        Metric::BoardFan | Metric::Uptime | Metric::Clock => p.muted,
    }
}

/// The desktop monitor's window, once made.
#[derive(Clone)]
pub(in crate::frontend) struct Open {
    window: AnyWindowHandle,
    view: Entity<DeskMonitor>,
}

/// What the taskbar monitor's panel shows (`tray::Kind::Monitor`).
#[derive(Clone, Default)]
pub(in crate::frontend) struct TaskbarPanel {
    /// The chosen style, as saved.
    pub style: String,
    /// The monitor's look in each style (`TASKBAR_STYLES`), where it could
    /// be drawn.
    pub previews: Vec<Option<Arc<RenderImage>>>,
    /// The taskbar's colour, under the previews.
    pub ground: Hsla,
    /// The display scale the previews were drawn at.
    pub scale: f32,
    pub kinds: Vec<super::pages::components::PanelKind>,
    /// The displays to choose from (key, name), the primary one first; none
    /// with one display and none chosen elsewhere.
    pub displays: Vec<(String, String)>,
    /// The display chosen, by its key; empty for the primary one.
    pub display: String,
    /// Which side of the taskbar the taskbar monitor sits on.
    pub place: crate::settings::TaskbarPlace,
}

impl PartialEq for TaskbarPanel {
    fn eq(&self, other: &Self) -> bool {
        self.style == other.style
            && self.ground == other.ground
            && self.scale == other.scale
            && self.kinds == other.kinds
            && self.displays == other.displays
            && self.display == other.display
            && self.place == other.place
            && self.previews.len() == other.previews.len()
            && self
                .previews
                .iter()
                .zip(&other.previews)
                .all(|(a, b)| match (a, b) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                })
    }
}

/// One of the two monitors: which of them readings are chosen or arranged
/// for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::frontend) enum Monitor {
    #[default]
    Desktop,
    Taskbar,
}

/// A change to the monitors' settings: one monitor's, or the limits that
/// colour their readings.
#[derive(Clone)]
pub(in crate::frontend) enum MonitorPatch {
    Desktop(crate::settings::DesktopMonitorPatch),
    Taskbar(crate::settings::TaskbarMonitorPatch),
    Thresholds(crate::settings::ThresholdsPatch),
}

impl MonitorPatch {
    /// Changes the settings held as the host will have changed them once the
    /// patch is saved.
    pub(in crate::frontend) fn apply_to_held(&self, settings: &mut crate::settings::Settings) {
        match self {
            Self::Desktop(patch) => patch.clone().apply(&mut settings.desktop_monitor),
            Self::Taskbar(patch) => {
                patch.clone().apply(&mut settings.taskbar_monitor);
                let monitor_place = settings.taskbar_monitor.place.unwrap_or_else(|| {
                    crate::shell::taskbar_usual_place(&settings.taskbar_monitor.display)
                });
                if alcor_app::settings::same_taskbar_display(
                    &settings.taskbar_monitor.display,
                    &settings.alcor.media.display,
                ) && settings.alcor.media.place == monitor_place
                {
                    settings.alcor.media.place =
                        alcor_app::settings::opposite_taskbar_place(monitor_place);
                }
            }
            Self::Thresholds(patch) => patch.clone().apply(&mut settings.thresholds),
        }
    }

    pub(in crate::frontend) fn into_command(self) -> crate::app_command::AppCommand {
        match self {
            Self::Desktop(patch) => crate::app_command::AppCommand::SetDesktopMonitor(patch),
            Self::Taskbar(patch) => crate::app_command::AppCommand::SetTaskbarMonitor(patch),
            Self::Thresholds(patch) => crate::app_command::AppCommand::SetThresholds(patch),
        }
    }
}

#[derive(Default)]
pub(in crate::frontend) struct QueuedMonitorChanges {
    pub(in crate::frontend) desktop: Option<crate::settings::DesktopMonitorPatch>,
    pub(in crate::frontend) taskbar: Option<crate::settings::TaskbarMonitorPatch>,
    pub(in crate::frontend) thresholds: Option<crate::settings::ThresholdsPatch>,
}

impl QueuedMonitorChanges {
    fn is_empty(&self) -> bool {
        self.desktop.is_none() && self.taskbar.is_none() && self.thresholds.is_none()
    }

    fn take_next(&mut self) -> Option<MonitorPatch> {
        self.desktop
            .take()
            .map(MonitorPatch::Desktop)
            .or_else(|| self.taskbar.take().map(MonitorPatch::Taskbar))
            .or_else(|| self.thresholds.take().map(MonitorPatch::Thresholds))
    }

    fn push(&mut self, patch: MonitorPatch) {
        match patch {
            MonitorPatch::Desktop(next) => match &mut self.desktop {
                Some(existing) => existing.merge(next),
                None => self.desktop = Some(next),
            },
            MonitorPatch::Taskbar(next) => match &mut self.taskbar {
                Some(existing) => existing.merge(next),
                None => self.taskbar = Some(next),
            },
            MonitorPatch::Thresholds(next) => match &mut self.thresholds {
                Some(existing) => existing.merge(next),
                None => self.thresholds = Some(next),
            },
        }
    }
}

/// What the components page shows of the taskbar monitor: its look in each
/// style and in each format on offer, and the taskbar's colour under them.
pub(in crate::frontend) struct PagePreviews {
    pub styles: Vec<Option<Arc<RenderImage>>>,
    pub formats: Vec<Option<Arc<RenderImage>>>,
    pub ground: Hsla,
}

/// A picture of the taskbar's monitor as it is, for one window, and what it
/// was drawn for.
#[derive(Default)]
pub(in crate::frontend) struct BarImage {
    drawn: u64,
    image: Option<Arc<RenderImage>>,
    /// Where its values and the gaps between its groups are, in pixels of
    /// the image (`TaskbarPreview`).
    pub values: Vec<(String, [i32; 4])>,
    pub seams: Vec<[i32; 4]>,
    /// What each value stands on: the taskbar, or its card.
    pub grounds: Vec<Hsla>,
}

impl BarImage {
    pub(in crate::frontend) fn part(&self, rect: Bounds<Pixels>, scale: f32) -> Div {
        let whole = self.image.clone().map(|image| {
            let pixels = image.size(0);
            img(image)
                .absolute()
                .left(-rect.left())
                .top(-rect.top())
                .w(px(pixels.width.0 as f32 / scale))
                .h(px(pixels.height.0 as f32 / scale))
        });
        div()
            .w(rect.size.width)
            .h(rect.size.height)
            .overflow_hidden()
            .children(whole)
    }

    pub(in crate::frontend) fn drop_from(&mut self, window: &mut Window) {
        if let Some(image) = std::mem::take(self).image {
            let _ = window.drop_image(image);
            window.invalidate_render_cache();
        }
    }
}

pub(in crate::frontend) struct DeskPicture {
    pub element: AnyElement,
    pub width: f32,
    pub spots: desk::Spots,
}

#[derive(Default)]
pub(in crate::frontend) struct Monitors {
    desk: Option<Open>,
    /// A sample came in: the desktop monitor opened as its saved settings
    /// say (`Desktop::refresh_monitors`). Only changes to them open or
    /// close it otherwise.
    sampled: bool,
    /// Changes to a monitor made while a settings change was on its way
    /// (readings chosen or arranged, its look): latest fields per monitor,
    /// sent once that change has come back.
    queued: QueuedMonitorChanges,
    /// The taskbar monitor's look in each style, for its panel and the
    /// components page, and what they were drawn for: the latest first, at
    /// most two (the panel's display and the main window's may differ in
    /// scale).
    previews: Vec<(u64, Vec<Option<Arc<RenderImage>>>)>,
    /// The previews the components page last showed in the main window.
    page_previews: Vec<Option<Arc<RenderImage>>>,
    /// The taskbar monitor on its card on the components page.
    page_bar: BarImage,
    /// The size the desktop's strip took there when it was last laid out.
    pub(in crate::frontend) page_strip: Rc<Cell<Option<(f32, f32)>>>,
    /// The main window handle where `page_previews` were uploaded.
    main_window: Option<AnyWindowHandle>,
    /// How long the readings have been past their limits, for those whose
    /// colour waits for a hold (`settle`): both monitors read it.
    heat: Heat,
    /// The taskbar's latest values, for a format that averages them.
    recent: Recent,
    /// The taskbar monitor's labels in each format on offer, for the
    /// components page, and what they were drawn for.
    format_previews: Option<(u64, Vec<Option<Arc<RenderImage>>>)>,
    /// The components page shows the choices of a format of one's own.
    pub(in crate::frontend) format_open: bool,
    /// Bytes per second per unit when the cached threshold inputs were filled.
    pub(in crate::frontend) threshold_rate_scale: Option<f64>,
    /// How wide the thresholds' table is under its card's title, logical
    /// pixels, as last laid out; 0 before (`Desktop::thresholds_compact`).
    pub(in crate::frontend) threshold_width: Rc<Cell<f32>>,
    /// The values the taskbar monitor was last given, for a test's checks.
    taskbar_values: Vec<Vec<String>>,
    /// The names the taskbar monitor was last given, for a test's checks:
    /// a label and a parameter's name per value, a list per reading.
    taskbar_labels: Vec<Vec<[String; 2]>>,
    /// The readings the taskbar monitor was last given, for the card of
    /// those it has no room for.
    taskbar_rows: Vec<TaskbarRow>,
    /// The reading the components page asks a name on the taskbar for.
    pub(in crate::frontend) naming: Option<Naming>,
    /// That reading on the taskbar under the name typed so far, and what it
    /// was drawn for.
    name_preview: Option<(u64, Option<Arc<RenderImage>>)>,
    /// The taskbar monitor with its text in the family the font dialog
    /// shows (`font_preview`), and what it was drawn for.
    font_preview: Option<(u64, Option<Arc<RenderImage>>)>,
    /// Dedicated modular Bento layout designer panel (only openable while Desktop Monitor is off).
    pub(in crate::frontend) desk_designer: Option<super::pages::components::DeskDesignerState>,
}

/// A reading the taskbar monitor shows, as the card of those it has no
/// room for lists it: its key (`Reading::text`), its name as the desktop
/// monitor's, its values as the taskbar writes them, and its metric, for
/// its device's colour.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct TaskbarRow {
    pub key: String,
    pub name: String,
    pub value: String,
    pub metric: Metric,
}

impl TaskbarRow {
    /// `gauge` as the taskbar shows it, its pair of rates the other way up
    /// where `swapped` names it.
    fn of(gauge: &Gauge, swapped: &BTreeSet<String>) -> Self {
        let key = gauge.reading.text();
        let mut parts = gauge.parts.iter().collect::<Vec<_>>();
        if swapped.contains(&key) {
            parts.reverse();
        }
        // A pair's rates each after its mark ("↓ 1.2 MB/s  ↑ 349 KB/s").
        let value = parts
            .into_iter()
            .map(|part| {
                if part.mark.is_empty() {
                    part.text.clone()
                } else {
                    format!("{} {}", part.mark, part.text)
                }
            })
            .collect::<Vec<_>>()
            .join("  ");
        Self {
            key: gauge.reading.text(),
            name: gauge.name.clone(),
            value,
            metric: gauge.reading.metric,
        }
    }
}

/// The taskbar's colour, light or dark, under the previews of the monitor.
pub(in crate::frontend) fn taskbar_ground(light: bool) -> Hsla {
    let [red, green, blue, _] = crate::shell::taskbar_color(light).to_le_bytes();
    Rgba {
        r: f32::from(red) / 255.,
        g: f32::from(green) / 255.,
        b: f32::from(blue) / 255.,
        a: 1.,
    }
    .into()
}

/// The monitor's format `format` for the previews: as the latest sample
/// alone.
fn preview_format(format: &ValueFormat) -> ValueFormat {
    ValueFormat {
        average: 1,
        ..*format
    }
}

/// `groups` as the taskbar monitor would draw them in `look`, their text in
/// `family` (`crate::shell::taskbar_preview`), as an image for the window.
fn taskbar_image(
    groups: &[crate::shell::TaskbarGroup],
    look: crate::shell::TaskbarLook,
    family: &str,
    light: bool,
    scale: f32,
) -> Option<Arc<RenderImage>> {
    taskbar_bar_image(groups, look, family, light, scale).and_then(|b| b.image)
}

fn taskbar_bar_image(
    groups: &[crate::shell::TaskbarGroup],
    look: crate::shell::TaskbarLook,
    family: &str,
    light: bool,
    scale: f32,
) -> Option<BarImage> {
    let drawn = crate::shell::taskbar_preview(groups, look, family, light, scale)?;
    let buffer = image::RgbaImage::from_raw(drawn.width, drawn.height, drawn.pixels)?;
    let under = |picture: &image::RgbaImage, [left, top, _, _]: &[i32; 4]| -> Hsla {
        let within = |at: &i32, size: u32| (*at + 1).clamp(0, size.saturating_sub(1) as i32) as u32;
        let at = (within(left, picture.width()), within(top, picture.height()));
        let image::Rgba([blue, green, red, _]) = *picture.get_pixel(at.0, at.1);
        Rgba {
            r: f32::from(red) / 255.,
            g: f32::from(green) / 255.,
            b: f32::from(blue) / 255.,
            a: 1.,
        }
        .into()
    };
    Some(BarImage {
        grounds: drawn
            .values
            .iter()
            .map(|(_, at)| under(&buffer, at))
            .collect(),
        image: Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))),
        values: drawn.values,
        seams: drawn.seams,
        ..Default::default()
    })
}

/// A reading being given a name of its own on the taskbar: which, as saved
/// (`Reading::text`), what it is called in full, and the control it was
/// asked from, which the box opens beside.
pub(in crate::frontend) struct Naming {
    pub key: String,
    pub title: String,
    pub anchor: String,
}

fn quantized_fraction(value: Option<f64>) -> Option<u16> {
    value.map(|v| (v.clamp(0., 1.) * 1024.).round() as u16)
}

/// Whether two gauge lists draw identically in `(layout, style)`.
/// Sub-pixel `f64` drift in `fraction` (or in styles that never draw bars)
/// must not schedule a full GPUI layout and paint pass every second.
fn gauges_visually_equal(a: &[Gauge], b: &[Gauge], layout: DeskLayout, style: DeskStyle) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let draws_bars = !matches!((layout, style), (DeskLayout::Panel, DeskStyle::Curves));
    let group_starts = if draws_bars && (layout == DeskLayout::Strip || style == DeskStyle::Gauges)
    {
        desk::groups(a)
    } else {
        Vec::new()
    };
    // What shows of a value: not a rate's raw figure, which changes with
    // every sample under the same text.
    let parts_alike = |left: &Gauge, right: &Gauge| {
        left.parts.len() == right.parts.len()
            && left
                .parts
                .iter()
                .zip(&right.parts)
                .enumerate()
                .all(|(at, (l, r))| {
                    l.mark == r.mark
                        && l.text == r.text
                        && l.widest == r.widest
                        && pair_level(left, at) == pair_level(right, at)
                })
    };
    for (index, (left, right)) in a.iter().zip(b).enumerate() {
        if left.reading != right.reading
            || left.name != right.name
            || !parts_alike(left, right)
            || left.bar != right.bar
            || left.level != right.level
            || left.trend.is_some() != right.trend.is_some()
        {
            return false;
        }
        if !draws_bars || !left.bar {
            continue;
        }
        let visible_bar = match (layout, style) {
            (DeskLayout::Strip, _) => group_starts.iter().any(|range| range.start == index),
            (DeskLayout::Panel, DeskStyle::Gauges) => {
                left.parts.len() != 2 && group_starts.iter().any(|range| range.start == index)
            }
            (DeskLayout::Panel, DeskStyle::List) => left.parts.len() == 1,
            (DeskLayout::Panel, DeskStyle::Curves | DeskStyle::Tiles | DeskStyle::Matrix) => false,
        };
        if visible_bar && quantized_fraction(left.fraction) != quantized_fraction(right.fraction) {
            return false;
        }
    }
    true
}

/// Whether two curve lists draw identically when `DeskStyle::Curves` is active.
fn curves_visually_equal(a: &[Curve], b: &[Curve], layout: DeskLayout, style: DeskStyle) -> bool {
    if !(layout == DeskLayout::Panel && style == DeskStyle::Curves) {
        return true;
    }
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).all(|(ca, cb)| {
        ca.len() == cb.len()
            && ca.iter().zip(cb).all(|(sa, sb)| {
                sa.len() == sb.len()
                    && sa.iter().zip(sb).all(|(va, vb)| {
                        let qa = (va.clamp(0., 1.) * 512.).round() as u16;
                        let qb = (vb.clamp(0., 1.) * 512.).round() as u16;
                        qa == qb
                    })
            })
    })
}

pub(in crate::frontend) struct DeskMonitor {
    gauges: Vec<Gauge>,
    /// The readings' recent values, by gauge, for the Xbox Game Bar 60s cyan graph.
    curves: Vec<Curve>,
    extras: XboxExtras,
    settings: DesktopMonitor,
    hwnd: crate::shell::WindowHandle,
    /// The content's size as last laid out, logical pixels.
    measured: Rc<Cell<(f32, f32)>>,
    /// The size and scale the window was last given; none until it first
    /// showed.
    placed: Option<(f32, f32, f32)>,
    /// When the window was last given back a size it had lost.
    refitted: Option<Instant>,
    /// True once `sync_desk_monitor` has begun closing this window so deferred
    /// `settle()` / `place()` callbacks never re-show a closing HWND.
    closing: bool,
    /// Last time the fallback topmost check ran on a 1 Hz gauge tick.
    last_topmost_reassert: Instant,
}

/// Whether the window no longer has the size it was given as `placed`, as a
/// change of the display's resolution or scale can leave it.
fn lost_size(
    window: crate::shell::WindowHandle,
    placed: Option<(f32, f32, f32)>,
    refitted: Option<Instant>,
) -> bool {
    placed.is_some_and(|(width, height, at)| {
        crate::shell::desk::lost_size(
            crate::shell::desk::client(window),
            crate::shell::desk::client_size(width, height, at),
            refitted.map(|last| last.elapsed()),
        )
    })
}

impl DeskMonitor {
    fn new(
        settings: DesktopMonitor,
        gauges: Vec<Gauge>,
        curves: Vec<Curve>,
        extras: XboxExtras,
        window: &mut Window,
    ) -> Self {
        let hwnd = crate::shell::desk::install(window);
        Self {
            gauges,
            curves,
            extras,
            settings,
            hwnd,
            measured: Rc::new(Cell::new((0., 0.))),
            placed: None,
            refitted: None,
            closing: false,
            last_topmost_reassert: Instant::now(),
        }
    }

    /// Parks the window off-screen while visible (`AWAY, AWAY`) so GPUI is
    /// guaranteed to render & measure one frame (GPUI skips `WM_PAINT` on
    /// `SW_HIDE` windows), after which `settle()` -> `place()` snaps it
    /// atomically onto the anchored corner with zero flash.
    fn park_for_relayout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        let backdrop_is_dark = match self.extras.bg_theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => Palette::current(cx).dark,
        };
        let scale = window.scale_factor();
        crate::shell::desk::show(
            self.hwnd,
            &self.settings,
            AWAY,
            AWAY,
            (desk::panel_width(self.settings.style) * scale).round() as i32,
            (120. * scale).round() as i32,
            Some((backdrop_is_dark, self.extras.pure_transparent)),
        );
        self.placed = None;
        self.measured.set((0., 0.));
        window.bounds_changed(cx);
        window.refresh();
        cx.notify();
    }

    fn set(
        &mut self,
        settings: DesktopMonitor,
        gauges: Vec<Gauge>,
        curves: Vec<Curve>,
        extras: XboxExtras,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let window_attrs = |s: &DesktopMonitor, e: &XboxExtras| {
            (
                (
                    s.locked,
                    s.opacity,
                    s.click_through,
                    s.topmost,
                    s.position,
                    s.anchor,
                ),
                (
                    e.bg_theme.clone(),
                    e.pure_transparent,
                    e.text_shadow,
                    e.fps_idle_mode,
                    e.minimal_mode,
                    e.minimal_form,
                    desk::desk_hidden_for_idle_fps(e),
                ),
            )
        };
        let mode_switched = (extras.minimal_mode, extras.minimal_form)
            != (self.extras.minimal_mode, self.extras.minimal_form);
        let restyled =
            window_attrs(&settings, &extras) != window_attrs(&self.settings, &self.extras);
        let look = |s: &DesktopMonitor| (s.layout, s.style, s.grouping);
        let relooked = look(&settings) != look(&self.settings);
        let drawn_changed = relooked
            || extras != self.extras
            || !gauges_visually_equal(&gauges, &self.gauges, settings.layout, settings.style)
            || !curves_visually_equal(&curves, &self.curves, settings.layout, settings.style);
        let was_hidden_fps = desk::desk_hidden_for_idle_fps(&self.extras);
        let now_hidden_fps = desk::desk_hidden_for_idle_fps(&extras);
        self.settings = settings;
        self.gauges = gauges;
        self.curves = curves;
        self.extras = extras;
        if self.closing {
            return;
        }
        if now_hidden_fps {
            crate::shell::desk::hide(self.hwnd);
            self.placed = None;
            return;
        }
        let currently_hidden = !crate::shell::desk::visible(self.hwnd);
        if mode_switched || was_hidden_fps || currently_hidden || self.placed.is_none() {
            // Never rely on `desk::hide` + `cx.notify()`: GPUI on Windows eats
            // `WM_PAINT` on hidden windows, which would deadlock `settle()`.
            // Park off-screen while visible so 1 frame renders & snaps cleanly.
            self.park_for_relayout(window, cx);
        } else {
            if drawn_changed {
                cx.notify();
            }
            if restyled && let Some((width, height, _)) = self.placed {
                self.place(width, height, window, cx);
            }
        }
    }

    fn set_gauges(
        &mut self,
        gauges: Vec<Gauge>,
        curves: Vec<Curve>,
        extras: XboxExtras,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing {
            return;
        }
        let was_hidden = desk::desk_hidden_for_idle_fps(&self.extras);
        let now_hidden = desk::desk_hidden_for_idle_fps(&extras);
        let changed = was_hidden != now_hidden
            || extras != self.extras
            || !gauges_visually_equal(
                &gauges,
                &self.gauges,
                self.settings.layout,
                self.settings.style,
            )
            || !curves_visually_equal(
                &curves,
                &self.curves,
                self.settings.layout,
                self.settings.style,
            );
        self.gauges = gauges;
        self.curves = curves;
        self.extras = extras;
        if now_hidden {
            crate::shell::desk::hide(self.hwnd);
            self.placed = None;
            return;
        }
        if was_hidden || !crate::shell::desk::visible(self.hwnd) || self.placed.is_none() {
            self.park_for_relayout(window, cx);
            return;
        }
        // `EVENT_SYSTEM_FOREGROUND` already reasserts topmost immediately on
        // focus switches; throttle the periodic fallback walk to every 4 s.
        if self.last_topmost_reassert.elapsed() >= Duration::from_secs(4) {
            self.last_topmost_reassert = Instant::now();
            crate::shell::desk::reassert_topmost(self.hwnd, true);
        }
        if changed {
            cx.notify();
        }
    }

    /// Gives the window `width` × `height` logical pixels and its settings:
    /// anchors cleanly to the user's nearest screen corner (top-left, top-right,
    /// bottom-left, or bottom-right) so switching between tall and wide presets
    /// never floats into mid-air or clips off-screen.
    fn place(&mut self, width: f32, height: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if desk::desk_hidden_for_idle_fps(&self.extras) {
            crate::shell::desk::hide(self.hwnd);
            self.placed = None;
            return;
        }
        let scale = window.scale_factor();
        let (wide, tall) = (
            (width * scale).round() as i32,
            (height * scale).round() as i32,
        );
        let current = self.placed.map(|(bw, bh, at)| {
            let (cx, cy) = crate::shell::desk::position(self.hwnd);
            (cx, cy, (bw * at).round() as i32, (bh * at).round() as i32)
        });
        let (x, y) = crate::shell::desk::place_anchored(
            self.settings.position,
            Some(self.settings.anchor),
            current,
            wide,
            tall,
            (MARGIN * scale).round() as i32,
        );
        let backdrop_is_dark = match self.extras.bg_theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => Palette::current(cx).dark,
        };
        crate::shell::desk::show(
            self.hwnd,
            &self.settings,
            x,
            y,
            wide,
            tall,
            Some((backdrop_is_dark, self.extras.pure_transparent)),
        );
        self.placed = Some((width, height, scale));
        crate::shell::set_desktop_monitor_shown(true);
        window.bounds_changed(cx);
        window.refresh();
    }

    /// The content was laid out: the window follows its size, its scale when
    /// it moved to another display, and gets back a size it lost.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        let (width, height) = self.measured.get();
        if width <= 0. || height <= 0. {
            return;
        }
        let scale = window.scale_factor();
        let changed = self.placed.is_none_or(|(placed_width, placed_height, at)| {
            state::measurement_changed(px(placed_width), px(width), scale)
                || state::measurement_changed(px(placed_height), px(height), scale)
                || (at - scale).abs() > 0.001
        });
        let lost = !changed && lost_size(self.hwnd, self.placed, self.refitted);
        if lost {
            self.refitted = Some(Instant::now());
        }
        if changed || lost {
            self.place(width, height, window, cx);
        }
    }

    /// How wide a panel may grow if bounded by work area, logical pixels.
    fn room(&self, scale: f32) -> f32 {
        let at = match self.placed {
            Some(_) => Some(crate::shell::desk::position(self.hwnd)),
            None => self.settings.position.map(|[x, y]| (x, y)),
        };
        (crate::shell::desk::work_width(at) as f32 / scale - 2. * MARGIN).max(200.)
    }
}

impl Render for DeskMonitor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let measured = self.measured.clone();
        let owner = cx.entity().downgrade();
        let (hwnd, placed, refitted) = (self.hwnd, self.placed, self.refitted);
        let settings = &self.settings;
        let max_room = self.room(window.scale_factor());
        let is_minimal_strip = self.extras.minimal_mode
            && self.extras.minimal_form == crate::settings::MinimalLayoutForm::Strip;
        let width = desk::panel_width_for(self.gauges.len(), Some(&self.extras)).min(max_room);
        let shown = Drawn {
            gauges: &self.gauges,
            curves: &self.curves,
            style: settings.style,
            grouping: settings.grouping,
            spots: None,
            extras: Some(&self.extras),
            on_select: None,
        };
        let content = desk::panel(&shown, Some(width), &p, window, cx);
        div()
            .id("desktop-monitor")
            .role(Role::Group)
            .aria_label(label("components.desktop.title"))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(desk::ground_with_extras(Some(&self.extras), &p))
            .text_color(p.ink)
            .text_size(theme::font(13.))
            .line_height(theme::line_height())
            .font_features(theme::tabular())
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .when(!is_minimal_strip, |d| d.w(px(width)))
                    .when(is_minimal_strip, |d| d.max_w(px(max_room)))
                    .child(content)
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                let scale = window.scale_factor();
                                let size =
                                    (f32::from(bounds.size.width), f32::from(bounds.size.height));
                                let moved = placed.is_none_or(|(width, height, at)| {
                                    state::measurement_changed(px(width), px(size.0), scale)
                                        || state::measurement_changed(px(height), px(size.1), scale)
                                        || (at - scale).abs() > 0.001
                                });
                                let before = measured.get();
                                let resized =
                                    state::measurement_changed(px(before.0), px(size.0), scale)
                                        || state::measurement_changed(
                                            px(before.1),
                                            px(size.1),
                                            scale,
                                        );
                                if resized || placed.is_none() {
                                    measured.set(size);
                                }
                                if resized || moved || lost_size(hwnd, placed, refitted) {
                                    let owner = owner.clone();
                                    window.defer(cx, move |window, cx| {
                                        let _ =
                                            owner.update(cx, |this, cx| this.settle(window, cx));
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
    }
}

fn drop_page_previews_from_window(
    previews: &mut Vec<Option<Arc<RenderImage>>>,
    window: &mut Window,
) {
    let old = std::mem::take(previews);
    previews.shrink_to_fit();
    let mut dropped = false;
    for image in old.into_iter().flatten() {
        let _ = window.drop_image(image);
        dropped = true;
    }
    if dropped {
        window.invalidate_render_cache();
    }
}

fn release_page_previews(
    previews: &mut Vec<Option<Arc<RenderImage>>>,
    main_window: Option<AnyWindowHandle>,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    if previews.is_empty() {
        return;
    }
    let Some(handle) = main_window else {
        previews.clear();
        previews.shrink_to_fit();
        return;
    };
    if let Some(window) = window.filter(|window| window.window_handle() == handle) {
        drop_page_previews_from_window(previews, window);
        return;
    }
    let _ = handle.update(cx, |_, window, _| {
        drop_page_previews_from_window(previews, window);
    });
}

impl Desktop {
    /// What the settings hold of a monitor's readings: those it shows, and
    /// the order they were arranged in.
    pub(in crate::frontend) fn monitor_readings(
        &self,
        monitor: Monitor,
    ) -> (&[Reading], &[Metric]) {
        let settings = &self.held.settings;
        match monitor {
            Monitor::Desktop => (
                &settings.desktop_monitor.metrics,
                &settings.desktop_monitor.order,
            ),
            Monitor::Taskbar => (
                &settings.taskbar_monitor.metrics,
                &settings.taskbar_monitor.order,
            ),
        }
    }

    pub(in crate::frontend) fn bits(&self) -> bool {
        self.prefs.get::<String>("netUnit", "bytes".into()) == "bits"
    }

    /// The gauges of `readings` in the latest sample, coloured by the limits
    /// and held as their holds say: what a monitor shows.
    fn monitor_gauges(&mut self, readings: &[Reading]) -> Vec<Gauge> {
        let mut shown = self.preview_gauges(readings);
        if self.held.settings.alcor.thresholds_enabled {
            settle(
                &mut self.monitors.heat,
                &mut shown,
                std::time::Instant::now(),
            );
        }
        shown
    }

    /// The gauges of `readings` coloured at once: what a preview shows.
    pub(in crate::frontend) fn preview_gauges(&self, readings: &[Reading]) -> Vec<Gauge> {
        let mut out = gauges(
            self.snapshot.as_deref(),
            readings,
            self.bits(),
            &self.held.settings.thresholds,
        );
        let show_sec = self.held.settings.alcor.desktop_clock_show_seconds;
        for gauge in &mut out {
            if gauge.reading.metric == Metric::Clock
                && let Some(part) = gauge.parts.first_mut()
            {
                part.text = alcor_core::monitors::local_clock_text(show_sec);
            }
        }
        if !self.held.settings.alcor.thresholds_enabled {
            for gauge in &mut out {
                gauge.level = Level::Normal;
                gauge.bounds = None;
            }
        }
        out
    }

    /// Releases cached taskbar preview bitmaps, DirectWrite preview state, and
    /// uploaded main-window preview atlas tiles when no longer shown.
    pub(in crate::frontend) fn release_monitor_caches(
        &mut self,
        keep_page_previews: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.monitors.previews.clear();
        self.monitors.previews.shrink_to_fit();
        self.monitors.format_previews = None;
        crate::shell::clear_preview_painter();
        if !keep_page_previews {
            self.monitors.name_preview = None;
            self.monitors.font_preview = None;
            release_page_previews(
                &mut self.monitors.page_previews,
                self.monitors.main_window,
                window,
                cx,
            );
        }
    }

    /// Computes the minimal hardware subsystem bitmask and background telemetry flags
    /// needed while the main window is hidden, based solely on active Desktop/Taskbar
    /// monitors and enabled background engines. Unneeded subsystems stay skipped to
    /// minimize power draw while keeping CPU/RAM-only Taskbar Monitors and enabled
    /// Fault/Stutter Trace or Telemetry SHM 100% live in the tray.
    fn sync_monitor_hardware_mask(&self) {
        use alcor_core::qos::{
            BG_DRAIN_ALERT, BG_FAULT_TRACE, BG_HW_ALERT, BG_STUTTER_TRACE, BG_TELEMETRY_SHM,
            HW_ALL, HW_BATTERIES, HW_CPU_COUNTERS, HW_DISKS, HW_GPUS, HW_KERNEL_SENSORS, HW_NICS,
            HW_NPUS,
        };
        let mut mask = 0u8;
        let desk = &self.held.settings.desktop_monitor;
        let tb = &self.held.settings.taskbar_monitor;
        let tb_active = tb.enabled && !tb.metrics.is_empty();
        {
            let mut add = |metric: Metric| match metric {
                Metric::Cpu
                | Metric::Memory
                | Metric::MemoryUsed
                | Metric::Uptime
                | Metric::Clock
                | Metric::Frametime => {}
                Metric::CpuTemperature | Metric::MemoryTemperature | Metric::BoardFan => {
                    mask |= HW_KERNEL_SENSORS
                }
                Metric::CpuClock | Metric::CpuPower => mask |= HW_CPU_COUNTERS | HW_KERNEL_SENSORS,
                Metric::Gpu | Metric::GpuMemory => mask |= HW_GPUS,
                Metric::Npu => mask |= HW_NPUS,
                Metric::GpuTemperature
                | Metric::GpuHotspot
                | Metric::GpuMemoryTemperature
                | Metric::GpuClock
                | Metric::GpuPower
                | Metric::GpuFan => mask |= HW_GPUS | HW_KERNEL_SENSORS,
                Metric::Disk | Metric::DiskActive | Metric::DiskTemperature => mask |= HW_DISKS,
                Metric::Network => mask |= HW_NICS,
                Metric::Battery | Metric::BatteryPower | Metric::BatteryRemaining => {
                    mask |= HW_BATTERIES
                }
            };
            let desk_active = desk.enabled
                || crate::shell::alcor_runtime::is_game_auto_open_desk_active()
                || crate::shell::alcor_runtime::is_hold_peek_active();
            if desk_active {
                for reading in self.desk_effective_readings(&desk.metrics) {
                    add(reading.metric);
                }
            }
            if tb_active {
                for reading in &tb.metrics {
                    add(reading.metric);
                }
            }
            if matches!(
                self.held.settings.tray_icon,
                crate::settings::TrayIcon::Load
                    | crate::settings::TrayIcon::Share
                    | crate::settings::TrayIcon::Number
                    | crate::settings::TrayIcon::Runner
            ) {
                add(self.held.settings.tray_metric.metric());
            }
        }
        alcor_core::qos::set_taskbar_monitor_active(tb_active);

        let alcor = &self.held.settings.alcor;
        let mut bg_flags = 0u8;
        if alcor.fault_trace.enabled {
            bg_flags |= BG_FAULT_TRACE;
            mask |= HW_CPU_COUNTERS | HW_KERNEL_SENSORS | HW_GPUS | HW_DISKS | HW_NICS;
        }
        if alcor.stutter_trace.enabled {
            bg_flags |= BG_STUTTER_TRACE;
        }
        if alcor.telemetry_shm_enabled {
            bg_flags |= BG_TELEMETRY_SHM;
            mask = HW_ALL;
        }
        if alcor.power.drain_alert_enabled {
            bg_flags |= BG_DRAIN_ALERT;
        }
        let hwa = &alcor.hardware_alert;
        if hwa.cpu_temp_enabled || hwa.gpu_temp_enabled || hwa.ram_enabled {
            bg_flags |= BG_HW_ALERT;
            if hwa.cpu_temp_enabled {
                mask |= HW_KERNEL_SENSORS;
            }
            if hwa.gpu_temp_enabled {
                mask |= HW_GPUS | HW_KERNEL_SENSORS;
            }
        }
        let prev_bg = alcor_core::qos::background_telemetry_flags();
        let prev_mask = alcor_core::qos::monitor_hardware_mask();
        alcor_core::qos::set_background_telemetry_flags(bg_flags);
        alcor_core::qos::set_monitor_hardware_mask(mask);
        if (prev_bg == 0 && bg_flags != 0) || (prev_mask == 0 && mask != 0) {
            self.host
                .app()
                .sampler
                .send(crate::sampler::Control::Refresh);
        }
    }

    /// Shows, rearranges or closes the monitors as the settings now say.
    pub(in crate::frontend) fn sync_monitors(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.sync_monitor_hardware_mask();
        self.sync_desk_monitor(cx);
        self.refresh_taskbar_monitor();
        if !self.held.settings.taskbar_monitor.enabled && self.nav.page != Page::Components {
            self.release_monitor_caches(false, window, cx);
        }
        // The taskbar monitor's panel follows its settings.
        self.refresh_tray(cx);
    }

    /// Shows, rearranges or closes the desktop monitor as the settings now
    /// say.
    pub(in crate::frontend) fn sync_desk_monitor(&mut self, cx: &mut Context<Self>) {
        let mut desktop = self.held.settings.desktop_monitor.clone();
        desktop.layout = DeskLayout::Panel;
        let alcor_pre = &self.held.settings.alcor;
        let designer_draft = self
            .monitors
            .desk_designer
            .as_ref()
            .filter(|ds| ds.is_dirty());
        let resolved_ov = if designer_draft.is_none() {
            crate::shell::alcor_runtime::runtime_desk_preset_override()
                .and_then(|id| alcor_pre.resolve_desk_preset_ref(&id))
        } else {
            None
        };
        let (is_minimal, std_ov, min_ov) = if let Some(ds) = designer_draft {
            (ds.minimal_mode, None, None)
        } else {
            match resolved_ov {
                Some(crate::settings::ResolvedDeskPreset::Standard(p)) => (false, Some(p), None),
                Some(crate::settings::ResolvedDeskPreset::Minimal(p)) => (true, None, Some(p)),
                None => (alcor_pre.desktop_minimal_mode, None, None),
            }
        };
        let eff_min_form = designer_draft
            .map(|ds| ds.minimal_form)
            .or_else(|| min_ov.map(|p| p.form))
            .unwrap_or(alcor_pre.desktop_minimal_form);
        let eff_min_modules = designer_draft
            .map(|ds| ds.modules.as_slice())
            .or_else(|| min_ov.map(|p| p.modules.as_slice()))
            .unwrap_or(alcor_pre.desktop_minimal_modules.as_slice());
        let eff_min_strip = designer_draft
            .map(|ds| ds.strip_groups.as_slice())
            .or_else(|| min_ov.map(|p| p.strip_groups.as_slice()))
            .unwrap_or(alcor_pre.desktop_minimal_strip_groups.as_slice());
        let eff_std_modules = designer_draft
            .map(|ds| ds.modules.as_slice())
            .or_else(|| std_ov.map(|p| p.modules.as_slice()))
            .unwrap_or(alcor_pre.desktop_modules.as_slice());
        if let Some(ds) = designer_draft {
            desktop.metrics = ds.draft_metrics.clone();
            desktop.order = ds.draft_order.clone();
        }
        if is_minimal {
            match eff_min_form {
                crate::settings::MinimalLayoutForm::Grid => {
                    desktop.position = alcor_pre.desktop_minimal_grid_position;
                    desktop.anchor = alcor_pre.desktop_minimal_grid_anchor.unwrap_or_default();
                }
                crate::settings::MinimalLayoutForm::Strip => {
                    desktop.position = alcor_pre.desktop_minimal_strip_position;
                    desktop.anchor = alcor_pre.desktop_minimal_strip_anchor.unwrap_or_default();
                }
            }
        }
        let game_on_pre = alcor_pre.game_features_enabled;
        let show_fps_pre = designer_draft
            .map(|ds| ds.draft_show_fps)
            .unwrap_or(alcor_pre.gamebar_show_fps);
        let show_low_fps_pre = designer_draft
            .map(|ds| ds.draft_show_low_fps)
            .unwrap_or(alcor_pre.gamebar_show_low_fps);
        let rtss_ft_pre = designer_draft
            .map(|ds| ds.draft_rtss_frametime)
            .unwrap_or(alcor_pre.rtss.show_frametime);
        let rtss_01_pre = designer_draft
            .map(|ds| ds.draft_rtss_low_01)
            .unwrap_or(alcor_pre.rtss.show_low_01_fps);
        let rtss_avg_pre = designer_draft
            .map(|ds| ds.draft_rtss_avg)
            .unwrap_or(alcor_pre.rtss.show_avg_fps);
        let rtss_api_pre = designer_draft
            .map(|ds| ds.draft_rtss_api)
            .unwrap_or(alcor_pre.rtss.show_api);
        let rtss_wants = game_on_pre
            && alcor_pre.rtss.enabled
            && (rtss_ft_pre || rtss_01_pre || rtss_avg_pre || rtss_api_pre);
        let has_content = if is_minimal {
            match eff_min_form {
                crate::settings::MinimalLayoutForm::Grid => {
                    !eff_min_modules.is_empty()
                        || !desktop.metrics.is_empty()
                        || (game_on_pre && show_fps_pre)
                }
                crate::settings::MinimalLayoutForm::Strip => !eff_min_strip.is_empty(),
            }
        } else {
            !desktop.metrics.is_empty()
                || !eff_std_modules.is_empty()
                || (game_on_pre && (show_fps_pre || show_low_fps_pre))
                || rtss_wants
        };
        let hold_peek = crate::shell::alcor_runtime::is_hold_peek_active();
        let game_auto_open = crate::shell::alcor_runtime::is_game_auto_open_desk_active();
        let wanted = (desktop.enabled || hold_peek || game_auto_open) && has_content;
        let was_active = alcor_core::qos::is_gamebar_active();
        alcor_core::qos::set_gamebar_active(wanted);
        if !was_active && wanted {
            // Wake the background sampler immediately even for CPU/RAM/FPS-only presets
            // whose hardware bitmask is 0 so an auto-opened or peeked HUD never stalls
            // waiting on the 600 s tray idle timer.
            self.host
                .app()
                .sampler
                .send(crate::sampler::Control::Refresh);
        }
        if !wanted {
            if let Some(Open { window, view }) = self.monitors.desk.take() {
                stop_desk_fps_capture();
                crate::shell::set_desktop_monitor_shown(false);
                desk::clear_width_cache();
                let hwnd = view.update(cx, |v, _| {
                    v.closing = true;
                    v.hwnd
                });
                // Hide synchronously and detach DESK_HWND immediately so a
                // failed/deferred `remove_window` can never strand a topmost
                // zombie HWND on screen.
                crate::shell::desk::hide(hwnd);
                crate::shell::desk::clear_hwnd_if(hwnd);
                if window
                    .update(cx, |_, window, _| window.remove_window())
                    .is_err()
                {
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, window, _| window.remove_window());
                    });
                }
                cx.spawn(async move |_, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    crate::memory_pressure::decommit_unused_heaps();
                })
                .detach();
            } else {
                stop_desk_fps_capture();
            }
            return;
        }
        let alcor_cfg = &self.held.settings.alcor;
        let modules_need_fps = if is_minimal {
            match eff_min_form {
                crate::settings::MinimalLayoutForm::Grid => {
                    eff_min_modules.iter().any(desk::is_fps_only_module)
                }
                crate::settings::MinimalLayoutForm::Strip => eff_min_strip
                    .iter()
                    .any(|g| g.cat.eq_ignore_ascii_case("fps") && !g.metrics.is_empty()),
            }
        } else {
            eff_std_modules.iter().any(desk::is_fps_only_module)
        };
        let want_fps = wanted
            && alcor_cfg.game_features_enabled
            && (modules_need_fps || show_fps_pre || show_low_fps_pre || rtss_wants);
        let rtss_enabled = alcor_cfg.rtss.enabled;
        let need_curves = !(is_minimal
            && eff_min_form == crate::settings::MinimalLayoutForm::Strip)
            && (if is_minimal {
                eff_min_modules
            } else {
                eff_std_modules
            })
            .iter()
            .any(|m| matches!(m.kind, crate::settings::DeskModuleKind::Curve { .. }));
        let effective_readings = self.desk_effective_readings(&desktop.metrics);
        let gauges = self.monitor_gauges(&effective_readings);
        let (curves, y_max_labels) = if need_curves {
            self.desk_curves_and_peaks(&gauges)
        } else {
            (Vec::new(), Vec::new())
        };
        let mut extras = self.build_xbox_extras(false);
        extras.y_max_labels = y_max_labels;
        desktop.opacity = extras.opacity;
        let mut reopened = false;
        if let Some(Open { window, view }) = self.monitors.desk.clone() {
            if !want_fps {
                stop_desk_fps_capture();
            }
            let alive = window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.set(
                            desktop.clone(),
                            gauges.clone(),
                            curves.clone(),
                            extras.clone(),
                            window,
                            cx,
                        )
                    })
                })
                .is_ok();
            if alive {
                reopened = true;
            } else {
                // Stale/externally-closed handle: drop it and reopen cleanly below.
                self.monitors.desk = None;
            }
        }
        if !reopened {
            let dc_fps_asleep = alcor_core::qos::dc_sleep_fps_monitor_active();
            let rtss_live = rtss_enabled && crate::shell::alcor_rtss::is_connected_fast();
            if want_fps && !dc_fps_asleep && !rtss_live {
                let fg_pid = alcor_service::resolve_foreground_game_pid();
                if fg_pid != 0 {
                    DESK_FPS_REQUESTED.store(true, std::sync::atomic::Ordering::Release);
                    DESK_ETW_IDLE_PAUSED.store(false, std::sync::atomic::Ordering::Release);
                    std::thread::spawn(move || {
                        alcor_core::qos::apply_background_eco_qos();
                        let _ = alcor_service::request_fps_control(true, Some(fg_pid));
                    });
                }
            }
            self.open_desk_monitor(desktop, gauges, curves, extras, cx);
        }
    }

    fn desk_effective_readings(&self, checked: &[Reading]) -> Vec<Reading> {
        let mut out: Vec<Reading> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let alcor = &self.held.settings.alcor;
        let gpu_devs = devices(self.snapshot.as_deref(), "gpu");
        let main_gpu = main_gpu_key(self.snapshot.as_deref(), &gpu_devs);
        let push_reading =
            |out: &mut Vec<Reading>, seen: &mut BTreeSet<String>, reading: Reading| {
                let key = reading.text();
                if seen.insert(key) {
                    out.push(reading);
                }
            };
        let add_metric_key = |raw: &str, out: &mut Vec<Reading>, seen: &mut BTreeSet<String>| {
            if raw.to_ascii_lowercase().starts_with("fps") {
                return;
            }
            let stripped = raw
                .strip_suffix(":read")
                .or_else(|| raw.strip_suffix(":write"))
                .or_else(|| raw.strip_suffix(":rx"))
                .or_else(|| raw.strip_suffix(":tx"))
                .unwrap_or(raw);
            let parsed = if let Some((base, idx_str)) = stripped.split_once(':')
                && let Ok(gpu_idx) = idx_str.parse::<usize>()
                && let Some(base_reading) = Reading::parse(base)
                && device_kind(base_reading.metric) == Some("gpu")
            {
                let dev_key = gpu_devs.get(gpu_idx).map(|d| d.key.clone());
                let is_main = dev_key.is_some() && dev_key == main_gpu;
                Some(Reading {
                    metric: base_reading.metric,
                    device: if is_main { None } else { dev_key },
                    rate: None,
                })
            } else {
                Reading::parse(stripped)
            };
            if let Some(reading) = parsed {
                push_reading(out, seen, reading);
            }
        };
        let designer_draft = self
            .monitors
            .desk_designer
            .as_ref()
            .filter(|ds| ds.is_dirty());
        let resolved_ov = if designer_draft.is_none() {
            crate::shell::alcor_runtime::runtime_desk_preset_override()
                .and_then(|id| alcor.resolve_desk_preset_ref(&id))
        } else {
            None
        };
        let (eff_minimal, std_ov, min_ov) = if let Some(ds) = designer_draft {
            (ds.minimal_mode, None, None)
        } else {
            match resolved_ov {
                Some(crate::settings::ResolvedDeskPreset::Standard(p)) => (false, Some(p), None),
                Some(crate::settings::ResolvedDeskPreset::Minimal(p)) => (true, None, Some(p)),
                None => (alcor.desktop_minimal_mode, None, None),
            }
        };
        let eff_min_form = designer_draft
            .map(|ds| ds.minimal_form)
            .or_else(|| min_ov.map(|p| p.form))
            .unwrap_or(alcor.desktop_minimal_form);
        // Strip mode renders strictly `eff_strip` — never pull unreferenced legacy `checked`
        // metrics, so removed GPUs/disks/kernel sensors stop polling and can enter D3Cold sleep.
        if eff_minimal && eff_min_form == crate::settings::MinimalLayoutForm::Strip {
            let eff_strip = designer_draft
                .map(|ds| ds.strip_groups.as_slice())
                .or_else(|| min_ov.map(|p| p.strip_groups.as_slice()))
                .unwrap_or(alcor.desktop_minimal_strip_groups.as_slice());
            for grp in eff_strip {
                let gpu_idx = grp
                    .cat
                    .strip_prefix("gpu:")
                    .and_then(|s| s.parse::<usize>().ok());
                for m in &grp.metrics {
                    if let Some(gi) = gpu_idx
                        && !m.contains(':')
                    {
                        add_metric_key(&format!("{m}:{gi}"), &mut out, &mut seen);
                    } else {
                        add_metric_key(m, &mut out, &mut seen);
                    }
                }
            }
            return out;
        }
        let mods = if let Some(ds) = designer_draft {
            ds.modules.as_slice()
        } else if eff_minimal {
            min_ov
                .map(|p| p.modules.as_slice())
                .unwrap_or(alcor.desktop_minimal_modules.as_slice())
        } else {
            std_ov
                .map(|p| p.modules.as_slice())
                .unwrap_or(alcor.desktop_modules.as_slice())
        };
        if mods.is_empty() {
            for r in checked {
                push_reading(&mut out, &mut seen, r.clone());
            }
            return out;
        }
        // Only include `checked` readings belonging to Group categories actually present in `mods`.
        let group_cats: Vec<String> = mods
            .iter()
            .filter_map(|m| match &m.kind {
                crate::settings::DeskModuleKind::Group { cat, .. } => {
                    Some(cat.to_ascii_lowercase())
                }
                _ => None,
            })
            .collect();
        if !group_cats.is_empty() {
            let gpu_index_of = |dev: Option<&str>| -> Option<usize> {
                match dev {
                    None => gpu_devs
                        .iter()
                        .position(|d| Some(d.key.as_str()) == main_gpu.as_deref())
                        .or(Some(0)),
                    Some(k) => gpu_devs.iter().position(|d| d.key == k),
                }
            };
            for r in checked {
                let matches_group = match r.metric {
                    Metric::Cpu | Metric::CpuTemperature | Metric::CpuClock | Metric::CpuPower => {
                        group_cats.iter().any(|c| c == "cpu")
                    }
                    Metric::Memory | Metric::MemoryUsed | Metric::MemoryTemperature => {
                        group_cats.iter().any(|c| c == "memory")
                    }
                    Metric::Gpu
                    | Metric::GpuTemperature
                    | Metric::GpuHotspot
                    | Metric::GpuMemoryTemperature
                    | Metric::GpuMemory
                    | Metric::GpuClock
                    | Metric::GpuPower
                    | Metric::GpuFan => {
                        let gi = gpu_index_of(r.device.as_deref());
                        group_cats
                            .iter()
                            .any(|c| c == "gpu" || gi.is_some_and(|i| c == &format!("gpu:{i}")))
                    }
                    Metric::Npu => group_cats.iter().any(|c| c == "npu"),
                    Metric::Disk | Metric::DiskActive | Metric::DiskTemperature => {
                        group_cats.iter().any(|c| c == "disk")
                    }
                    Metric::Network => group_cats.iter().any(|c| c == "network"),
                    Metric::BoardFan => group_cats
                        .iter()
                        .any(|c| c == "board" || c == "motherboard"),
                    Metric::Battery | Metric::BatteryPower | Metric::BatteryRemaining => {
                        group_cats.iter().any(|c| c == "battery")
                    }
                    Metric::Clock => group_cats.iter().any(|c| c == "time" || c == "other"),
                    Metric::Uptime => group_cats.iter().any(|c| c == "other" || c == "system"),
                    Metric::Frametime => false,
                };
                if matches_group {
                    push_reading(&mut out, &mut seen, r.clone());
                }
            }
        }
        for module in mods {
            let raw = match &module.kind {
                crate::settings::DeskModuleKind::Curve { metric }
                | crate::settings::DeskModuleKind::Kpi { metric } => metric.as_str(),
                crate::settings::DeskModuleKind::Group { .. } => continue,
            };
            add_metric_key(raw, &mut out, &mut seen);
        }
        out
    }

    /// Single-pass extraction of 60-sample curves AND real dynamic peak/ceiling labels
    /// (cuts `Timeline` scans and allocations in half; unbounded metrics display real 60s
    /// peak values when active and stay blank when idle instead of showing fake limits).
    fn desk_curves_and_peaks(&self, gauges: &[Gauge]) -> (Vec<Curve>, Vec<String>) {
        let bits = self.bits();
        let unit = ByteUnit::current();
        let fmt_rate = |bps: f64| -> String {
            let v = bps.max(0.0);
            if bits {
                let bits_s = v * 8.0;
                if bits_s >= 1_000_000_000.0 {
                    format!("{:.1} Gbps", bits_s / 1_000_000_000.0)
                } else if bits_s >= 1_000_000.0 {
                    format!("{:.1} Mbps", bits_s / 1_000_000.0)
                } else if bits_s >= 1_000.0 {
                    format!("{:.0} Kbps", bits_s / 1_000.0)
                } else {
                    format!("{:.0} bps", bits_s)
                }
            } else {
                let step = if matches!(unit, ByteUnit::Si) {
                    1000.0
                } else {
                    1024.0
                };
                if v >= step * step * step {
                    format!("{:.1} GB/s", v / (step * step * step))
                } else if v >= step * step {
                    format!("{:.1} MB/s", v / (step * step))
                } else if v >= step {
                    format!("{:.0} KB/s", v / step)
                } else {
                    format!("{:.0} B/s", v)
                }
            }
        };
        let mut curves = Vec::with_capacity(gauges.len());
        let mut labels = Vec::with_capacity(gauges.len());
        for g in gauges {
            let (curve, raw_peak) = if let Some(pair) = &g.pair {
                let a = combined(&self.charts.timeline, &pair[0], CURVE_SAMPLES);
                let b = combined(&self.charts.timeline, &pair[1], CURVE_SAMPLES);
                let peak = a
                    .iter()
                    .chain(&b)
                    .flatten()
                    .copied()
                    .reduce(f64::max)
                    .filter(|v| *v > 0.0);
                let both: Vec<Option<f64>> = a.iter().chain(&b).copied().collect();
                let c = match span(&both, pair[0].scale) {
                    Some(sp) => vec![scaled(&a, sp), scaled(&b, sp)],
                    None => Vec::new(),
                };
                (c, peak)
            } else if let Some(trend) = &g.trend {
                let vals = combined(&self.charts.timeline, trend, CURVE_SAMPLES);
                let peak = vals.iter().flatten().copied().reduce(f64::max);
                let c = match span(&vals, trend.scale) {
                    Some(sp) => vec![scaled(&vals, sp)],
                    None => Vec::new(),
                };
                (c, peak)
            } else {
                (Vec::new(), None)
            };

            let lbl = match g.reading.metric {
                // Physically bounded 0-100% metrics
                Metric::Cpu
                | Metric::Gpu
                | Metric::Npu
                | Metric::Memory
                | Metric::GpuMemory
                | Metric::GpuFan
                | Metric::DiskActive
                | Metric::Battery => "100%".into(),
                Metric::MemoryUsed => self
                    .snapshot
                    .as_deref()
                    .map(|snap| {
                        let gb = snap.system.mem_total as f64 / (1024.0 * 1024.0 * 1024.0);
                        format!("{gb:.0} GB")
                    })
                    .unwrap_or_default(),
                // Dynamic unbounded metrics: display real 60s peak when active, blank when idle
                Metric::CpuTemperature
                | Metric::MemoryTemperature
                | Metric::GpuTemperature
                | Metric::GpuHotspot
                | Metric::GpuMemoryTemperature
                | Metric::DiskTemperature => raw_peak
                    .filter(|v| *v > 0.5)
                    .map(|v| {
                        alcor_core::tr!("components.alcor.desk.peakVal", val = format!("{v:.0} °C"))
                    })
                    .unwrap_or_default(),
                Metric::BoardFan => raw_peak
                    .filter(|v| *v > 10.0)
                    .map(|rpm| {
                        alcor_core::tr!(
                            "components.alcor.desk.peakVal",
                            val = format!("{rpm:.0} RPM")
                        )
                    })
                    .unwrap_or_default(),
                Metric::CpuClock => raw_peak
                    .filter(|v| *v > 10.0)
                    .map(|mhz| {
                        alcor_core::tr!(
                            "components.alcor.desk.peakVal",
                            val = format!("{:.2} GHz", mhz / 1000.0)
                        )
                    })
                    .unwrap_or_default(),
                Metric::GpuClock => raw_peak
                    .filter(|v| *v > 10.0)
                    .map(|mhz| {
                        alcor_core::tr!(
                            "components.alcor.desk.peakVal",
                            val = format!("{mhz:.0} MHz")
                        )
                    })
                    .unwrap_or_default(),
                Metric::CpuPower | Metric::GpuPower => raw_peak
                    .filter(|v| *v > 0.5)
                    .map(|w| {
                        alcor_core::tr!("components.alcor.desk.peakVal", val = format!("{w:.0} W"))
                    })
                    .unwrap_or_default(),
                Metric::BatteryPower => raw_peak
                    .filter(|mw| *mw > 50.0)
                    .map(|mw| {
                        alcor_core::tr!(
                            "components.alcor.desk.peakVal",
                            val = format!("{:.1} W", mw / 1000.0)
                        )
                    })
                    .unwrap_or_default(),
                Metric::Disk | Metric::Network => raw_peak
                    .filter(|v| *v >= 1024.0)
                    .map(|bps| {
                        alcor_core::tr!("components.alcor.desk.peakVal", val = fmt_rate(bps))
                    })
                    .unwrap_or_default(),
                Metric::BatteryRemaining | Metric::Uptime | Metric::Clock | Metric::Frametime => {
                    String::new()
                }
            };
            curves.push(curve);
            labels.push(lbl);
        }
        (curves, labels)
    }

    fn build_xbox_extras(&self, poll_live_fps: bool) -> XboxExtras {
        let alcor_cfg = &self.held.settings.alcor;
        let rtss_cfg = &alcor_cfg.rtss;
        let resolved_ov_top = crate::shell::alcor_runtime::runtime_desk_preset_override()
            .and_then(|id| alcor_cfg.resolve_desk_preset_ref(&id));
        let (eff_min_top, std_ov_top, min_ov_top) = match resolved_ov_top {
            Some(crate::settings::ResolvedDeskPreset::Standard(p)) => (false, Some(p), None),
            Some(crate::settings::ResolvedDeskPreset::Minimal(p)) => (true, None, Some(p)),
            None => (alcor_cfg.desktop_minimal_mode, None, None),
        };
        let modules_need_fps = if eff_min_top {
            let eff_form = min_ov_top
                .map(|p| p.form)
                .unwrap_or(alcor_cfg.desktop_minimal_form);
            match eff_form {
                crate::settings::MinimalLayoutForm::Grid => min_ov_top
                    .map(|p| p.modules.as_slice())
                    .unwrap_or(alcor_cfg.desktop_minimal_modules.as_slice())
                    .iter()
                    .any(desk::is_fps_only_module),
                crate::settings::MinimalLayoutForm::Strip => min_ov_top
                    .map(|p| p.strip_groups.as_slice())
                    .unwrap_or(alcor_cfg.desktop_minimal_strip_groups.as_slice())
                    .iter()
                    .any(|g| g.cat.eq_ignore_ascii_case("fps") && !g.metrics.is_empty()),
            }
        } else {
            let runtime_mods = std_ov_top
                .map(|p| p.modules.as_slice())
                .unwrap_or(alcor_cfg.desktop_modules.as_slice());
            runtime_mods.iter().any(desk::is_fps_only_module)
        };
        let want_fps = alcor_cfg.game_features_enabled
            && (modules_need_fps
                || alcor_cfg.gamebar_show_fps
                || alcor_cfg.gamebar_show_low_fps
                || (rtss_cfg.enabled
                    && (rtss_cfg.show_frametime
                        || rtss_cfg.show_low_01_fps
                        || rtss_cfg.show_avg_fps
                        || rtss_cfg.show_api)));
        let dc_sleep_fps = alcor_core::qos::dc_sleep_fps_monitor_active();
        if poll_live_fps && want_fps && alcor_core::qos::is_display_on() {
            // Priority 1: Pure RTSS shared-memory sampling only when enabled.
            let rtss_sample = if rtss_cfg.enabled {
                crate::shell::alcor_rtss::poll_sample(rtss_cfg)
            } else {
                None
            };
            let rtss_alive = rtss_cfg.enabled && crate::shell::alcor_rtss::is_connected_fast();
            let mut publish_fps_sync = true;
            let snap = if let Some(rs) = rtss_sample {
                // RTSS is delivering live frames: stop Alcor's native ETW session to avoid duplicate tracing.
                if DESK_FPS_REQUESTED.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    std::thread::spawn(|| {
                        alcor_core::qos::apply_background_eco_qos();
                        let _ = alcor_service::request_fps_control(false, None);
                    });
                }
                if let Ok(mut ring) = DESK_FRAMETIME_RING.lock() {
                    if ring.len() >= 60 {
                        ring.pop_front();
                    }
                    ring.push_back(rs.frametime_ms);
                }
                if let Ok(mut ring) = DESK_LOW_01_FPS_RING.lock() {
                    if ring.len() >= 60 {
                        ring.pop_front();
                    }
                    ring.push_back(rs.low_01_fps);
                }
                if let Ok(mut ring) = DESK_AVG_FPS_RING.lock() {
                    if ring.len() >= 60 {
                        ring.pop_front();
                    }
                    ring.push_back(rs.avg_fps);
                }
                crate::shell::alcor_telemetry::set_latest_rtss(Some(rs.clone()));
                alcor_service::FpsSnapshot {
                    active: true,
                    target_pid: rs.pid,
                    process_name: String::new(),
                    fps: rs.fps,
                    fps_1_percent_low: rs.low_1_fps,
                    frametime_ms: rs.frametime_ms,
                }
            } else if rtss_alive
                && !alcor_core::qos::is_fullscreen_active()
                && alcor_service::resolve_foreground_game_pid() == 0
            {
                // RTSS is live and user is on normal idle desktop (no 3D game): keep ETW off, zero false positives.
                // If a game IS active (even windowed/anti-cheat where RTSS didn't hook), fall through to native ETW!
                if DESK_FPS_REQUESTED.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    std::thread::spawn(|| {
                        alcor_core::qos::apply_background_eco_qos();
                        let _ = alcor_service::request_fps_control(false, None);
                    });
                }
                crate::shell::alcor_telemetry::set_latest_rtss(None);
                alcor_service::FpsSnapshot::default()
            } else if dc_sleep_fps && !alcor_core::qos::is_fullscreen_active() {
                // DC battery policy: sleep ETW FPS monitoring on non-fullscreen desktop/office workloads.
                if DESK_FPS_REQUESTED.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    DESK_ETW_IDLE_PAUSED.store(true, std::sync::atomic::Ordering::Release);
                    std::thread::spawn(|| {
                        alcor_core::qos::apply_background_eco_qos();
                        let _ = alcor_service::request_fps_control(false, None);
                    });
                }
                crate::shell::alcor_telemetry::set_latest_rtss(None);
                alcor_service::FpsSnapshot::default()
            } else {
                // Native ETW path (also serves as seamless fallback if RTSS started after a game launched).
                crate::shell::alcor_telemetry::set_latest_rtss(None);
                let fg_pid = alcor_service::resolve_foreground_game_pid();
                let effective_pid = if fg_pid != 0 {
                    if let Ok(mut s) = DESK_STICKY_PID.lock() {
                        *s = Some((fg_pid, std::time::Instant::now()));
                    }
                    if let Ok(mut idle) = DESK_IDLE_SINCE.lock() {
                        *idle = None;
                    }
                    Some(fg_pid)
                } else if let Ok(s) = DESK_STICKY_PID.lock() {
                    s.filter(|(_, at)| at.elapsed() < Duration::from_secs(3))
                        .map(|(pid, _)| pid)
                } else {
                    None
                };

                if let Some(pid) = effective_pid {
                    let was_idle_paused =
                        DESK_ETW_IDLE_PAUSED.swap(false, std::sync::atomic::Ordering::AcqRel);
                    let s = if alcor_core::privilege::is_elevated() {
                        alcor_service::poll_fps_snapshot(Some(pid))
                    } else {
                        publish_fps_sync = false;
                        request_async_fps_poll(pid);
                        crate::shell::alcor_telemetry::latest_fps_for_telemetry()
                            .0
                            .unwrap_or_default()
                    };
                    if s.active {
                        DESK_FPS_REQUESTED.store(true, std::sync::atomic::Ordering::Release);
                        if let Ok(mut r) = DESK_LAST_RETRY.lock() {
                            *r = None;
                        }
                    } else {
                        let should_retry = was_idle_paused
                            || DESK_LAST_RETRY
                                .lock()
                                .map(|mut r| match *r {
                                    Some((prev_pid, at, misses)) if prev_pid == pid => {
                                        let wait = if misses >= 2 {
                                            Duration::from_secs(30)
                                        } else {
                                            Duration::from_secs(5)
                                        };
                                        if at.elapsed() >= wait {
                                            *r = Some((
                                                pid,
                                                std::time::Instant::now(),
                                                misses.saturating_add(1),
                                            ));
                                            true
                                        } else {
                                            false
                                        }
                                    }
                                    _ => {
                                        *r = Some((pid, std::time::Instant::now(), 1));
                                        true
                                    }
                                })
                                .unwrap_or(false);
                        if should_retry
                            && !DESK_FPS_CTRL_IN_FLIGHT
                                .swap(true, std::sync::atomic::Ordering::AcqRel)
                        {
                            DESK_FPS_REQUESTED.store(true, std::sync::atomic::Ordering::Release);
                            std::thread::spawn(move || {
                                alcor_core::qos::apply_background_eco_qos();
                                let _ = alcor_service::request_fps_control(true, Some(pid));
                                DESK_FPS_CTRL_IN_FLIGHT
                                    .store(false, std::sync::atomic::Ordering::Release);
                            });
                        }
                    }
                    s
                } else {
                    if let Ok(mut idle) = DESK_IDLE_SINCE.lock() {
                        let since = idle.get_or_insert_with(std::time::Instant::now);
                        if since.elapsed() >= Duration::from_secs(5)
                            && !DESK_ETW_IDLE_PAUSED.swap(true, std::sync::atomic::Ordering::AcqRel)
                        {
                            DESK_FPS_REQUESTED.store(false, std::sync::atomic::Ordering::Release);
                            std::thread::spawn(|| {
                                alcor_core::qos::apply_background_eco_qos();
                                let _ = alcor_service::request_fps_control(false, None);
                            });
                        }
                    }
                    alcor_service::FpsSnapshot::default()
                }
            };
            if snap.active {
                if let Ok(mut ring) = DESK_FPS_RING.lock() {
                    if ring.len() >= 60 {
                        ring.pop_front();
                    }
                    ring.push_back(snap.fps);
                }
                if let Ok(mut low_ring) = DESK_LOW_FPS_RING.lock() {
                    if low_ring.len() >= 60 {
                        low_ring.pop_front();
                    }
                    low_ring.push_back(snap.fps_1_percent_low);
                }
            } else {
                // Zero-allocation idle: clear stale history once 3D session ends so idle draws cost nothing.
                if let Ok(mut ring) = DESK_FPS_RING.lock()
                    && !ring.is_empty()
                {
                    ring.clear();
                }
                if let Ok(mut ring) = DESK_LOW_FPS_RING.lock()
                    && !ring.is_empty()
                {
                    ring.clear();
                }
                if let Ok(mut ring) = DESK_FRAMETIME_RING.lock()
                    && !ring.is_empty()
                {
                    ring.clear();
                }
                if let Ok(mut ring) = DESK_LOW_01_FPS_RING.lock()
                    && !ring.is_empty()
                {
                    ring.clear();
                }
                if let Ok(mut ring) = DESK_AVG_FPS_RING.lock()
                    && !ring.is_empty()
                {
                    ring.clear();
                }
            }
            if publish_fps_sync {
                crate::shell::alcor_telemetry::set_latest_fps(Some(snap));
            }
        }

        let fps = crate::shell::alcor_telemetry::latest_fps_for_telemetry()
            .0
            .unwrap_or_default();
        let fps_curve = DESK_FPS_RING
            .lock()
            .ok()
            .map(|r| r.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        let low_fps_curve = DESK_LOW_FPS_RING
            .lock()
            .ok()
            .map(|r| r.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        let frametime_curve = DESK_FRAMETIME_RING
            .lock()
            .ok()
            .map(|r| r.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        let low_01_fps_curve = DESK_LOW_01_FPS_RING
            .lock()
            .ok()
            .map(|r| r.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        let avg_fps_curve = DESK_AVG_FPS_RING
            .lock()
            .ok()
            .map(|r| r.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        let game_on = self.held.settings.alcor.game_features_enabled;
        let rtss_last = if game_on {
            crate::shell::alcor_telemetry::latest_fps_for_telemetry().1
        } else {
            None
        };
        let rtss_connected = game_on
            && rtss_cfg.enabled
            && !dc_sleep_fps
            && crate::shell::alcor_rtss::is_connected_fast();

        type HwNameCache = (
            (usize, usize, usize),
            String,
            std::sync::Arc<[(String, String)]>,
            std::sync::Arc<[(String, String)]>,
            std::sync::Arc<[(String, String)]>,
            String,
        );
        static HW_NAME_CACHE: std::sync::LazyLock<std::sync::Mutex<Option<HwNameCache>>> =
            std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

        let (cpu_model, gpu_devices, disk_devices, nic_devices, main_gpu_key, ram_u, ram_t) =
            if let Some(snap) = self.snapshot.as_deref() {
                let hw = &snap.hardware;
                let sig = (hw.gpus.len(), hw.disks.len(), hw.nics.len());
                let (cpu_model, gpu_devices, disk_devices, nic_devices, main_gpu_key) = {
                    let mut guard = HW_NAME_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some((cached_sig, cpu, gpus, disks, nics, main_gpu)) = guard.as_ref()
                        && *cached_sig == sig
                        && !cpu.is_empty()
                    {
                        (
                            cpu.clone(),
                            std::sync::Arc::clone(gpus),
                            std::sync::Arc::clone(disks),
                            std::sync::Arc::clone(nics),
                            main_gpu.clone(),
                        )
                    } else {
                        let cpu_model = hw.cpu.name.trim().to_string();
                        let gpu_list = devices(Some(snap), "gpu");
                        let main_gpu_key = main_gpu_key(Some(snap), &gpu_list).unwrap_or_default();
                        let gpu_devices: std::sync::Arc<[(String, String)]> = gpu_list
                            .into_iter()
                            .map(|d| (d.key, d.title))
                            .collect::<Vec<_>>()
                            .into();
                        let disk_devices: std::sync::Arc<[(String, String)]> =
                            devices(Some(snap), "disk")
                                .into_iter()
                                .map(|d| {
                                    let model = if !d.detail.is_empty() && !d.title.is_empty() {
                                        format!("{} ({})", d.title, d.detail)
                                    } else if !d.detail.is_empty() {
                                        d.detail
                                    } else {
                                        d.title
                                    };
                                    (d.key, model)
                                })
                                .collect::<Vec<_>>()
                                .into();
                        let nic_devices: std::sync::Arc<[(String, String)]> =
                            devices(Some(snap), "network")
                                .into_iter()
                                .map(|d| {
                                    let model = if !d.detail.is_empty() {
                                        d.detail
                                    } else {
                                        d.title
                                    };
                                    (d.key, model)
                                })
                                .collect::<Vec<_>>()
                                .into();
                        *guard = Some((
                            sig,
                            cpu_model.clone(),
                            std::sync::Arc::clone(&gpu_devices),
                            std::sync::Arc::clone(&disk_devices),
                            std::sync::Arc::clone(&nic_devices),
                            main_gpu_key.clone(),
                        ));
                        (
                            cpu_model,
                            gpu_devices,
                            disk_devices,
                            nic_devices,
                            main_gpu_key,
                        )
                    }
                };
                let gb = 1024.0 * 1024.0 * 1024.0;
                // Quantize to displayed 0.01 GB precision so sub-megabyte RAM drift never
                // invalidates `XboxExtras` equality and forces redundant GPUI repaints.
                let ram_u = Some(((snap.system.mem_used as f64 / gb) * 100.0).round() / 100.0);
                let ram_t = Some(((snap.system.mem_total as f64 / gb) * 100.0).round() / 100.0);
                (
                    cpu_model,
                    gpu_devices,
                    disk_devices,
                    nic_devices,
                    main_gpu_key,
                    ram_u,
                    ram_t,
                )
            } else {
                (
                    String::new(),
                    std::sync::Arc::default(),
                    std::sync::Arc::default(),
                    std::sync::Arc::default(),
                    String::new(),
                    None,
                    None,
                )
            };

        let alcor = &self.held.settings.alcor;
        let designer_draft = self
            .monitors
            .desk_designer
            .as_ref()
            .filter(|ds| ds.is_dirty());
        let resolved_ov = if designer_draft.is_none() {
            crate::shell::alcor_runtime::runtime_desk_preset_override()
                .and_then(|id| alcor.resolve_desk_preset_ref(&id))
        } else {
            None
        };
        let (is_minimal, runtime_override, min_override) = if let Some(ds) = designer_draft {
            (ds.minimal_mode, None, None)
        } else {
            match resolved_ov {
                Some(crate::settings::ResolvedDeskPreset::Standard(p)) => (false, Some(p), None),
                Some(crate::settings::ResolvedDeskPreset::Minimal(p)) => (true, None, Some(p)),
                None => (alcor.desktop_minimal_mode, None, None),
            }
        };
        let eff_min_form = if let Some(ds) = designer_draft {
            ds.minimal_form
        } else {
            min_override
                .map(|p| p.form)
                .unwrap_or(alcor.desktop_minimal_form)
        };
        let active_raw_modules: &[crate::settings::DeskModule] = if let Some(ds) = designer_draft {
            ds.modules.as_slice()
        } else if is_minimal {
            min_override
                .map(|p| p.modules.as_slice())
                .unwrap_or(alcor.desktop_minimal_modules.as_slice())
        } else {
            runtime_override
                .map(|p| p.modules.as_slice())
                .unwrap_or(alcor.desktop_modules.as_slice())
        };
        let active_font_scale_pct = if is_minimal {
            min_override
                .map(|p| p.font_scale_pct)
                .unwrap_or_else(|| alcor.minimal_font_scale_pct(eff_min_form))
        } else {
            runtime_override
                .map(|p| p.font_scale_pct)
                .unwrap_or(alcor.desktop_font_scale_pct)
        };
        let active_section_gap = if is_minimal {
            min_override
                .map(|p| p.section_gap)
                .unwrap_or_else(|| alcor.minimal_section_gap(eff_min_form))
        } else {
            runtime_override
                .map(|p| p.section_gap)
                .unwrap_or(alcor.desktop_section_gap)
        };
        let active_transparent = if is_minimal {
            min_override
                .map(|p| p.transparent)
                .unwrap_or_else(|| alcor.minimal_transparent(eff_min_form))
        } else {
            runtime_override
                .map(|p| p.transparent)
                .unwrap_or(alcor.desktop_transparent)
        };
        let active_text_shadow = if is_minimal {
            min_override
                .map(|p| p.text_shadow)
                .unwrap_or_else(|| alcor.minimal_text_shadow(eff_min_form))
        } else {
            runtime_override
                .map(|p| p.text_shadow)
                .unwrap_or(alcor.desktop_text_shadow)
        };
        let active_bg_theme = if is_minimal {
            min_override
                .map(|p| p.bg_theme.clone())
                .unwrap_or_else(|| alcor.minimal_bg_theme(eff_min_form).to_owned())
        } else {
            runtime_override
                .map(|p| p.bg_theme.clone())
                .unwrap_or_else(|| alcor.desktop_bg_theme.clone())
        };
        let active_opacity = if is_minimal {
            min_override
                .map(|p| p.opacity)
                .unwrap_or_else(|| alcor.minimal_opacity(eff_min_form))
        } else {
            runtime_override
                .map(|p| p.opacity)
                .unwrap_or(self.held.settings.desktop_monitor.opacity)
        };
        let gpu_vram_used_gb: Vec<Option<f64>> = self
            .snapshot
            .as_deref()
            .map(|snap| {
                let gb = 1024.0 * 1024.0 * 1024.0;
                snap.hardware
                    .gpus
                    .iter()
                    .map(|g| {
                        (g.info.dedicated_total > 0)
                            .then(|| ((g.dedicated_used as f64 / gb) * 100.0).round() / 100.0)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let checked_metrics = designer_draft
            .map(|ds| &ds.draft_metrics)
            .unwrap_or(&self.held.settings.desktop_monitor.metrics);
        let show_fps_eff = game_on
            && designer_draft
                .map(|ds| ds.draft_show_fps)
                .unwrap_or(alcor.gamebar_show_fps);
        let show_low_fps_eff = game_on
            && designer_draft
                .map(|ds| ds.draft_show_low_fps)
                .unwrap_or(alcor.gamebar_show_low_fps);
        let show_ft_eff = game_on
            && designer_draft
                .map(|ds| ds.draft_rtss_frametime)
                .unwrap_or(alcor.rtss.show_frametime);
        let show_low_01_eff = game_on
            && designer_draft
                .map(|ds| ds.draft_rtss_low_01)
                .unwrap_or(alcor.rtss.show_low_01_fps);
        let show_avg_eff = game_on
            && designer_draft
                .map(|ds| ds.draft_rtss_avg)
                .unwrap_or(alcor.rtss.show_avg_fps);
        let show_api_eff = game_on
            && designer_draft
                .map(|ds| ds.draft_rtss_api)
                .unwrap_or(alcor.rtss.show_api);
        let fps_flags_mask: u8 = u8::from(show_fps_eff)
            | (u8::from(show_low_fps_eff) << 1)
            | (u8::from(rtss_connected) << 2)
            | (u8::from(show_ft_eff) << 3)
            | (u8::from(show_low_01_eff) << 4)
            | (u8::from(show_avg_eff) << 5)
            | (u8::from(show_api_eff) << 6)
            | (u8::from(game_on) << 7);

        let (has_battery, battery_state) = self
            .snapshot
            .as_deref()
            .and_then(|s| s.hardware.batteries.first())
            .map(|b| (true, b.state.to_owned()))
            .unwrap_or((false, String::new()));
        let gpu_keys: Vec<String> = gpu_devices.iter().map(|(k, _)| k.clone()).collect();
        let (effective_modules, checked_reading_keys) = {
            let mut cache = DESK_LAYOUT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref c) = *cache
                && c.fps_flags_mask == fps_flags_mask
                && c.raw_modules.as_slice() == active_raw_modules
                && c.checked_metrics == *checked_metrics
                && c.gpu_keys == gpu_keys
                && c.main_gpu_key == main_gpu_key
            {
                (c.effective_modules.clone(), c.checked_reading_keys.clone())
            } else {
                let mut eff = active_raw_modules.to_vec();
                if !game_on {
                    eff.retain(|m| !desk::is_fps_only_module(m));
                }
                if !eff.is_empty() {
                    let count_for_cat = |cat: &str| -> usize {
                        if cat.eq_ignore_ascii_case("fps") {
                            let mut n = 0usize;
                            if alcor.gamebar_show_fps {
                                n += 1;
                            }
                            if alcor.gamebar_show_low_fps {
                                n += 1;
                            }
                            if rtss_connected {
                                if alcor.rtss.show_frametime {
                                    n += 1;
                                }
                                if alcor.rtss.show_low_01_fps {
                                    n += 1;
                                }
                                if alcor.rtss.show_avg_fps {
                                    n += 1;
                                }
                                if alcor.rtss.show_api {
                                    n += 1;
                                }
                            }
                            n.max(1)
                        } else if cat == "gpu" || cat.starts_with("gpu:") {
                            let target_idx: Option<usize> =
                                if let Some(idx_str) = cat.strip_prefix("gpu:") {
                                    idx_str.parse::<usize>().ok()
                                } else {
                                    gpu_keys
                                        .iter()
                                        .position(|k| k == &main_gpu_key)
                                        .or((!gpu_keys.is_empty()).then_some(0))
                                };
                            let target_key = target_idx.and_then(|i| gpu_keys.get(i));
                            let target_is_main = target_key.is_some_and(|k| k == &main_gpu_key)
                                || gpu_keys.len() <= 1;
                            let mut n = 0usize;
                            for r in checked_metrics {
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
                            n.max(1)
                        } else {
                            let mut n = 0usize;
                            for r in checked_metrics {
                                let c = match r.metric {
                                    Metric::Cpu
                                    | Metric::CpuTemperature
                                    | Metric::CpuClock
                                    | Metric::CpuPower => "cpu",
                                    Metric::Gpu
                                    | Metric::GpuTemperature
                                    | Metric::GpuHotspot
                                    | Metric::GpuMemoryTemperature
                                    | Metric::GpuMemory
                                    | Metric::GpuClock
                                    | Metric::GpuPower
                                    | Metric::GpuFan => "gpu",
                                    Metric::Npu => "npu",
                                    Metric::Memory
                                    | Metric::MemoryUsed
                                    | Metric::MemoryTemperature => "memory",
                                    Metric::Disk | Metric::DiskActive | Metric::DiskTemperature => {
                                        "disk"
                                    }
                                    Metric::Network => "network",
                                    Metric::BoardFan => "board",
                                    Metric::Battery
                                    | Metric::BatteryPower
                                    | Metric::BatteryRemaining => "battery",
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
                    };
                    crate::settings::enforce_desk_group_min_sizes(&mut eff, count_for_cat);
                }
                let keys: std::collections::BTreeSet<String> =
                    checked_metrics.iter().map(Reading::text).collect();
                *cache = Some(DeskLayoutCache {
                    raw_modules: active_raw_modules.to_vec(),
                    checked_metrics: checked_metrics.clone(),
                    fps_flags_mask,
                    gpu_keys,
                    main_gpu_key: main_gpu_key.clone(),
                    effective_modules: eff.clone(),
                    checked_reading_keys: keys.clone(),
                });
                (eff, keys)
            }
        };
        let mut fps = fps;
        fps.fps = (fps.fps * 10.0).round() / 10.0;
        fps.fps_1_percent_low = (fps.fps_1_percent_low * 10.0).round() / 10.0;
        fps.frametime_ms = (fps.frametime_ms * 10.0).round() / 10.0;
        XboxExtras {
            cpu_model,
            gpu_devices,
            disk_devices,
            nic_devices,
            main_gpu_key,
            has_battery,
            battery_state,
            ram_used_gb: ram_u,
            ram_total_gb: ram_t,
            fps,
            fps_curve,
            low_fps_curve,
            rtss_connected,
            rtss_frametime_ms: rtss_last
                .as_ref()
                .map(|r| (r.frametime_ms * 10.0).round() / 10.0),
            rtss_low_01_fps: rtss_last
                .as_ref()
                .map(|r| (r.low_01_fps * 10.0).round() / 10.0),
            rtss_avg_fps: rtss_last
                .as_ref()
                .map(|r| (r.avg_fps * 10.0).round() / 10.0),
            rtss_api: rtss_last.as_ref().map(|r| r.api.to_string()),
            frametime_curve,
            low_01_fps_curve,
            avg_fps_curve,
            modules: effective_modules,
            checked_reading_keys,
            y_max_labels: Vec::new(),
            show_fps: show_fps_eff,
            show_low_fps: show_low_fps_eff,
            show_frametime: show_ft_eff,
            show_low_01_fps: show_low_01_eff,
            show_avg_fps: show_avg_eff,
            show_api: show_api_eff,
            section_gap: active_section_gap,
            pure_transparent: active_transparent,
            text_shadow: active_text_shadow,
            bg_theme: active_bg_theme,
            opacity: active_opacity,
            font_scale_pct: active_font_scale_pct,
            fps_order: designer_draft
                .map(|ds| ds.draft_fps_order.clone())
                .unwrap_or_else(|| alcor.desktop_fps_order.clone()),
            fps_idle_mode: alcor.desktop_fps_idle_mode,
            frametime_high_ms: if alcor.thresholds_enabled {
                alcor_view_logic::heat::Bounds::of(
                    Metric::Frametime,
                    &self.held.settings.thresholds,
                    None,
                )
                .and_then(|b| b.high.map(|v| v as f32))
            } else {
                None
            },
            frametime_critical_ms: if alcor.thresholds_enabled {
                alcor_view_logic::heat::Bounds::of(
                    Metric::Frametime,
                    &self.held.settings.thresholds,
                    None,
                )
                .and_then(|b| b.critical.map(|v| v as f32))
            } else {
                None
            },
            minimal_mode: is_minimal,
            minimal_form: designer_draft
                .map(|ds| ds.minimal_form)
                .or_else(|| min_override.map(|p| p.form))
                .unwrap_or(alcor.desktop_minimal_form),
            minimal_strip_groups: {
                let mut groups = designer_draft
                    .map(|ds| ds.strip_groups.clone())
                    .or_else(|| min_override.map(|p| p.strip_groups.clone()))
                    .unwrap_or_else(|| alcor.desktop_minimal_strip_groups.clone());
                if !game_on {
                    groups.retain(|g| !g.cat.eq_ignore_ascii_case("fps"));
                }
                groups
            },
            minimal_strip_separator: designer_draft
                .map(|ds| ds.strip_separator)
                .or_else(|| min_override.map(|p| p.strip_separator))
                .unwrap_or(alcor.desktop_minimal_strip_separator),
            clock_show_seconds: designer_draft
                .map(|ds| ds.draft_clock_show_seconds)
                .unwrap_or(alcor.desktop_clock_show_seconds),
            gpu_vram_used_gb,
        }
    }

    fn open_desk_monitor(
        &mut self,
        settings: DesktopMonitor,
        gauges: Vec<Gauge>,
        curves: Vec<Curve>,
        extras: XboxExtras,
        cx: &mut Context<Self>,
    ) {
        let options = WindowOptions {
            titlebar: None,
            focus: false,
            show: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|_| DeskMonitor::new(settings, gauges, curves, extras, window))
        });
        match opened {
            Ok((window, view)) => {
                // Laid out off screen first; it shows at its place once its
                // height is known.
                let _ = window.update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        let backdrop_is_dark = match view.extras.bg_theme.as_str() {
                            "dark" => true,
                            "light" => false,
                            _ => Palette::current(cx).dark,
                        };
                        crate::shell::desk::show(
                            view.hwnd,
                            &view.settings,
                            AWAY,
                            AWAY,
                            (desk::panel_width(view.settings.style) * window.scale_factor()).round()
                                as i32,
                            (120. * window.scale_factor()).round() as i32,
                            Some((backdrop_is_dark, view.extras.pure_transparent)),
                        );
                        window.bounds_changed(cx);
                        window.refresh();
                    })
                });
                let released_id = view.entity_id();
                cx.observe_release(&view, move |this, _, _| {
                    if this
                        .monitors
                        .desk
                        .as_ref()
                        .is_some_and(|open| open.view.entity_id() == released_id)
                    {
                        this.monitors.desk = None;
                    }
                })
                .detach();
                self.monitors.desk = Some(Open { window, view });
            }
            Err(error) => alcor_core::diagnostics::warn(
                "desktop monitor creation",
                alcor_core::diagnostics::error_chain(error.as_ref()),
            ),
        }
    }

    fn refresh_taskbar_monitor(&mut self) {
        if !self.held.settings.taskbar_monitor.enabled {
            // Averages start again once it shows again.
            self.monitors.recent = Recent::default();
            return;
        }
        let metrics = self.held.settings.taskbar_monitor.readings();
        let format = self.held.settings.taskbar_monitor.format;
        let mut shown = self.monitor_gauges(&metrics);
        write_values(
            &mut shown,
            &format,
            &mut self.monitors.recent,
            self.snapshot.as_ref().map(|snapshot| snapshot.seq),
        );
        let tb = &self.held.settings.taskbar_monitor;
        without_units(&mut shown, &tb.unitless);
        // Supply timeline whenever any graph (Curve or Bar, global or per-reading) is enabled.
        let timeline = tb.draws().then_some(&self.charts.timeline);
        let groups = alcor_view_logic::monitor_groups::bar_shown(&shown, timeline, tb);
        if self.options.test || !crate::shell::taskbar_cut().is_empty() {
            self.monitors.taskbar_rows = shown
                .iter()
                .map(|gauge| TaskbarRow::of(gauge, &tb.swapped))
                .collect();
        } else if !self.monitors.taskbar_rows.is_empty() {
            self.monitors.taskbar_rows.clear();
        }
        if self.options.test {
            self.monitors.taskbar_values = shown
                .iter()
                .map(|gauge| gauge.parts.iter().map(|part| part.text.clone()).collect())
                .collect();
            self.monitors.taskbar_labels = groups
                .iter()
                .map(|group| {
                    group
                        .cells
                        .iter()
                        .map(|cell| [cell.label.clone(), cell.name.clone()])
                        .collect()
                })
                .collect();
        }
        crate::shell::set_taskbar_readings(groups, format);
    }

    /// The readings the taskbar monitor has no room for, in its order, as
    /// it was last given them.
    pub(in crate::frontend) fn taskbar_cut_rows(&self) -> Vec<TaskbarRow> {
        let cut = crate::shell::taskbar_cut();
        self.monitors
            .taskbar_rows
            .iter()
            .filter(|row| cut.contains(&row.key))
            .cloned()
            .collect()
    }

    /// A monitor's metrics chosen on the components page: shown at once,
    /// in the page and by the monitor, and saved (`change_monitor`).
    pub(in crate::frontend) fn choose_metrics(
        &mut self,
        monitor: Monitor,
        metrics: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let metrics = metrics
            .iter()
            .filter_map(|reading| Reading::parse(reading))
            .collect::<Vec<_>>();
        let patch = match monitor {
            Monitor::Desktop => MonitorPatch::Desktop(crate::settings::DesktopMonitorPatch {
                metrics: Some(metrics),
                ..Default::default()
            }),
            Monitor::Taskbar => MonitorPatch::Taskbar(crate::settings::TaskbarMonitorPatch {
                metrics: Some(metrics),
                ..Default::default()
            }),
        };
        self.change_monitor(patch, window, cx);
    }

    /// A monitor's readings arranged in `order` (a kind or a reading
    /// dragged elsewhere): its readings follow, shown at once and saved.
    pub(in crate::frontend) fn arrange_readings(
        &mut self,
        monitor: Monitor,
        order: Vec<Metric>,
        positions: DeviceOrder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (readings, _) = self.monitor_readings(monitor);
        let metrics = positions.readings(self.snapshot.as_deref(), &order, readings.to_vec());
        let patch = match monitor {
            Monitor::Desktop => MonitorPatch::Desktop(crate::settings::DesktopMonitorPatch {
                order: Some(order),
                metrics: Some(metrics),
                ..Default::default()
            }),
            Monitor::Taskbar => MonitorPatch::Taskbar(crate::settings::TaskbarMonitorPatch {
                order: Some(order),
                metrics: Some(metrics),
                ..Default::default()
            }),
        };
        self.change_monitor(patch, window, cx);
    }

    /// A change to a monitor's settings from the components page or
    /// a monitor's panel: shown at once, in the page and by the monitor, and
    /// saved. Settings changes go one at a time; a change made while one is
    /// on its way is saved after it, the latest of each field winning, so
    /// that quick clicks all count.
    pub(in crate::frontend) fn change_monitor(
        &mut self,
        patch: MonitorPatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let MonitorPatch::Desktop(ref d) = patch
            && let Some(enabled) = d.enabled
        {
            // Clear/suppress game auto-open synchronously so optimistic
            // `sync_monitors` immediately reflects the manual toggle.
            crate::shell::alcor_runtime::on_manual_desk_toggle(enabled);
        }
        patch.apply_to_held(&mut self.held.settings.settings);
        if self.awaits(&Answer::Settings) {
            self.monitors.queued.push(patch);
        } else {
            self.request(
                patch.into_command(),
                Some(Answer::Settings),
                crate::app_command::RequestMeta::default(),
                window,
                cx,
            );
        }
        self.sync_monitors(Some(window), cx);
        cx.notify();
    }

    /// A settings change came back: changes made meanwhile stay shown over
    /// the settings it returned, and the next of them is sent.
    pub(in crate::frontend) fn send_queued_monitor_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.monitors.queued.is_empty() {
            return;
        }
        let settings = &mut self.held.settings.settings;
        if let Some(desktop) = &self.monitors.queued.desktop {
            desktop.clone().apply(&mut settings.desktop_monitor);
        }
        if let Some(taskbar) = &self.monitors.queued.taskbar {
            taskbar.clone().apply(&mut settings.taskbar_monitor);
            let tb_place = crate::shell::taskbar_place(&settings.taskbar_monitor);
            if alcor_app::settings::same_taskbar_display(
                &settings.taskbar_monitor.display,
                &settings.alcor.media.display,
            ) && settings.alcor.media.place == tb_place
            {
                settings.alcor.media.place = alcor_app::settings::opposite_taskbar_place(tb_place);
            }
        }
        if let Some(thresholds) = &self.monitors.queued.thresholds {
            thresholds.clone().apply(&mut settings.thresholds);
        }
        if !self.awaits(&Answer::Settings)
            && let Some(patch) = self.monitors.queued.take_next()
        {
            self.request(
                patch.into_command(),
                Some(Answer::Settings),
                crate::app_command::RequestMeta::default(),
                window,
                cx,
            );
        }
    }

    /// Whether changes to the monitors wait to be sent (`change_monitor`).
    pub(in crate::frontend) fn monitor_changes_waiting(&self) -> bool {
        !self.monitors.queued.is_empty()
    }

    /// The theme or language changed: the desktop monitor draws again, and
    /// the taskbar monitor's names follow.
    pub(in crate::frontend) fn restyle_monitors(&mut self, cx: &mut Context<Self>) {
        desk::clear_width_cache();
        self.monitors.previews.clear();
        self.monitors.format_previews = None;
        if let Some(Open { view, .. }) = self.monitors.desk.clone() {
            view.update(cx, |_, cx| cx.notify());
        }
        self.refresh_taskbar_monitor();
    }

    /// A new sample: the monitors that show follow it. The first opens the
    /// desktop monitor when its saved settings show it, as at a start: the
    /// settings are read before any sample, and nothing else opens it until
    /// they change (the taskbar monitor is attached by the shell as the
    /// main window is made).
    pub(in crate::frontend) fn refresh_monitors(&mut self, cx: &mut Context<Self>) {
        if !self.monitors.sampled {
            self.monitors.sampled = true;
            // After this update: a fixture's samples come in while the main
            // window is still being made.
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = this.update(cx, |this, cx| this.sync_desk_monitor(cx));
            });
            self.refresh_taskbar_monitor();
            self.monitors.heat.sweep(std::time::Instant::now());
            return;
        }
        // Publish local shared-memory telemetry & evaluate DC high-drain alert (zero-cost when disabled).
        if self.options.fixture.is_none()
            && let Some(snap) = self.snapshot.as_deref()
        {
            if self.held.settings.alcor.telemetry_shm_enabled {
                let (fps_snap, rtss_snap) = latest_fps_for_telemetry();
                let cadence_ms = self.prefs.get("interval", 1000u32).clamp(500, 10_000);
                crate::shell::alcor_telemetry::publish(
                    snap,
                    fps_snap.as_ref(),
                    rtss_snap.as_ref(),
                    cadence_ms,
                );
            }
            let power = &self.held.settings.alcor.power;
            if power.drain_alert_enabled {
                let on_dc_active = !alcor_core::qos::is_on_ac_power()
                    && alcor_core::qos::is_display_on()
                    && !alcor_core::qos::is_session_locked()
                    && (!power.drain_alert_suppress_in_fullscreen
                        || !alcor_core::qos::is_fullscreen_active());
                let game_pid = if on_dc_active {
                    alcor_core::game_detect::active_foreground_game().map(|(pid, _)| pid)
                } else {
                    None
                };
                if let Some(ev) = crate::shell::alcor_drain_alert::evaluate_live(
                    snap,
                    true,
                    power.drain_alert_sensitivity,
                    power.drain_alert_suppress_in_fullscreen,
                    game_pid,
                ) {
                    crate::shell::alcor_runtime::show_drain_alert_toast(&self.host, ev);
                }
            }
            crate::shell::alcor_runtime::evaluate_hardware_alerts(&self.host, snap);
            if self.held.settings.alcor.fault_trace.enabled
                || self.held.settings.alcor.stutter_trace.enabled
            {
                crate::shell::alcor_runtime::ingest_trace_sample(&self.host, snap);
            }
        }
        // Display powered off or session locked: skip all monitor GPU/GDI redraws (zero display power waste).
        if !alcor_core::qos::is_display_on() || alcor_core::qos::is_session_locked() {
            return;
        }
        if let Some(Open { window, view }) = self.monitors.desk.clone() {
            let (settings, prev_mode, prev_theme, prev_transparent) = {
                let v = view.read(cx);
                (
                    v.settings.clone(),
                    (v.extras.minimal_mode, v.extras.minimal_form),
                    v.extras.bg_theme.clone(),
                    v.extras.pure_transparent,
                )
            };
            let effective_readings = self.desk_effective_readings(&settings.metrics);
            let gauges = self.monitor_gauges(&effective_readings);
            let mut extras = self.build_xbox_extras(true);
            // If a runtime game-preset override switched mode or backdrop before
            // `AlcorSettingsChanged` ran, route through `sync_desk_monitor` so
            // position, anchor, and DWM backdrop transition atomically.
            if (extras.minimal_mode, extras.minimal_form) != prev_mode
                || extras.bg_theme != prev_theme
                || extras.pure_transparent != prev_transparent
            {
                self.sync_desk_monitor(cx);
            } else {
                let need_curves = !(extras.minimal_mode
                    && extras.minimal_form == crate::settings::MinimalLayoutForm::Strip)
                    && extras
                        .modules
                        .iter()
                        .any(|m| matches!(m.kind, crate::settings::DeskModuleKind::Curve { .. }));
                let (curves, y_max_labels) = if need_curves {
                    self.desk_curves_and_peaks(&gauges)
                } else {
                    (Vec::new(), Vec::new())
                };
                extras.y_max_labels = y_max_labels;
                if window
                    .update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.set_gauges(gauges, curves, extras, window, cx)
                        })
                    })
                    .is_err()
                {
                    self.monitors.desk = None;
                    self.sync_desk_monitor(cx);
                }
            }
        }
        // While a fullscreen game/video covers the taskbar's own monitor, skip hidden GDI redraws.
        if !alcor_core::qos::is_fullscreen_on_monitor(crate::shell::taskbar_monitor_hmon()) {
            self.refresh_taskbar_monitor();
        }
        self.monitors.heat.sweep(std::time::Instant::now());
    }

    /// The desktop monitor was dragged, or the pointer rested/pressed on it.
    pub(in crate::frontend) fn desktop_monitor_event(
        &mut self,
        event: &crate::native_runtime::DesktopMonitorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::native_runtime::DesktopMonitorEvent;
        match event {
            DesktopMonitorEvent::Rest => return self.desk_card(true, window, cx),
            DesktopMonitorEvent::Press => return self.desk_card(false, window, cx),
            DesktopMonitorEvent::Moved { position, anchor } => {
                let alcor = &self.held.settings.alcor;
                let designer_draft = self
                    .monitors
                    .desk_designer
                    .as_ref()
                    .filter(|ds| ds.is_dirty());
                let resolved_ov = if designer_draft.is_none() {
                    crate::shell::alcor_runtime::runtime_desk_preset_override()
                        .and_then(|id| alcor.resolve_desk_preset_ref(&id))
                } else {
                    None
                };
                let (eff_minimal, eff_form) = if let Some(ds) = designer_draft {
                    (ds.minimal_mode, ds.minimal_form)
                } else {
                    match resolved_ov {
                        Some(crate::settings::ResolvedDeskPreset::Standard(_)) => {
                            (false, alcor.desktop_minimal_form)
                        }
                        Some(crate::settings::ResolvedDeskPreset::Minimal(p)) => (true, p.form),
                        None => (alcor.desktop_minimal_mode, alcor.desktop_minimal_form),
                    }
                };
                if eff_minimal {
                    let pos = *position;
                    let anc = *anchor;
                    self.send_alcor_update(
                        move |a| match eff_form {
                            crate::settings::MinimalLayoutForm::Grid => {
                                a.desktop_minimal_grid_position = Some(pos);
                                a.desktop_minimal_grid_anchor = Some(anc);
                            }
                            crate::settings::MinimalLayoutForm::Strip => {
                                a.desktop_minimal_strip_position = Some(pos);
                                a.desktop_minimal_strip_anchor = Some(anc);
                            }
                        },
                        window,
                        cx,
                    );
                    return;
                }
                self.held.settings.settings.desktop_monitor.position = Some(*position);
                self.held.settings.settings.desktop_monitor.anchor = *anchor;
                let patch = crate::settings::DesktopMonitorPatch {
                    position: Some(*position),
                    anchor: Some(*anchor),
                    ..Default::default()
                };
                self.change_monitor(MonitorPatch::Desktop(patch), window, cx);
            }
        }
    }

    /// A right click on the taskbar monitor: its panel opens over it, or
    /// closes when open (`panel`, where the shell would put it).
    pub(in crate::frontend) fn taskbar_monitor_event(
        &mut self,
        anchor: crate::shell::Anchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tray_flyout(super::tray::Kind::Monitor, anchor, window, cx);
    }

    /// The readings the taskbar previews show, and a key to what they show
    /// of them but their values: the monitor's first two (CPU and memory
    /// while it shows none), under their own names, the other way up as it
    /// shows them, in its format and units.
    fn preview_readings(&self) -> (Vec<Reading>, u64) {
        let monitor = &self.held.settings.taskbar_monitor;
        let mut shown = monitor.metrics.iter().take(2).cloned().collect::<Vec<_>>();
        if shown.is_empty() {
            shown = vec![Reading::parse("cpu"), Reading::parse("memory")]
                .into_iter()
                .flatten()
                .collect();
        }
        let key = super::charts::hash_of((
            shown
                .iter()
                .map(|reading| {
                    let text = reading.text();
                    let name = monitor.names.get(&text).cloned();
                    let upside = monitor.swapped.contains(&text);
                    (text, name, upside)
                })
                .collect::<Vec<_>>(),
            (
                preview_format(&monitor.format),
                self.bits(),
                ByteUnit::current().key(),
            ),
        ));
        (shown, key)
    }

    /// `readings` as `monitor` shows them (`preview_readings`),
    /// written as the latest sample alone.
    fn preview_groups(
        &self,
        monitor: &crate::settings::TaskbarMonitor,
        readings: &[Reading],
    ) -> Vec<crate::shell::TaskbarGroup> {
        let format = preview_format(&monitor.format);
        let mut shown = self.preview_gauges(readings);
        write_values(&mut shown, &format, &mut Recent::default(), None);
        without_units(&mut shown, &monitor.unitless);
        alcor_view_logic::monitor_groups::bar_shown(&shown, Some(&self.charts.timeline), monitor)
    }

    /// The taskbar monitor's look in each style (`TASKBAR_STYLES`) at
    /// `scale`, where it could be drawn, and the taskbar's colour under it.
    /// They are drawn again only when what they show changed: the first two
    /// readings, the taskbar's colours and the display's scale, not their
    /// values.
    fn taskbar_previews(&mut self, scale: f32) -> (Vec<Option<Arc<RenderImage>>>, Hsla) {
        let monitor = &self.held.settings.taskbar_monitor;
        let light = crate::shell::taskbar_light();
        let (shown, readings) = self.preview_readings();
        let base = crate::shell::TaskbarLook::from(monitor);
        let key = super::charts::hash_of((
            readings,
            format!("{base:?}"),
            monitor.font.clone(),
            light,
            scale.to_bits(),
        ));
        let cache = &mut self.monitors.previews;
        match cache.iter().position(|(drawn, _)| *drawn == key) {
            Some(index) => {
                let entry = cache.remove(index);
                cache.insert(0, entry);
            }
            None => {
                let groups = self.preview_groups(monitor, &shown);
                let monitor = &self.held.settings.taskbar_monitor;
                let base = crate::shell::TaskbarLook::from(monitor);
                let previews = TASKBAR_STYLES
                    .iter()
                    .map(|style| {
                        let look = crate::shell::TaskbarLook {
                            style: TaskbarStyle::from(style.to_string()),
                            ..base
                        };
                        taskbar_image(&groups, look, &monitor.font, light, scale)
                    })
                    .collect();
                let cache = &mut self.monitors.previews;
                cache.insert(0, (key, previews));
                cache.truncate(2);
            }
        }
        (self.monitors.previews[0].1.clone(), taskbar_ground(light))
    }

    /// What the taskbar monitor's panel shows.
    pub(in crate::frontend) fn taskbar_panel(&mut self, scale: f32) -> TaskbarPanel {
        let (previews, ground) = self.taskbar_previews(scale);
        let monitor = &self.held.settings.taskbar_monitor;
        let displays = super::pages::components::display_choices(&monitor.display, false);
        TaskbarPanel {
            style: String::from(monitor.style),
            previews,
            ground,
            scale,
            kinds: self.taskbar_panel_kinds(),
            // The primary display and one other at least.
            displays: if displays.len() > 2 {
                displays
            } else {
                Vec::new()
            },
            display: monitor.display.clone(),
            place: crate::shell::taskbar_place(monitor),
        }
    }

    /// What the reading `key` (as saved) goes by on the taskbar without a
    /// name of its own (`usual_names`); nothing once it no longer shows.
    pub(in crate::frontend) fn usual_name(&self, key: &str) -> String {
        let monitor = &self.held.settings.taskbar_monitor;
        let metrics = &monitor.metrics;
        match metrics.iter().position(|reading| reading.text() == key) {
            Some(index) => usual_names(&self.preview_gauges(metrics), monitor).swap_remove(index),
            None => String::new(),
        }
    }

    /// A control of the taskbar monitor's panel, as if used, by the key the
    /// tests name it by (`taskbarPanel`); false when there is none.
    pub(in crate::frontend) fn choose_taskbar_item(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(choice) = self.taskbar_panel_choice(key) else {
            return false;
        };
        self.taskbar_choice(choice, window, cx);
        true
    }

    /// A control of the taskbar monitor's panel was used. A style or an
    /// order shows at once in the panel, before the settings come back.
    pub(in crate::frontend) fn taskbar_choice(
        &mut self,
        choice: TaskbarChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let monitor = Monitor::Taskbar;
        match choice {
            TaskbarChoice::Style(style) => {
                if let Ok(style) = serde_json::from_value(json!(style)) {
                    self.change_monitor(
                        MonitorPatch::Taskbar(crate::settings::TaskbarMonitorPatch {
                            style: Some(style),
                            ..Default::default()
                        }),
                        window,
                        cx,
                    );
                }
            }
            TaskbarChoice::Readings(next) => self.choose_metrics(monitor, next, window, cx),
            TaskbarChoice::Kinds(kinds, moved) => {
                let kinds = kinds.iter().map(String::as_str).collect::<Vec<_>>();
                let (chosen, saved) = self.monitor_readings(monitor);
                let order = with_kinds(saved, &kinds);
                let positions = DeviceOrder::by_kind(&order, chosen, moved.as_deref());
                self.arrange_readings(monitor, order, positions, window, cx);
            }
            TaskbarChoice::Metrics(metrics) => {
                let metrics = super::pages::components::metrics_named(&metrics);
                let (chosen, saved) = self.monitor_readings(monitor);
                let order = with_metrics(saved, &metrics);
                let positions = DeviceOrder::saved(saved, chosen);
                self.arrange_readings(monitor, order, positions, window, cx);
            }
            TaskbarChoice::Display(display) => {
                // The monitor leaves the panel behind on the taskbar it was on.
                self.close_tray_panel(cx);
                self.change_monitor(
                    MonitorPatch::Taskbar(crate::settings::TaskbarMonitorPatch {
                        display: Some(display),
                        ..Default::default()
                    }),
                    window,
                    cx,
                );
            }
            TaskbarChoice::Place(place) => {
                // The monitor moves to the opposite side of the taskbar.
                self.close_tray_panel(cx);
                self.change_monitor(
                    MonitorPatch::Taskbar(crate::settings::TaskbarMonitorPatch {
                        place: Some(place),
                        ..Default::default()
                    }),
                    window,
                    cx,
                );
            }
            TaskbarChoice::Adjust => {
                crate::shell::taskbar_adjust(crate::shell::TaskbarAdjust::Start);
            }
            TaskbarChoice::Settings => {
                self.open_editor(monitor, None, window, cx);
            }
            TaskbarChoice::Hide => self.request(
                crate::app_command::AppCommand::SetTaskbarMonitor(
                    crate::settings::TaskbarMonitorPatch {
                        enabled: Some(false),
                        ..Default::default()
                    },
                ),
                Some(Answer::Settings),
                crate::app_command::RequestMeta::default(),
                window,
                cx,
            ),
        }
    }

    /// The desktop monitor's panel in `style` for the components page: its
    /// first two groups, as wide as it is given.
    pub(in crate::frontend) fn desk_preview(
        &self,
        style: DeskStyle,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let desktop = &self.held.settings.desktop_monitor;
        let all = self.preview_gauges(&desktop.metrics);
        let ranges = desk::groups(&all);
        let end = ranges
            .get(1)
            .or(ranges.first())
            .map_or(0, |range| range.end);
        let shown = &all[..end];
        let curves = if style == DeskStyle::Curves {
            shown
                .iter()
                .map(|gauge| desk_curve(&self.charts.timeline, gauge))
                .collect()
        } else {
            Vec::new()
        };
        let p = self.nav.palette;
        let extras = self.build_xbox_extras(false);
        let shown = Drawn {
            gauges: shown,
            curves: &curves,
            style,
            grouping: desktop.grouping,
            spots: None,
            extras: Some(&extras),
            on_select: None,
        };
        div()
            .w_full()
            .rounded(px(6.))
            .overflow_hidden()
            .border_1()
            .border_color(p.stroke_strong)
            .bg(desk::ground(
                DeskLayout::Panel,
                style,
                desktop.grouping,
                &p,
                cx,
            ))
            .text_color(p.ink)
            .text_size(theme::font(13.))
            .line_height(theme::line_height())
            .font_features(theme::tabular())
            .child(desk::panel(&shown, None, &p, window, cx))
            .into_any_element()
    }

    pub(in crate::frontend) fn bar_gap_places(
        &self,
        monitor: &crate::settings::TaskbarMonitor,
        gap: crate::settings::Gap,
        window: &Window,
    ) -> Vec<[f32; 4]> {
        let scale = window.scale_factor();
        let places = crate::shell::taskbar_gaps(
            &self.preview_groups(monitor, &monitor.readings()),
            crate::shell::TaskbarLook::from(monitor),
            &monitor.font,
            scale,
            gap,
        );
        places
            .into_iter()
            .map(|rect| rect.map(|at| at as f32 / scale))
            .collect()
    }

    pub(in crate::frontend) fn bar_picture(
        &self,
        monitor: &crate::settings::TaskbarMonitor,
        cache: &mut BarImage,
        window: &mut Window,
    ) -> Option<(AnyElement, Size<f32>)> {
        let look = crate::shell::TaskbarLook::from(monitor);
        let light = crate::shell::taskbar_light();
        let scale = window.scale_factor();
        let groups = self.preview_groups(monitor, &monitor.readings());
        let drawn = super::charts::hash_of((
            format!("{groups:?}{look:?}"),
            &monitor.font,
            light,
            scale.to_bits(),
        ));
        if cache.drawn != drawn || cache.image.is_none() {
            cache.drop_from(window);
            let picture = (!groups.is_empty())
                .then(|| taskbar_bar_image(&groups, look, &monitor.font, light, scale))
                .flatten();
            *cache = BarImage {
                drawn,
                ..picture.unwrap_or_default()
            };
        }
        let image = cache.image.clone()?;
        let pixels = image.size(0);
        let across = |pixels: i32| pixels as f32 / scale;
        let shown = size(across(pixels.width.0), across(pixels.height.0));
        let picture = img(image)
            .flex_none()
            .w(px(shown.width))
            .h(px(shown.height));
        Some((picture.into_any_element(), shown))
    }

    pub(in crate::frontend) fn page_bar_picture(
        &mut self,
        window: &mut Window,
    ) -> Option<AnyElement> {
        let mut picture = std::mem::take(&mut self.monitors.page_bar);
        let monitor = &self.held.settings.taskbar_monitor;
        let shown = self.bar_picture(monitor, &mut picture, window);
        self.monitors.page_bar = picture;
        shown.map(|(picture, _)| picture)
    }

    /// Renders Alcor's real Desktop Monitor HUD (Standard Bento, Minimal Grid, or
    /// Minimal Strip) for the Components Hero Preview Card and standalone Editor Stage.
    pub(in crate::frontend) fn desk_picture(
        &self,
        look: &DesktopMonitor,
        _extent: Rc<Cell<Option<(f32, f32)>>>,
        staging: Option<desk::Staging>,
        window: &Window,
        cx: &App,
    ) -> DeskPicture {
        let all = self.preview_gauges(&look.metrics);
        let curves: Vec<Curve> = all
            .iter()
            .map(|gauge| desk_curve(&self.charts.timeline, gauge))
            .collect();
        let p = self.nav.palette;
        let mut extras = self.build_xbox_extras(false);
        // Inside the preview card (no OS acrylic blur behind the div), boost simulated
        // frosted opacity and avoid blurry text-shadow on opaque cards so text stays crisp.
        if !extras.pure_transparent {
            extras.opacity = extras.opacity.max(88);
            extras.text_shadow = false;
        }
        let width = desk::panel_width_for(all.len(), Some(&extras));
        let spots = desk::Spots::default();
        desk::stage(staging);
        let shown = Drawn {
            gauges: &all,
            curves: &curves,
            style: look.style,
            grouping: look.grouping,
            spots: Some(spots.clone()),
            extras: Some(&extras),
            on_select: None,
        };
        let panel = desk::panel(&shown, Some(width), &p, window, cx);
        desk::stage(None);
        let ground = desk::ground_with_extras(Some(&extras), &p);
        let border = if extras.pure_transparent {
            hsla(0., 0., 0., 0.)
        } else {
            p.stroke_strong.opacity(0.65)
        };
        let element = div()
            .relative()
            .w(px(width))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(ground)
            .border_1()
            .border_color(border)
            .text_color(p.ink)
            .text_size(theme::font(13.))
            .line_height(theme::line_height())
            .font_features(theme::tabular())
            .child(panel)
            .into_any_element();
        DeskPicture {
            element,
            width,
            spots,
        }
    }

    pub(in crate::frontend) fn desk_blocks(
        &self,
        look: &DesktopMonitor,
    ) -> Vec<alcor_view_logic::desk_blocks::Block> {
        alcor_view_logic::desk_blocks::blocks(&self.preview_gauges(&look.readings()), None, look)
    }

    /// What the tests read of the monitors (`inspectLayout.monitors`).
    pub(in crate::frontend) fn monitors_test_state(&self, cx: &App) -> Value {
        let desk = self.monitors.desk.as_ref().map(|open| {
            let view = open.view.read(cx);
            let (x, y) = crate::shell::desk::position(view.hwnd);
            json!({
                "visible": crate::shell::desk::visible(view.hwnd),
                "placed": view.placed.is_some(),
                "position": [x, y],
                "size": view.placed.map(|(width, height, _)| [width.round(), height.round()]),
                "onScreen": crate::shell::desk::on_screen(view.hwnd),
                "layout": view.settings.layout,
                "style": view.settings.style,
                "grouping": view.settings.grouping,
                "groups": desk::groups(&view.gauges).len(),
                "spots": crate::shell::desk::spot_count(),
                "curves": view.curves.iter().map(Vec::len).collect::<Vec<_>>(),
                "rows": view.gauges.iter().map(|gauge| json!({
                    "metric": gauge.reading.text(),
                    "values": gauge.parts.iter().map(|part| part.text.clone()).collect::<Vec<_>>(),
                    "level": match gauge.level {
                        Level::Normal => "normal",
                        Level::High => "high",
                        Level::Critical => "critical",
                    },
                })).collect::<Vec<_>>(),
            })
        });
        let settings = &self.held.settings;
        let taskbar = &settings.taskbar_monitor;
        let kinds = |order: &[Metric]| {
            arranged(order)
                .iter()
                .map(|kind| kind.key)
                .collect::<Vec<_>>()
        };
        json!({
            "desktop": desk,
            "taskbar": crate::shell::taskbar_monitor_rect(),
            "taskbarStyle": taskbar.style,
            "taskbarSize": String::from(taskbar.size),
            "taskbarRows": taskbar.rows,
            "taskbarColored": taskbar.value_color_mode == crate::settings::ColorMode::Colored,
            "taskbarOpacity": taskbar.opacity,
            "taskbarFormat": taskbar.format,
            // The values it was last given, in its format: a list per
            // reading.
            "taskbarValues": self.monitors.taskbar_values,
            "taskbarNames": taskbar.names,
            "taskbarSwapped": taskbar.swapped,
            // The names it was last given: a label and a parameter's name
            // per value, a list per reading.
            "taskbarLabels": self.monitors.taskbar_labels,
            // The readings it has no room for, by their keys.
            "taskbarCut": crate::shell::taskbar_cut(),
            "taskbarOffsets": taskbar.offsets,
            "taskbarReach": crate::shell::taskbar_reach().map(|reach| json!({
                "side": String::from(reach.side),
                "vertical": reach.vertical,
                "offset": reach.offset,
                "whole": reach.whole,
                "most": reach.most,
            })),
            // What lit up under the pointer as it was last drawn: the key
            // of a block's first reading, or true for the mark; where in
            // its window, and each part (a block's readings' lines and the
            // gaps between them, its tiles or capsules).
            "taskbarLit": crate::shell::taskbar_lit().map(|(target, rect, parts)| json!({
                "target": match target {
                    crate::shell::TaskbarTarget::Reading(key) => json!(key),
                    crate::shell::TaskbarTarget::More => json!(true),
                },
                "rect": rect,
                "parts": parts,
            })),
            // The box asking a reading's name on the taskbar, while open.
            "naming": self.monitors.naming.as_ref().map(|naming| json!({
                "reading": naming.key,
                "title": naming.title,
                "typed": self
                    .overlay
                    .inputs
                    .get("taskbar-name")
                    .map(|input| input.read(cx).value().to_string()),
            })),
            // The kinds of reading as arranged, for each monitor.
            "kinds": {
                "desktop": kinds(&settings.desktop_monitor.order),
                "taskbar": kinds(&taskbar.order),
            },
            "taskbarMetrics": taskbar.metrics,
            // The limits set on the components page, by reading.
            "thresholds": settings.thresholds,
            "taskbarDisplay": taskbar.display,
            "taskbarFont": taskbar.font,
            "taskbarOn": crate::shell::taskbar_monitor_on().map(|(display, fallback)| json!({"display": display, "fallback": fallback})),
            "displays": crate::shell::displays::displays().iter().map(|display| display.key.clone()).collect::<Vec<_>>(),
            "taskbarPanel": self.taskbar_panel_kinds().iter().map(|kind| json!({
                "kind": kind.key,
                "devices": kind.devices.iter().map(|device| json!({
                    "tab": device.tab,
                    "chosen": device.chosen,
                    "options": device.options.iter().map(|option| json!({"key": option.key, "on": option.on, "cut": option.cut})).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Gauge, Level, Part, curves_visually_equal, gauges_visually_equal, release_page_previews,
    };
    use crate::settings::{DeskLayout, DeskStyle, Reading};
    use gpui_kit::gpui::{RenderImage, Styled, px};
    use gpui_test::{AppContext, Context, IntoElement, Render, TestAppContext, Window, img};
    use std::sync::Arc;

    struct PreviewTile(Arc<RenderImage>);
    impl Render for PreviewTile {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            img(self.0.clone()).w(px(8.)).h(px(8.))
        }
    }

    fn sample_gauge(reading: &str, text: &str, fraction: Option<f64>) -> Gauge {
        Gauge {
            reading: Reading::parse(reading).unwrap(),
            name: reading.to_uppercase(),
            device: String::new(),
            short: reading.to_uppercase(),
            caption: reading.to_uppercase(),
            turned: false,
            parts: vec![Part {
                mark: String::new(),
                text: text.into(),
                widest: "100%".into(),
                value: None,
                unit: None,
                quiet: false,
            }],
            fraction,
            bar: fraction.is_some(),
            level: Level::Normal,
            tone: None,
            battery_tone: None,
            value: None,
            bounds: None,
            trend: None,
            pair: None,
        }
    }

    #[test]
    fn subpixel_fraction_jitter_does_not_invalidate_desktop_monitor() {
        let a = vec![
            sample_gauge("cpu", "42%", Some(0.420_00)),
            sample_gauge("cpuClock", "4.20 GHz", Some(0.700_00)),
        ];
        let b = vec![
            sample_gauge("cpu", "42%", Some(0.420_18)),
            sample_gauge("cpuClock", "4.20 GHz", Some(0.700_12)),
        ];
        assert!(gauges_visually_equal(
            &a,
            &b,
            DeskLayout::Panel,
            DeskStyle::List
        ));
        assert!(gauges_visually_equal(
            &a,
            &b,
            DeskLayout::Panel,
            DeskStyle::Gauges
        ));
        assert!(gauges_visually_equal(
            &a,
            &b,
            DeskLayout::Strip,
            DeskStyle::List
        ));

        // A real bar movement triggers a repaint in bar/ring styles, while
        // `DeskStyle::Curves` ignores `fraction` unless text or curves changed.
        let c = vec![
            sample_gauge("cpu", "42%", Some(0.424_5)),
            sample_gauge("cpuClock", "4.20 GHz", Some(0.700_0)),
        ];
        assert!(!gauges_visually_equal(
            &a,
            &c,
            DeskLayout::Panel,
            DeskStyle::List
        ));
        assert!(gauges_visually_equal(
            &a,
            &c,
            DeskLayout::Panel,
            DeskStyle::Curves
        ));

        let curve_a = vec![vec![vec![0.250_0, 0.500_0]]];
        let curve_b = vec![vec![vec![0.250_3, 0.500_2]]];
        let curve_c = vec![vec![vec![0.250_0, 0.512_0]]];
        assert!(curves_visually_equal(
            &curve_a,
            &curve_b,
            DeskLayout::Panel,
            DeskStyle::Curves
        ));
        assert!(!curves_visually_equal(
            &curve_a,
            &curve_c,
            DeskLayout::Panel,
            DeskStyle::Curves
        ));
    }

    #[test]
    fn releasing_page_previews_inside_main_window_update_drops_atlas_tiles() {
        let mut cx = TestAppContext::single();
        let buffer = image::RgbaImage::from_pixel(4, 4, image::Rgba([64, 128, 192, 255]));
        let tile = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        let window = cx.add_window(|_, _| PreviewTile(tile.clone()));
        cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.has_image_atlas_entry(&tile));
        })
        .unwrap();

        let mut page_previews = vec![Some(tile.clone())];
        cx.update_window(window.into(), |_, window, cx| {
            let handle = window.window_handle();
            // Without `&mut Window`, a leased main window cannot be updated via handle;
            // `page_previews` must NOT be taken prematurely and orphaned in the atlas.
            release_page_previews(&mut page_previews, Some(handle), None, cx);
            assert_eq!(page_previews.len(), 1);
            assert!(window.has_image_atlas_entry(&tile));

            // Passing `Some(window)` inside the main window callback drops the atlas tile
            // and clears `page_previews`.
            release_page_previews(&mut page_previews, Some(handle), Some(window), cx);
            assert!(page_previews.is_empty());
            assert!(!window.has_image_atlas_entry(&tile));
        })
        .unwrap();
    }
}
