//! The desktop monitor's window, as the system sees it: never activated by
//! a click, dragged by any point unless locked and never past its
//! display's work area, a double click showing
//! Alcor and a right click opening its menu; above other windows or among
//! them, translucent or not, and passing clicks through when asked. The
//! interface draws its content (`frontend::monitors`).
//!
//! The pointer is handled here, before GPUI sees it: a drag moves the window
//! by the pointer's travel on the screen, which stays right however fast the
//! pointer goes, and the menu runs its own message loop outside GPUI's event
//! handling, as the tray's menu does. Resting on a group of readings opens
//! the card of its device beside the window (`hover`).
mod hover;

pub(crate) use hover::{Placed, Spot, hovered, set_spots, shown_rect, spot, spot_count};

use super::{RUNTIME, show_main, wide};
use crate::settings::{ChartDock, DeskLayout, DesktopMonitor};
use alcor_core::tr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// The window cannot be dragged or resized.
static LOCKED: AtomicBool = AtomicBool::new(false);
/// Layout Edit Mode: temporarily overrides lock & click-through so user can freely resize,
/// drag divider, adjust spacing, and dock the curve zone to any side.
static EDIT_MODE: AtomicBool = AtomicBool::new(false);
/// Last layered alpha applied to the desktop monitor window (`0` when unset).
static APPLIED_ALPHA: AtomicU8 = AtomicU8::new(0);
/// Cached DWM backdrop bitmask (`0` = unset, bit 0 = dark, bit 1 = pure_transparent, bit 7 = set).
static APPLIED_BACKDROP: AtomicU8 = AtomicU8::new(0);
/// Current numbers-zone ratio percentage & layout hints cached from frontend render.
static LEFT_RATIO_PCT: AtomicU8 = AtomicU8::new(42);
static LIVE_WIDTH_LOGICAL_X10: AtomicU32 = AtomicU32::new(0);
static LIVE_HEIGHT_LOGICAL_X10: AtomicU32 = AtomicU32::new(0);
static CHART_DOCK: AtomicU8 = AtomicU8::new(1); // ChartDock::Right
static SECTION_GAP: AtomicU8 = AtomicU8::new(8);
/// Active drop-zone preview while dragging the curve module handle in Edit Mode (0 = none, 1..4 = ChartDock).
static DRAG_DOCK_TARGET: AtomicU8 = AtomicU8::new(0);
/// Suppresses recursive click replay inside `WM_LBUTTONUP`.
static REPLAYING_CLICK: AtomicBool = AtomicBool::new(false);
/// Last throttled settings emit timestamp during active drag (~60fps).
static LAST_DRAG_EMIT: Mutex<Option<Instant>> = Mutex::new(None);
/// Last click timestamp + kind for double-click reset on divider / resize edges.
static LAST_EDIT_CLICK: Mutex<Option<(Instant, DragKind)>> = Mutex::new(None);

pub(crate) fn is_edit_mode() -> bool {
    EDIT_MODE.load(Ordering::Acquire)
}

pub(crate) fn set_edit_mode(on: bool) {
    let prev = EDIT_MODE.swap(on, Ordering::AcqRel);
    if !on {
        DRAG_DOCK_TARGET.store(0, Ordering::Release);
    }
    if prev != on {
        if let Some(app) = RUNTIME.host.get() {
            app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
        }
    }
}

pub(crate) fn drag_dock_target() -> Option<ChartDock> {
    match DRAG_DOCK_TARGET.load(Ordering::Acquire) {
        1 => Some(ChartDock::Right),
        2 => Some(ChartDock::Left),
        3 => Some(ChartDock::Top),
        4 => Some(ChartDock::Bottom),
        _ => None,
    }
}

pub(crate) fn set_layout_metrics(
    left_ratio_pct: u8,
    width_logical: f32,
    height_logical: f32,
    chart_dock: ChartDock,
    section_gap: u8,
) {
    LEFT_RATIO_PCT.store(left_ratio_pct.clamp(30, 70), Ordering::Release);
    LIVE_WIDTH_LOGICAL_X10.store(
        (width_logical * 10.0).round().max(0.0) as u32,
        Ordering::Release,
    );
    LIVE_HEIGHT_LOGICAL_X10.store(
        (height_logical * 10.0).round().max(0.0) as u32,
        Ordering::Release,
    );
    CHART_DOCK.store(chart_dock.as_u8(), Ordering::Release);
    SECTION_GAP.store(section_gap.min(24), Ordering::Release);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragKind {
    Move,
    Split,
    DockChart,
    ResizeLeft,
    ResizeRight,
    ResizeTop,
    ResizeBottom,
    ResizeTopLeft,
    ResizeTopRight,
    ResizeBottomLeft,
    ResizeBottomRight,
}

impl DragKind {
    fn is_resize(self) -> bool {
        matches!(
            self,
            Self::ResizeLeft
                | Self::ResizeRight
                | Self::ResizeTop
                | Self::ResizeBottom
                | Self::ResizeTopLeft
                | Self::ResizeTopRight
                | Self::ResizeBottomLeft
                | Self::ResizeBottomRight
        )
    }
}

#[derive(Clone, Copy)]
struct Press {
    pointer: POINT,
    origin: POINT,
    start_w: i32,
    start_h: i32,
    start_ratio: u8,
    kind: DragKind,
    moved: bool,
    down_w: usize,
    down_l: isize,
}

/// A press on the window: where the pointer and the window's client area
/// were (screen pixels), and whether it has moved/resized the window yet.
static PRESS: Mutex<Option<Press>> = Mutex::new(None);
/// When the last click without a drag ended, for a double click.
#[allow(dead_code)]
static CLICKED: Mutex<Option<Instant>> = Mutex::new(None);

fn snap_ratio(raw: f32) -> u8 {
    let clamped = raw.clamp(30.0, 70.0);
    for anchor in [40.0f32, 50.0, 60.0] {
        if (clamped - anchor).abs() <= 1.8 {
            return anchor as u8;
        }
    }
    clamped.round() as u8
}

fn hit_drag_kind(hwnd: HWND, local_x: i32, local_y: i32) -> DragKind {
    if !EDIT_MODE.load(Ordering::Acquire) {
        return DragKind::Move;
    }
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let w = client.right.max(1);
    let h = client.bottom.max(1);
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let s = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
    let corner = (14.0 * s).round() as i32;
    let edge = (9.0 * s).round() as i32;
    let header_h = (32.0 * s).round() as i32;

    let near_l = local_x <= edge;
    let near_r = local_x >= w - edge;
    let near_t = local_y <= edge;
    let near_b = local_y >= h - edge;

    if local_x <= corner && local_y <= corner {
        return DragKind::ResizeTopLeft;
    }
    if local_x >= w - corner && local_y <= corner {
        return DragKind::ResizeTopRight;
    }
    if local_x <= corner && local_y >= h - corner {
        return DragKind::ResizeBottomLeft;
    }
    if local_x >= w - corner && local_y >= h - corner {
        return DragKind::ResizeBottomRight;
    }
    if near_l {
        return DragKind::ResizeLeft;
    }
    if near_r {
        return DragKind::ResizeRight;
    }
    if near_t {
        return DragKind::ResizeTop;
    }
    if near_b {
        return DragKind::ResizeBottom;
    }

    // Reserve top edit toolbar for GPUI buttons ("完成拼装", gap/dock pills) & window move.
    if local_y <= header_h {
        return DragKind::Move;
    }

    let dock = ChartDock::from_u8(CHART_DOCK.load(Ordering::Acquire));
    let ratio = LEFT_RATIO_PCT.load(Ordering::Acquire) as f32 / 100.0;
    let split_hit = ((SECTION_GAP.load(Ordering::Acquire) as f32 * 0.5 + 6.0) * s).round() as i32;
    let body_y = local_y - header_h;
    let body_h = (h - header_h).max(1);

    match dock {
        ChartDock::Right => {
            let split_x = (w as f32 * ratio).round() as i32;
            if (local_x - split_x).abs() <= split_hit {
                return DragKind::Split;
            }
            // Top grip strip of the Curve zone allows dragging it to dock Left/Right/Top/Bottom.
            if local_x > split_x + split_hit && body_y <= (28.0 * s).round() as i32 {
                return DragKind::DockChart;
            }
        }
        ChartDock::Left => {
            let split_x = (w as f32 * (1.0 - ratio)).round() as i32;
            if (local_x - split_x).abs() <= split_hit {
                return DragKind::Split;
            }
            if local_x < split_x - split_hit && body_y <= (28.0 * s).round() as i32 {
                return DragKind::DockChart;
            }
        }
        ChartDock::Bottom => {
            let split_y = header_h + (body_h as f32 * ratio).round() as i32;
            if (local_y - split_y).abs() <= split_hit {
                return DragKind::Split;
            }
            if local_y > split_y + split_hit && local_y <= split_y + split_hit + (28.0 * s).round() as i32 {
                return DragKind::DockChart;
            }
        }
        ChartDock::Top => {
            let split_y = header_h + (body_h as f32 * (1.0 - ratio)).round() as i32;
            if (local_y - split_y).abs() <= split_hit {
                return DragKind::Split;
            }
            if local_y < split_y - split_hit && body_y <= (28.0 * s).round() as i32 {
                return DragKind::DockChart;
            }
        }
        ChartDock::Off => {}
    }

    DragKind::Move
}

fn should_emit_drag_frame() -> bool {
    let mut guard = LAST_DRAG_EMIT.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if guard.is_none_or(|prev| now.duration_since(prev).as_millis() >= 16) {
        *guard = Some(now);
        true
    } else {
        false
    }
}

fn compute_drop_dock(hwnd: HWND, screen_pt: POINT) -> ChartDock {
    let origin = client_origin(hwnd);
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let w = client.right.max(1) as f32;
    let h = client.bottom.max(1) as f32;
    let nx = ((screen_pt.x - origin.x) as f32 / w) - 0.5;
    let ny = ((screen_pt.y - origin.y) as f32 / h) - 0.5;
    if nx.abs() >= ny.abs() {
        if nx < 0.0 {
            ChartDock::Left
        } else {
            ChartDock::Right
        }
    } else if ny < 0.0 {
        ChartDock::Top
    } else {
        ChartDock::Bottom
    }
}

/// How far the pointer travels before a press becomes a drag.
fn drag_threshold() -> (i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_CXDRAG).max(1),
            GetSystemMetrics(SM_CYDRAG).max(1),
        )
    }
}

fn cursor() -> POINT {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    point
}

/// The client area's top-left corner on the screen.
fn client_origin(hwnd: HWND) -> POINT {
    let mut origin = POINT::default();
    let _ = unsafe { ClientToScreen(hwnd, &mut origin) };
    origin
}

fn emit(event: crate::native_runtime::DesktopMonitorEvent) {
    if let Some(app) = RUNTIME.host.get() {
        app.emit(crate::native_runtime::HostEvent::DesktopMonitor(event));
    }
}

/// Handles the pointer, rounded corners and activation of the monitor's window before GPUI.
pub(crate) fn install(window: &gpui_kit::gpui::Window) -> super::WindowHandle {
    let hwnd = super::hwnd_of(window);
    APPLIED_ALPHA.store(0, Ordering::Relaxed);
    APPLIED_BACKDROP.store(0, Ordering::Relaxed);
    super::round_corners(hwnd);
    unsafe {
        use windows::Win32::Graphics::Dwm::{
            DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
        };
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            std::mem::size_of_val(&dark) as u32,
        );
        let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        );
        let _ = SetWindowSubclass(hwnd, Some(procedure), 0x44_534B, 0);
    }
    hover::installed(hwnd);
    super::WindowHandle(hwnd)
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if super::ignores_pointer(message) {
        return super::ignored_pointer(message);
    }
    match message {
        // Clicks leave the active window active.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            if !LOCKED.load(Ordering::Relaxed) || EDIT_MODE.load(Ordering::Acquire) {
                let pt = cursor();
                let client_tl = client_origin(hwnd);
                let kind = hit_drag_kind(hwnd, pt.x - client_tl.x, pt.y - client_tl.y);
                let dock = ChartDock::from_u8(CHART_DOCK.load(Ordering::Acquire));
                let idc = match kind {
                    DragKind::ResizeTopLeft | DragKind::ResizeBottomRight => Some(IDC_SIZENWSE),
                    DragKind::ResizeTopRight | DragKind::ResizeBottomLeft => Some(IDC_SIZENESW),
                    DragKind::ResizeLeft | DragKind::ResizeRight => Some(IDC_SIZEWE),
                    DragKind::ResizeTop | DragKind::ResizeBottom => Some(IDC_SIZENS),
                    DragKind::Split => Some(if dock.is_vertical_split() {
                        IDC_SIZENS
                    } else {
                        IDC_SIZEWE
                    }),
                    DragKind::DockChart => Some(IDC_SIZEALL),
                    DragKind::Move => None,
                };
                if let Some(cur_id) = idc {
                    unsafe {
                        if let Ok(hcur) = LoadCursorW(None, cur_id) {
                            SetCursor(Some(hcur));
                            return LRESULT(1);
                        }
                    }
                }
            }
        }
        WM_LBUTTONDOWN => {
            if REPLAYING_CLICK.load(Ordering::Acquire) {
                return unsafe { DefSubclassProc(hwnd, message, w, l) };
            }
            hover::pressed();
            if !LOCKED.load(Ordering::Relaxed) {
                let pt = cursor();
                let origin = client_origin(hwnd);
                let mut client = RECT::default();
                let _ = unsafe { GetClientRect(hwnd, &mut client) };
                let kind = hit_drag_kind(hwnd, pt.x - origin.x, pt.y - origin.y);
                *PRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Press {
                    pointer: pt,
                    origin,
                    start_w: client.right.max(200),
                    start_h: client.bottom.max(120),
                    start_ratio: LEFT_RATIO_PCT.load(Ordering::Acquire),
                    kind,
                    moved: false,
                    down_w: w.0,
                    down_l: l.0,
                });
                unsafe { SetCapture(hwnd) };
                // Do NOT forward yet so GPUI does not steal capture mid-drag;
                // if released without drag, WM_LBUTTONUP replays click cleanly to GPUI!
                return LRESULT(0);
            }
            return unsafe { DefSubclassProc(hwnd, message, w, l) };
        }
        // Without a press, pass move to GPUI without triggering Alcor's legacy hover card.
        WM_MOUSEMOVE if PRESS.lock().unwrap_or_else(|e| e.into_inner()).is_none() => {
            return unsafe { DefSubclassProc(hwnd, message, w, l) };
        }
        WM_MOUSEMOVE => {
            let press_opt = *PRESS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut press) = press_opt
                && !LOCKED.load(Ordering::Relaxed)
            {
                let now = cursor();
                let (dx, dy) = (now.x - press.pointer.x, now.y - press.pointer.y);
                let (tx, ty) = drag_threshold();
                if press.moved || dx.abs() >= tx || dy.abs() >= ty {
                    press.moved = true;
                    *PRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(press);
                    let dpi = unsafe { GetDpiForWindow(hwnd) };
                    let s = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
                    match press.kind {
                        DragKind::Move => {
                            let mut client = RECT::default();
                            let _ = unsafe { GetClientRect(hwnd, &mut client) };
                            let (x, y) = inside(
                                press.origin.x + dx,
                                press.origin.y + dy,
                                client.right,
                                client.bottom,
                                work_area(now.x, now.y),
                            );
                            move_client(hwnd, x, y);
                        }
                        DragKind::DockChart => {
                            let target = compute_drop_dock(hwnd, now);
                            let raw = target.as_u8();
                            if DRAG_DOCK_TARGET.swap(raw, Ordering::AcqRel) != raw {
                                if let Some(app) = RUNTIME.host.get() {
                                    app.emit(
                                        crate::native_runtime::HostEvent::AlcorSettingsChanged,
                                    );
                                }
                            }
                        }
                        DragKind::Split => {
                            let dock = ChartDock::from_u8(CHART_DOCK.load(Ordering::Acquire));
                            let delta_pct = match dock {
                                ChartDock::Right => (dx as f32 / press.start_w.max(1) as f32) * 100.0,
                                ChartDock::Left => (-dx as f32 / press.start_w.max(1) as f32) * 100.0,
                                ChartDock::Bottom => (dy as f32 / press.start_h.max(1) as f32) * 100.0,
                                ChartDock::Top => (-dy as f32 / press.start_h.max(1) as f32) * 100.0,
                                ChartDock::Off => 0.0,
                            };
                            let next_ratio = snap_ratio(press.start_ratio as f32 + delta_pct);
                            if next_ratio != LEFT_RATIO_PCT.load(Ordering::Acquire) {
                                LEFT_RATIO_PCT.store(next_ratio, Ordering::Release);
                                if let Some(app) = RUNTIME.host.get() {
                                    let _ = app.settings().change(move |st| {
                                        st.alcor.desktop_left_ratio_pct = next_ratio;
                                    });
                                    if should_emit_drag_frame() {
                                        app.emit(
                                            crate::native_runtime::HostEvent::AlcorSettingsChanged,
                                        );
                                    }
                                }
                            }
                        }
                        kind if kind.is_resize() => {
                            let min_w = (260.0 * s).round() as i32;
                            let max_w = (1160.0 * s).round() as i32;
                            let min_h = (150.0 * s).round() as i32;
                            let max_h = (920.0 * s).round() as i32;
                            let affects_l = matches!(
                                kind,
                                DragKind::ResizeLeft
                                    | DragKind::ResizeTopLeft
                                    | DragKind::ResizeBottomLeft
                            );
                            let affects_r = matches!(
                                kind,
                                DragKind::ResizeRight
                                    | DragKind::ResizeTopRight
                                    | DragKind::ResizeBottomRight
                            );
                            let affects_t = matches!(
                                kind,
                                DragKind::ResizeTop
                                    | DragKind::ResizeTopLeft
                                    | DragKind::ResizeTopRight
                            );
                            let affects_b = matches!(
                                kind,
                                DragKind::ResizeBottom
                                    | DragKind::ResizeBottomLeft
                                    | DragKind::ResizeBottomRight
                            );

                            let mut new_x = press.origin.x;
                            let mut new_y = press.origin.y;
                            let mut new_w = press.start_w;
                            let mut new_h = press.start_h;

                            if affects_r {
                                new_w = (press.start_w + dx).clamp(min_w, max_w);
                            } else if affects_l {
                                new_w = (press.start_w - dx).clamp(min_w, max_w);
                                new_x = press.origin.x + (press.start_w - new_w);
                            }
                            if affects_b {
                                new_h = (press.start_h + dy).clamp(min_h, max_h);
                            } else if affects_t {
                                new_h = (press.start_h - dy).clamp(min_h, max_h);
                                new_y = press.origin.y + (press.start_h - new_h);
                            }

                            let mut frame = RECT::default();
                            let _ = unsafe { GetWindowRect(hwnd, &mut frame) };
                            let cur_origin = client_origin(hwnd);
                            let fx = frame.left + new_x - cur_origin.x;
                            let fy = frame.top + new_y - cur_origin.y;
                            let _ = unsafe {
                                SetWindowPos(
                                    hwnd,
                                    None,
                                    fx,
                                    fy,
                                    new_w,
                                    new_h,
                                    SWP_NOZORDER | SWP_NOACTIVATE,
                                )
                            };
                            let w_log = (new_w as f32 / s).clamp(260.0, 1160.0);
                            let h_log = (new_h as f32 / s).clamp(150.0, 920.0);
                            let set_w = affects_l || affects_r;
                            let set_h = affects_t || affects_b;
                            if let Some(app) = RUNTIME.host.get() {
                                let _ = app.settings().change(move |st| {
                                    if set_w {
                                        st.alcor.desktop_custom_width = Some(w_log);
                                    }
                                    if set_h {
                                        st.alcor.desktop_custom_height = Some(h_log);
                                    }
                                });
                                if should_emit_drag_frame() {
                                    app.emit(
                                        crate::native_runtime::HostEvent::AlcorSettingsChanged,
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
                return LRESULT(0);
            }
        }
        WM_LBUTTONUP => {
            if REPLAYING_CLICK.load(Ordering::Acquire) {
                return unsafe { DefSubclassProc(hwnd, message, w, l) };
            }
            let press = PRESS.lock().unwrap().take();
            unsafe {
                let _ = ReleaseCapture();
            }
            match press {
                Some(press) if press.moved => {
                    if press.kind == DragKind::DockChart {
                        let target = DRAG_DOCK_TARGET.swap(0, Ordering::AcqRel);
                        if target != 0 {
                            let dock = ChartDock::from_u8(target);
                            if let Some(app) = RUNTIME.host.get() {
                                let unsaved = app.settings().change(move |st| {
                                    st.alcor.desktop_chart_dock = dock;
                                    st.alcor.desktop_show_chart = dock.is_enabled();
                                });
                                let _ = app.settings().save(&unsaved);
                                app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                            }
                        }
                    } else if press.kind == DragKind::Move {
                        let origin = client_origin(hwnd);
                        emit(crate::native_runtime::DesktopMonitorEvent::Moved([
                            origin.x, origin.y,
                        ]));
                    } else if let Some(app) = RUNTIME.host.get() {
                        // Persist final size/ratio and save moved origin if top/left edge shifted it.
                        if matches!(
                            press.kind,
                            DragKind::ResizeLeft
                                | DragKind::ResizeTop
                                | DragKind::ResizeTopLeft
                                | DragKind::ResizeTopRight
                                | DragKind::ResizeBottomLeft
                        ) {
                            let origin = client_origin(hwnd);
                            emit(crate::native_runtime::DesktopMonitorEvent::Moved([
                                origin.x, origin.y,
                            ]));
                        }
                        let unsaved = app.settings().change(|_| {});
                        let _ = app.settings().save(&unsaved);
                        app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                    }
                    return LRESULT(0);
                }
                Some(press) => {
                    // Double-click shortcut in Edit Mode: divider resets ratio, edge/corner resets auto size.
                    if EDIT_MODE.load(Ordering::Acquire)
                        && (press.kind == DragKind::Split || press.kind.is_resize())
                    {
                        let now = Instant::now();
                        let mut last = LAST_EDIT_CLICK.lock().unwrap_or_else(|e| e.into_inner());
                        let is_dbl = last.is_some_and(|(t, k)| {
                            now.duration_since(t).as_millis() <= 450
                                && ((k == DragKind::Split && press.kind == DragKind::Split)
                                    || (k.is_resize() && press.kind.is_resize()))
                        });
                        if is_dbl {
                            *last = None;
                            if let Some(app) = RUNTIME.host.get() {
                                let is_split = press.kind == DragKind::Split;
                                let unsaved = app.settings().change(move |st| {
                                    if is_split {
                                        st.alcor.desktop_left_ratio_pct = 42;
                                    } else {
                                        st.alcor.desktop_custom_width = None;
                                        st.alcor.desktop_custom_height = None;
                                    }
                                });
                                let _ = app.settings().save(&unsaved);
                                app.emit(crate::native_runtime::HostEvent::AlcorSettingsChanged);
                            }
                            return LRESULT(0);
                        }
                        *last = Some((now, press.kind));
                        return LRESULT(0);
                    }
                    // Genuine click (not a drag): replay down+up to GPUI so metric row switching & Edit Mode buttons work!
                    REPLAYING_CLICK.store(true, Ordering::Release);
                    unsafe {
                        let _ = DefSubclassProc(
                            hwnd,
                            WM_LBUTTONDOWN,
                            WPARAM(press.down_w),
                            LPARAM(press.down_l),
                        );
                        let _ = DefSubclassProc(hwnd, WM_LBUTTONUP, w, l);
                    }
                    REPLAYING_CLICK.store(false, Ordering::Release);
                    return LRESULT(0);
                }
                None => {
                    return unsafe { DefSubclassProc(hwnd, message, w, l) };
                }
            }
        }
        WM_CAPTURECHANGED => {
            // Lost to another window mid-drag: where it got to stays.
            if let Some(press) = PRESS.lock().unwrap().take()
                && press.moved
            {
                let origin = client_origin(hwnd);
                emit(crate::native_runtime::DesktopMonitorEvent::Moved([
                    origin.x, origin.y,
                ]));
            }
        }
        WM_RBUTTONDOWN => {
            hover::pressed();
            return LRESULT(0);
        }
        WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK => return LRESULT(0),
        // Desktop monitor does NOT pop up legacy hover cards on mouse hover.
        windows::Win32::UI::Controls::WM_MOUSELEAVE => {}
        windows::Win32::UI::Controls::WM_MOUSEHOVER => {
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            menu(hwnd);
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE => {
            super::displays::forget();
            let origin = client_origin(hwnd);
            if origin.x > -16_000 && origin.y > -16_000 {
                let mut client = RECT::default();
                let _ = unsafe { GetClientRect(hwnd, &mut client) };
                if client.right > 0 && client.bottom > 0 {
                    let work = work_area(origin.x + client.right / 2, origin.y);
                    let (x, y) = inside(origin.x, origin.y, client.right, client.bottom, work);
                    if (x, y) != (origin.x, origin.y) {
                        move_client(hwnd, x, y);
                    }
                }
            }
        }
        WM_NCDESTROY => {
            *PRESS.lock().unwrap() = None;
            *CLICKED.lock().unwrap() = None;
            hover::destroyed(hwnd);
            APPLIED_ALPHA.store(0, Ordering::Relaxed);
            APPLIED_BACKDROP.store(0, Ordering::Relaxed);
            let result = unsafe { DefSubclassProc(hwnd, message, w, l) };
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(procedure), 0x44_534B);
            }
            crate::memory_pressure::decommit_unused_heaps();
            return result;
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

/// Moves the window so that its client area's top-left corner is at (x, y).
fn move_client(hwnd: HWND, x: i32, y: i32) {
    let origin = client_origin(hwnd);
    let mut frame = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut frame) };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            frame.left + x - origin.x,
            frame.top + y - origin.y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// The monitor's menu at the pointer. Showing Alcor happens here; the
/// interface changes the settings for the other items.
fn menu(hwnd: HWND) {
    let Some(app) = RUNTIME.host.get() else {
        return;
    };
    let monitor = app.settings().get().desktop_monitor;
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        // How it looks: a panel in one of its styles, or a strip.
        let Ok(looks) = CreatePopupMenu() else {
            let _ = DestroyMenu(menu);
            return;
        };
        let look_items = [
            (10, tr!("components.desktop.menu.list"), MF_STRING),
            (11, tr!("components.desktop.menu.curves"), MF_STRING),
            (12, tr!("components.desktop.menu.gauges"), MF_STRING),
            (0, String::new(), MF_SEPARATOR),
            (13, tr!("components.desktop.menu.strip"), MF_STRING),
        ];
        let look_texts: Vec<Vec<u16>> = look_items.iter().map(|(_, text, _)| wide(text)).collect();
        for ((id, _, flags), text) in look_items.iter().zip(&look_texts) {
            let text = if *flags == MF_SEPARATOR {
                PCWSTR::null()
            } else {
                PCWSTR(text.as_ptr())
            };
            let _ = AppendMenuW(looks, *flags, *id, text);
        }
        let chosen = match (monitor.layout, monitor.style) {
            (DeskLayout::Strip, _) => 13,
            (DeskLayout::Panel, DeskStyle::List) => 10,
            (DeskLayout::Panel, DeskStyle::Curves) => 11,
            (DeskLayout::Panel, DeskStyle::Gauges) => 12,
        };
        let _ = CheckMenuRadioItem(looks, 10, 13, chosen, MF_BYCOMMAND.0);
        let items = [
            (1, tr!("components.desktop.menu.open"), MF_STRING),
            (0, String::new(), MF_SEPARATOR),
            (
                looks.0 as usize,
                tr!("components.desktop.menu.look"),
                MF_POPUP,
            ),
            (
                2,
                tr!("components.desktop.menu.topmost"),
                MF_STRING | check(monitor.topmost),
            ),
            (
                3,
                tr!("components.desktop.menu.locked"),
                MF_STRING | check(monitor.locked),
            ),
            (0, String::new(), MF_SEPARATOR),
            (4, tr!("components.desktop.menu.settings"), MF_STRING),
            (5, tr!("components.desktop.menu.hide"), MF_STRING),
        ];
        let texts: Vec<Vec<u16>> = items.iter().map(|(_, text, _)| wide(text)).collect();
        for ((id, _, flags), text) in items.iter().zip(&texts) {
            let text = if *flags == MF_SEPARATOR {
                PCWSTR::null()
            } else {
                PCWSTR(text.as_ptr())
            };
            let _ = AppendMenuW(menu, *flags, *id, text);
        }
        let point = cursor();
        let _ = SetForegroundWindow(hwnd);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        use crate::native_runtime::DeskMenuAction;
        use alcor_app::settings::DeskStyle;
        let item = match selected {
            1 => {
                show_main(app);
                return;
            }
            2 => DeskMenuAction::Topmost,
            3 => DeskMenuAction::Locked,
            4 => DeskMenuAction::Settings,
            5 => DeskMenuAction::Hide,
            10 => DeskMenuAction::LookPanel(DeskStyle::List),
            11 => DeskMenuAction::LookPanel(DeskStyle::Curves),
            12 => DeskMenuAction::LookPanel(DeskStyle::Gauges),
            13 => DeskMenuAction::LookStrip,
            _ => return,
        };
        emit(crate::native_runtime::DesktopMonitorEvent::Menu(item));
    }
}

/// Where the monitor opens, physical pixels: where it was left, if that is
/// still on a display, or else `margin` inside the top-right corner of the
/// primary display's work area. `width` and `height` are its client size.
pub fn origin(position: Option<[i32; 2]>, width: i32, height: i32, margin: i32) -> (i32, i32) {
    if let Some([x, y]) = position {
        let rect = RECT {
            left: x,
            top: y,
            right: x + width.max(1),
            bottom: y + height.max(1),
        };
        if !unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_invalid() {
            return (x, y);
        }
    }
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    (info.rcWork.right - width - margin, info.rcWork.top + margin)
}

/// The work area of the display nearest (x, y), physical pixels.
fn work_area(x: i32, y: i32) -> RECT {
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    monitor_work(monitor)
}

/// A display's full monitor area (including taskbar), physical pixels:
/// allows placing the desktop monitor over the taskbar while keeping it strictly inside the display.
fn monitor_work(monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    info.rcMonitor
}

/// The width of the work area of the display at `at`, or the primary
/// display's, physical pixels.
pub fn work_width(at: Option<(i32, i32)>) -> i32 {
    let work = match at {
        Some((x, y)) => work_area(x, y),
        None => {
            monitor_work(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) })
        }
    };
    work.right - work.left
}

/// A client area of `width` × `height` at (x, y) moved the least to lie
/// inside `work`; at its top-left corner when it is larger.
pub fn inside(x: i32, y: i32, width: i32, height: i32, work: RECT) -> (i32, i32) {
    (
        x.min(work.right - width).max(work.left),
        y.min(work.bottom - height).max(work.top),
    )
}

/// Where a window at (x, y) goes as its client area turns from
/// `old_width` wide to `width` × `height`: it keeps its right edge when
/// its middle is on the right half of its display, its left edge
/// otherwise, and stays inside that display's work area.
pub fn resized(x: i32, y: i32, old_width: i32, width: i32, height: i32) -> (i32, i32) {
    let work = work_area(x + old_width / 2, y);
    inside(kept(x, old_width, width, work), y, width, height, work)
}

/// The left edge of a window `old_width` wide at `x` that turns `width`
/// wide, its right edge kept on the right half of `work`.
pub fn kept(x: i32, old_width: i32, width: i32, work: RECT) -> i32 {
    if x + old_width / 2 > work.left + (work.right - work.left) / 2 {
        x + old_width - width
    } else {
        x
    }
}

/// The window's client area lies inside its display's work area.
pub(crate) fn on_screen(window: super::WindowHandle) -> bool {
    let hwnd = window.0;
    let work = monitor_work(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) });
    let origin = client_origin(hwnd);
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    origin.x >= work.left
        && origin.y >= work.top
        && origin.x + client.right <= work.right
        && origin.y + client.bottom <= work.bottom
}

/// Gives the window a client area of `width` × `height` at (x, y) and the
/// monitor's settings, and shows it without activating it.
pub(crate) fn show(
    window: super::WindowHandle,
    monitor: &DesktopMonitor,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    let hwnd = window.0;
    let edit_mode = EDIT_MODE.load(Ordering::Acquire);
    LOCKED.store(if edit_mode { false } else { monitor.locked }, Ordering::Relaxed);
    let alpha = 255u8;
    let (backdrop_is_dark, pure_transparent) = RUNTIME
        .host
        .get()
        .map(|app| {
            let s = app.settings().get();
            let dark = match s.alcor.desktop_bg_theme.as_str() {
                "dark" => true,
                "light" => false,
                _ => super::dark(s.theme),
            };
            (dark, s.alcor.desktop_transparent)
        })
        .unwrap_or((true, false));
    unsafe {
        use windows::Win32::Graphics::Dwm::{
            DWM_BB_ENABLE, DWM_BLURBEHIND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
            DWMNCRP_DISABLED, DWMNCRP_ENABLED, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
            DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
            DwmEnableBlurBehindWindow, DwmSetWindowAttribute,
        };
        let backdrop_key: u8 = 0x80
            | if backdrop_is_dark { 0x01 } else { 0 }
            | if pure_transparent { 0x02 } else { 0 };
        if APPLIED_BACKDROP.swap(backdrop_key, Ordering::AcqRel) != backdrop_key {
            let dark_val: i32 = if backdrop_is_dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_val as *const i32).cast(),
                std::mem::size_of_val(&dark_val) as u32,
            );
            // Strip non-client DWM frame, rounded corner glass edge, and shadow completely in pure transparent mode
            let ncrp: i32 = if pure_transparent {
                DWMNCRP_DISABLED.0
            } else {
                DWMNCRP_ENABLED.0
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                (&ncrp as *const i32).cast(),
                std::mem::size_of_val(&ncrp) as u32,
            );
            let corner: DWM_WINDOW_CORNER_PREFERENCE = if pure_transparent {
                DWMWCP_DONOTROUND
            } else {
                DWMWCP_ROUND
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                std::mem::size_of_val(&corner) as u32,
            );
            // Remove Win11's default 1px grey rounded frame border ("不要有边框描边").
            let no_border: u32 = 0xFFFFFFFE; // DWMWA_COLOR_NONE
            let _ = DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(34),
                (&no_border as *const u32).cast(),
                std::mem::size_of_val(&no_border) as u32,
            );
            // Pure Transparent toggles ACCENT_DISABLED (0) + DWMSBT_NONE + blur-behind OFF so wallpaper shows crisp with ZERO frost/shadow!
            let backdrop: DWM_SYSTEMBACKDROP_TYPE = if pure_transparent {
                DWMSBT_NONE
            } else {
                DWMSBT_TRANSIENTWINDOW
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
                std::mem::size_of_val(&backdrop) as u32,
            );
            if pure_transparent {
                let bb = DWM_BLURBEHIND {
                    dwFlags: DWM_BB_ENABLE,
                    fEnable: false.into(),
                    hRgnBlur: Default::default(),
                    fTransitionOnMaximized: false.into(),
                };
                let _ = DwmEnableBlurBehindWindow(hwnd, &bb);
            }
            // Strip WS_CAPTION/WS_THICKFRAME/WS_BORDER so Win11 never paints a top 1px hairline border!
            let win_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let strip_mask = (WS_CAPTION.0 | WS_THICKFRAME.0 | WS_BORDER.0) as isize;
            let clean_style = (win_style & !strip_mask) | (WS_POPUP.0 as isize);
            if clean_style != win_style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, clean_style);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
            super::alcor_render::set_window_composition_acrylic(hwnd, !pure_transparent, 0);
        }

        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let through = WS_EX_TRANSPARENT.0 as isize;
        let layered = WS_EX_LAYERED.0 as isize;
        let effective_through = if edit_mode { false } else { monitor.click_through };
        let wanted = if effective_through {
            style | through | layered
        } else {
            style & !through & !layered
        };
        let style_changed = wanted != style;
        if style_changed {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
        }
        if wanted & layered != 0 {
            let prev = APPLIED_ALPHA.swap(alpha, Ordering::Relaxed);
            if style_changed || prev != alpha {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
            }
        } else {
            APPLIED_ALPHA.store(0, Ordering::Relaxed);
        }
        let mut frame = RECT::default();
        let mut client = RECT::default();
        let _ = GetWindowRect(hwnd, &mut frame);
        let _ = GetClientRect(hwnd, &mut client);
        let origin = client_origin(hwnd);
        let target_x = x - (origin.x - frame.left);
        let target_y = y - (origin.y - frame.top);
        let target_w = width + (frame.right - frame.left) - client.right;
        let target_h = height + (frame.bottom - frame.top) - client.bottom;
        // A test instance's monitor stays beneath the desktop's windows.
        let test = std::env::args().any(|arg| arg == "--test");
        let z_same = !test
            && ((wanted & (WS_EX_TOPMOST.0 as isize)) != 0) == monitor.topmost
            && IsWindowVisible(hwnd).as_bool()
            && (!monitor.topmost || !has_visible_window_above(hwnd));
        if !style_changed
            && z_same
            && frame.left == target_x
            && frame.top == target_y
            && (frame.right - frame.left) == target_w
            && (frame.bottom - frame.top) == target_h
        {
            return;
        }
        let mut flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        if style_changed {
            flags |= SWP_FRAMECHANGED;
        }
        let _ = SetWindowPos(
            hwnd,
            Some(if test {
                HWND_BOTTOM
            } else if monitor.topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            }),
            target_x,
            target_y,
            target_w,
            target_h,
            flags,
        );
    }
}

/// Returns `true` if any visible, uncloaked, overlapping non-shell-OSD window sits higher
/// in Z-order than `hwnd` (e.g. a fullscreen game or taskbar overlapping Desktop Monitor).
/// Deliberately ignores DWM-cloaked windows, non-overlapping windows, and Windows 11 native
/// Volume/Brightness/Shell flyouts (`XamlExplorerHostIslandWindow`, `CoreWindow`, etc.) so
/// periodic topmost verification never dismisses system OSDs or spams `SetWindowPos`.
unsafe fn has_visible_window_above(hwnd: HWND) -> bool {
    let mut my_rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut my_rect) }.is_err()
        || my_rect.right <= my_rect.left
        || my_rect.bottom <= my_rect.top
    {
        return false;
    }
    let mut cur = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
    let mut steps = 0usize;
    while let Some(prev) = cur {
        if prev.0.is_null() || steps >= 64 {
            break;
        }
        steps += 1;
        if unsafe { IsWindowVisible(prev).as_bool() } {
            let mut cloaked: u32 = 0;
            let _ = unsafe {
                windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                    prev,
                    windows::Win32::Graphics::Dwm::DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                )
            };
            if cloaked == 0 {
                let mut prev_rect = RECT::default();
                let overlaps = unsafe { GetWindowRect(prev, &mut prev_rect) }.is_ok()
                    && prev_rect.right > prev_rect.left
                    && prev_rect.bottom > prev_rect.top
                    && prev_rect.left < my_rect.right
                    && prev_rect.right > my_rect.left
                    && prev_rect.top < my_rect.bottom
                    && prev_rect.bottom > my_rect.top;
                if overlaps {
                    let mut cls = [0u16; 64];
                    let n = unsafe { GetClassNameW(prev, &mut cls) } as usize;
                    let name = String::from_utf16_lossy(&cls[..n]);
                    if !matches!(
                        name.as_str(),
                        "AlcorDCompPopupClass"
                            | "AlcorMediaFlyoutPopup"
                            | "AlcorMediaTaskbarWidget"
                            | "AlcorTaskbarMonitor"
                            | "XamlExplorerHostIslandWindow"
                            | "NativeHWNDHost"
                            | "Windows.UI.Core.CoreWindow"
                            | "ControlCenterWindow"
                            | "Shell_InputSwitchTopLevelWindow"
                            | "TopLevelWindowForOverflowXamlIsland"
                            | "NotifyIconOverflowWindow"
                            | "TaskListThumbnailWnd"
                            | "EdgeUiInputTopWndClass"
                            | "ForegroundStaging"
                            | "IME"
                            | "MSCTFIME UI"
                    ) {
                        return true;
                    }
                }
            }
        }
        cur = unsafe { GetWindow(prev, GW_HWNDPREV) }.ok();
    }
    false
}

pub(crate) fn reassert_topmost(window: super::WindowHandle, topmost: bool) {
    if !topmost || std::env::args().any(|arg| arg == "--test") {
        return;
    }
    let hwnd = window.0;
    if hwnd.0.is_null() || !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return;
    }
    if unsafe { has_visible_window_above(hwnd) } {
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }
}

/// The client area's top-left corner, physical pixels.
pub(crate) fn position(window: super::WindowHandle) -> (i32, i32) {
    let origin = client_origin(window.0);
    (origin.x, origin.y)
}

/// Whether the desktop monitor window is currently visible.
pub(crate) fn visible(window: super::WindowHandle) -> bool {
    super::is_visible(window.0)
}

#[cfg(test)]
mod tests {
    use super::{inside, kept};
    use windows::Win32::Foundation::RECT;

    const WORK: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1032,
    };

    #[test]
    fn the_monitor_stays_inside_the_work_area() {
        assert_eq!(inside(100, 100, 264, 300, WORK), (100, 100));
        // Past each edge, back to it.
        assert_eq!(inside(-40, -10, 264, 300, WORK), (0, 0));
        assert_eq!(inside(1800, 900, 264, 300, WORK), (1656, 732));
        // Larger than the work area: its top-left corner shows.
        assert_eq!(inside(50, 50, 2400, 300, WORK), (0, 50));
        // On another display, left of the primary one.
        let left = RECT {
            left: -1280,
            top: 0,
            right: 0,
            bottom: 984,
        };
        assert_eq!(inside(-100, 20, 264, 300, left), (-264, 20));
    }

    #[test]
    fn a_resized_monitor_keeps_its_nearer_edge() {
        // On the right half its right edge stays; on the left, its left.
        assert_eq!(kept(1632, 264, 600, WORK), 1296);
        assert_eq!(kept(24, 264, 600, WORK), 24);
        assert_eq!(kept(1296, 600, 264, WORK), 1632);
    }
}
