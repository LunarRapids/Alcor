//! Per-tab undo/redo for the standalone Desktop & Taskbar Monitor editors.
//!
//! Each of the 6 tabs across both editors owns an independent undo/redo stack:
//! - Desktop Tab 1 (`布局与拼装` / `Sheet::Home`): delegated directly to
//!   `DeskDesignerState`'s `undo_stack` / `redo_stack`.
//! - Desktop Tab 2 (`外观与排版` / `Sheet::Text`): `DeskText` track.
//! - Desktop Tab 3 (`窗口与热键` / `Sheet::Place`): `DeskPlace` track.
//! - Taskbar Tab 1 (`样式与内容` / `Sheet::Home`): `BarHome` track.
//! - Taskbar Tab 2 (`外观与格式` / `Sheet::Text`): `BarText` track.
//! - Taskbar Tab 3 (`位置与交互` / `Sheet::Place`): `BarPlace` track.
//!
//! Closing an editor window clears all 3 tracks for that window so reopening it
//! always starts from a clean initial state. Comparisons use pure Rust
//! `PartialEq` + field bitmasks (zero per-frame JSON serialization).
use super::*;
use crate::frontend::widgets::ButtonExt;
use crate::settings::{
    Align, BarGraph, BarPlate, ColorMode, Density, DesktopHotkeyMode, DesktopMonitorPatch, Gap,
    Gaps, Metric, PopupPosition, Reading, Separator, Settings, TaskbarMonitorPatch, TaskbarPlace,
    TaskbarSize, TaskbarStyle, ValueFormat,
};

/// Maximum history depth per tab.
const STEPS: usize = 60;
/// Repeated changes to the exact same field(s) within this window coalesce into
/// a single undo step (e.g. dragging a slider or typing).
const TOGETHER: Duration = Duration::from_millis(900);

#[derive(Clone, Debug, PartialEq)]
struct DeskTextLook {
    font: String,
    format: ValueFormat,
    opacity: u8,
    bg_theme: String,
    minimal_bg_theme: String,
    minimal_strip_bg_theme: String,
    font_scale_pct: u8,
    section_gap: u8,
    minimal_font_scale_pct: u8,
    minimal_section_gap: u8,
    minimal_strip_font_scale_pct: u8,
    minimal_strip_section_gap: u8,
    transparent: bool,
    text_shadow: bool,
    minimal_transparent: bool,
    minimal_text_shadow: bool,
    minimal_opacity: u8,
    minimal_strip_transparent: bool,
    minimal_strip_text_shadow: bool,
    minimal_strip_opacity: u8,
}

#[derive(Clone, Debug, PartialEq)]
struct DeskPlaceLook {
    locked: bool,
    click_through: bool,
    gamebar_hotkey: String,
    hotkey_mode: DesktopHotkeyMode,
    preset_hotkey: String,
    style_cycle_hotkey: String,
    toast_position: PopupPosition,
    toast_duration_ms: u32,
    toast_suppress_fullscreen: bool,
    auto_open_with_game: bool,
    auto_switch_preset: bool,
    game_preset_id: String,
    idle_preset_id: String,
}

#[derive(Clone, Debug, PartialEq)]
struct BarHomeLook {
    style: TaskbarStyle,
    rows: u8,
    graph: Option<BarGraph>,
    plate: Option<BarPlate>,
    align: Align,
    separator: Separator,
    metrics: Vec<Reading>,
    order: Vec<Metric>,
}

#[derive(Clone, Debug, PartialEq)]
struct BarTextLook {
    font: String,
    size: TaskbarSize,
    width_mode: crate::settings::TaskbarWidthMode,
    card_width: u16,
    font_weight: u16,
    format: ValueFormat,
    label_color_mode: ColorMode,
    label_color: String,
    value_color_mode: ColorMode,
    value_color: String,
    opacity: u8,
    density: Density,
    gaps: Gaps,
}

#[derive(Clone, Debug, PartialEq)]
struct BarPlaceLook {
    display: String,
    place: TaskbarPlace,
    tray_offset: u16,
    start_offset: u16,
    card: bool,
    disable_hover: bool,
    disable_left: bool,
    disable_right: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum TabLook {
    DeskText(Box<DeskTextLook>),
    DeskPlace(Box<DeskPlaceLook>),
    BarHome(Box<BarHomeLook>),
    BarText(Box<BarTextLook>),
    BarPlace(Box<BarPlaceLook>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    DeskText,
    DeskPlace,
    BarHome,
    BarText,
    BarPlace,
}

impl Slot {
    const DESKTOP: [Self; 2] = [Self::DeskText, Self::DeskPlace];
    const TASKBAR: [Self; 3] = [Self::BarHome, Self::BarText, Self::BarPlace];

    fn from_tab(monitor: Monitor, sheet: Sheet) -> Option<Self> {
        match (monitor, sheet) {
            (Monitor::Desktop, Sheet::Text) => Some(Self::DeskText),
            (Monitor::Desktop, Sheet::Place) => Some(Self::DeskPlace),
            (Monitor::Taskbar, Sheet::Home) => Some(Self::BarHome),
            (Monitor::Taskbar, Sheet::Text) => Some(Self::BarText),
            (Monitor::Taskbar, Sheet::Place) => Some(Self::BarPlace),
            _ => None,
        }
    }
}

impl TabLook {
    fn of(slot: Slot, settings: &Settings) -> Self {
        let dm = &settings.desktop_monitor;
        let tb = &settings.taskbar_monitor;
        let a = &settings.alcor;
        match slot {
            Slot::DeskText => Self::DeskText(Box::new(DeskTextLook {
                font: dm.font.clone(),
                format: dm.format.clone(),
                opacity: dm.opacity,
                bg_theme: a.desktop_bg_theme.clone(),
                minimal_bg_theme: a.desktop_minimal_bg_theme.clone(),
                minimal_strip_bg_theme: a.desktop_minimal_strip_bg_theme.clone(),
                font_scale_pct: a.desktop_font_scale_pct,
                section_gap: a.desktop_section_gap,
                minimal_font_scale_pct: a.desktop_minimal_font_scale_pct,
                minimal_section_gap: a.desktop_minimal_section_gap,
                minimal_strip_font_scale_pct: a.desktop_minimal_strip_font_scale_pct,
                minimal_strip_section_gap: a.desktop_minimal_strip_section_gap,
                transparent: a.desktop_transparent,
                text_shadow: a.desktop_text_shadow,
                minimal_transparent: a.desktop_minimal_transparent,
                minimal_text_shadow: a.desktop_minimal_text_shadow,
                minimal_opacity: a.desktop_minimal_opacity,
                minimal_strip_transparent: a.desktop_minimal_strip_transparent,
                minimal_strip_text_shadow: a.desktop_minimal_strip_text_shadow,
                minimal_strip_opacity: a.desktop_minimal_strip_opacity,
            })),
            Slot::DeskPlace => Self::DeskPlace(Box::new(DeskPlaceLook {
                locked: dm.locked,
                click_through: dm.click_through,
                gamebar_hotkey: a.gamebar_hotkey.clone(),
                hotkey_mode: a.desktop_hotkey_mode,
                preset_hotkey: a.desktop_preset_hotkey.clone(),
                style_cycle_hotkey: a.desktop_style_cycle_hotkey.clone(),
                toast_position: a.desktop_toast_position,
                toast_duration_ms: a.desktop_toast_duration_ms,
                toast_suppress_fullscreen: a.desktop_toast_suppress_in_fullscreen,
                auto_open_with_game: a.desktop_auto_open_with_game,
                auto_switch_preset: a.desktop_auto_switch_preset,
                game_preset_id: a.desktop_game_preset_id.clone(),
                idle_preset_id: a.desktop_idle_preset_id.clone(),
            })),
            Slot::BarHome => Self::BarHome(Box::new(BarHomeLook {
                style: tb.style,
                rows: tb.rows,
                graph: tb.graph,
                plate: tb.plate,
                align: tb.align,
                separator: tb.separator,
                metrics: tb.metrics.clone(),
                order: tb.order.clone(),
            })),
            Slot::BarText => Self::BarText(Box::new(BarTextLook {
                font: tb.font.clone(),
                size: tb.size,
                width_mode: tb.width_mode,
                card_width: tb.card_width,
                font_weight: tb.font_weight,
                format: tb.format.clone(),
                label_color_mode: tb.label_color_mode,
                label_color: tb.label_color.clone(),
                value_color_mode: tb.value_color_mode,
                value_color: tb.value_color.clone(),
                opacity: tb.opacity,
                density: tb.density(),
                gaps: tb.gaps.clone(),
            })),
            Slot::BarPlace => Self::BarPlace(Box::new(BarPlaceLook {
                display: tb.display.clone(),
                place: crate::shell::taskbar_place(tb),
                tray_offset: tb.offsets.of(TaskbarPlace::Tray),
                start_offset: tb.offsets.of(TaskbarPlace::Start),
                card: tb.card,
                disable_hover: a.taskbar_disable_hover_panel,
                disable_left: a.taskbar_disable_left_click,
                disable_right: a.taskbar_disable_right_click,
            })),
        }
    }

    fn diff_mask(&self, other: &Self) -> u64 {
        let mut m = 0u64;
        macro_rules! bit {
            ($idx:expr, $a:expr, $b:expr) => {
                if $a != $b {
                    m |= 1u64 << $idx;
                }
            };
        }
        match (self, other) {
            (Self::DeskText(a), Self::DeskText(b)) => {
                bit!(0, a.font, b.font);
                bit!(1, a.format, b.format);
                bit!(2, a.opacity, b.opacity);
                bit!(3, a.bg_theme, b.bg_theme);
                bit!(4, a.minimal_bg_theme, b.minimal_bg_theme);
                bit!(5, a.font_scale_pct, b.font_scale_pct);
                bit!(6, a.section_gap, b.section_gap);
                bit!(7, a.transparent, b.transparent);
                bit!(8, a.text_shadow, b.text_shadow);
                bit!(9, a.minimal_transparent, b.minimal_transparent);
                bit!(10, a.minimal_text_shadow, b.minimal_text_shadow);
                bit!(11, a.minimal_opacity, b.minimal_opacity);
                bit!(12, a.minimal_font_scale_pct, b.minimal_font_scale_pct);
                bit!(13, a.minimal_section_gap, b.minimal_section_gap);
                bit!(14, a.minimal_strip_bg_theme, b.minimal_strip_bg_theme);
                bit!(
                    15,
                    a.minimal_strip_font_scale_pct,
                    b.minimal_strip_font_scale_pct
                );
                bit!(16, a.minimal_strip_section_gap, b.minimal_strip_section_gap);
                bit!(17, a.minimal_strip_transparent, b.minimal_strip_transparent);
                bit!(18, a.minimal_strip_text_shadow, b.minimal_strip_text_shadow);
                bit!(19, a.minimal_strip_opacity, b.minimal_strip_opacity);
            }
            (Self::DeskPlace(a), Self::DeskPlace(b)) => {
                bit!(0, a.locked, b.locked);
                bit!(1, a.click_through, b.click_through);
                bit!(2, a.gamebar_hotkey, b.gamebar_hotkey);
                bit!(3, a.hotkey_mode, b.hotkey_mode);
                bit!(4, a.preset_hotkey, b.preset_hotkey);
                bit!(5, a.style_cycle_hotkey, b.style_cycle_hotkey);
                bit!(6, a.toast_position, b.toast_position);
                bit!(7, a.toast_duration_ms, b.toast_duration_ms);
                bit!(8, a.toast_suppress_fullscreen, b.toast_suppress_fullscreen);
                bit!(9, a.auto_open_with_game, b.auto_open_with_game);
                bit!(10, a.auto_switch_preset, b.auto_switch_preset);
                bit!(11, a.game_preset_id, b.game_preset_id);
                bit!(12, a.idle_preset_id, b.idle_preset_id);
            }
            (Self::BarHome(a), Self::BarHome(b)) => {
                bit!(0, a.style, b.style);
                bit!(1, a.rows, b.rows);
                bit!(2, a.graph, b.graph);
                bit!(3, a.plate, b.plate);
                bit!(4, a.align, b.align);
                bit!(5, a.separator, b.separator);
                bit!(6, a.metrics, b.metrics);
                bit!(7, a.order, b.order);
            }
            (Self::BarText(a), Self::BarText(b)) => {
                bit!(0, a.font, b.font);
                bit!(1, a.size, b.size);
                bit!(2, a.font_weight, b.font_weight);
                bit!(3, a.format, b.format);
                bit!(4, a.label_color_mode, b.label_color_mode);
                bit!(5, a.label_color, b.label_color);
                bit!(6, a.value_color_mode, b.value_color_mode);
                bit!(7, a.value_color, b.value_color);
                bit!(8, a.opacity, b.opacity);
                bit!(9, a.density, b.density);
                bit!(10, a.gaps, b.gaps);
                bit!(11, a.width_mode, b.width_mode);
                bit!(12, a.card_width, b.card_width);
            }
            (Self::BarPlace(a), Self::BarPlace(b)) => {
                bit!(0, a.display, b.display);
                bit!(1, a.place, b.place);
                bit!(2, a.tray_offset, b.tray_offset);
                bit!(3, a.start_offset, b.start_offset);
                bit!(4, a.card, b.card);
                bit!(5, a.disable_hover, b.disable_hover);
                bit!(6, a.disable_left, b.disable_left);
                bit!(7, a.disable_right, b.disable_right);
            }
            _ => m = u64::MAX,
        }
        m
    }
}

fn gap_changes_from(gaps: &Gaps) -> Box<std::collections::BTreeMap<String, Option<u8>>> {
    Box::new(
        Gap::ALL
            .into_iter()
            .map(|gap| (gap.name().to_owned(), gaps.get(gap)))
            .collect(),
    )
}

#[derive(Default)]
struct Track {
    seen: Option<TabLook>,
    undo: Vec<TabLook>,
    redo: Vec<TabLook>,
    last: Option<(Instant, u64)>,
}

impl Track {
    fn seed(&mut self, look: TabLook) {
        self.seen = Some(look);
        self.undo.clear();
        self.redo.clear();
        self.last = None;
    }

    fn clear(&mut self) {
        self.seen = None;
        self.undo.clear();
        self.redo.clear();
        self.last = None;
    }

    fn note(&mut self, now: TabLook, held: bool, at: Instant) -> bool {
        let Some(before) = self.seen.replace(now.clone()) else {
            return false;
        };
        if before == now {
            return false;
        }
        let mask = before.diff_mask(&now);
        let same_step = self.last.as_ref().is_some_and(|&(then, prev_mask)| {
            prev_mask == mask && (held || at.duration_since(then) < TOGETHER)
        });
        if !same_step {
            self.undo.push(before);
            if self.undo.len() > STEPS {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last = Some((at, mask));
        true
    }

    fn step(&mut self, back: bool) -> Option<TabLook> {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let then = from.pop()?;
        to.extend(self.seen.replace(then.clone()));
        self.last = None;
        Some(then)
    }
}

/// Independent per-tab undo/redo tracks and saved session baselines for both
/// monitor editors (used for unified Save / Unsaved Close Prompt / Revert).
#[derive(Default)]
pub(super) struct History {
    desk_text: Track,
    desk_place: Track,
    bar_home: Track,
    bar_text: Track,
    bar_place: Track,
    desk_baseline: Option<(DeskTextLook, DeskPlaceLook)>,
    bar_baseline: Option<(BarHomeLook, BarTextLook, BarPlaceLook)>,
}

impl History {
    fn track(&self, slot: Slot) -> &Track {
        match slot {
            Slot::DeskText => &self.desk_text,
            Slot::DeskPlace => &self.desk_place,
            Slot::BarHome => &self.bar_home,
            Slot::BarText => &self.bar_text,
            Slot::BarPlace => &self.bar_place,
        }
    }

    fn track_mut(&mut self, slot: Slot) -> &mut Track {
        match slot {
            Slot::DeskText => &mut self.desk_text,
            Slot::DeskPlace => &mut self.desk_place,
            Slot::BarHome => &mut self.bar_home,
            Slot::BarText => &mut self.bar_text,
            Slot::BarPlace => &mut self.bar_place,
        }
    }

    /// Seeds initial snapshots and saved baseline for all tabs of `monitor` when its window opens.
    pub fn seed(&mut self, monitor: Monitor, settings: &Settings) {
        let slots: &[Slot] = match monitor {
            Monitor::Desktop => &Slot::DESKTOP,
            Monitor::Taskbar => &Slot::TASKBAR,
        };
        for &slot in slots {
            self.track_mut(slot).seed(TabLook::of(slot, settings));
        }
        self.mark_saved(monitor, settings);
    }

    /// Updates the saved session baseline after an explicit Save.
    pub fn mark_saved(&mut self, monitor: Monitor, settings: &Settings) {
        match monitor {
            Monitor::Desktop => {
                if let (TabLook::DeskText(a), TabLook::DeskPlace(b)) = (
                    TabLook::of(Slot::DeskText, settings),
                    TabLook::of(Slot::DeskPlace, settings),
                ) {
                    self.desk_baseline = Some((*a, *b));
                }
            }
            Monitor::Taskbar => {
                if let (TabLook::BarHome(a), TabLook::BarText(b), TabLook::BarPlace(c)) = (
                    TabLook::of(Slot::BarHome, settings),
                    TabLook::of(Slot::BarText, settings),
                    TabLook::of(Slot::BarPlace, settings),
                ) {
                    self.bar_baseline = Some((*a, *b, *c));
                }
            }
        }
    }

    /// Whether `monitor` has any unsaved edits across its 3 tabs since open or last Save.
    pub fn is_dirty(
        &self,
        monitor: Monitor,
        settings: &Settings,
        designer: Option<&crate::frontend::pages::components::DeskDesignerState>,
    ) -> bool {
        match monitor {
            Monitor::Desktop => {
                if designer.is_some_and(|ds| ds.is_dirty()) {
                    return true;
                }
                let Some((base_text, base_place)) = &self.desk_baseline else {
                    return false;
                };
                match (
                    TabLook::of(Slot::DeskText, settings),
                    TabLook::of(Slot::DeskPlace, settings),
                ) {
                    (TabLook::DeskText(a), TabLook::DeskPlace(b)) => {
                        *a != *base_text || *b != *base_place
                    }
                    _ => false,
                }
            }
            Monitor::Taskbar => {
                let Some((base_home, base_text, base_place)) = &self.bar_baseline else {
                    return false;
                };
                match (
                    TabLook::of(Slot::BarHome, settings),
                    TabLook::of(Slot::BarText, settings),
                    TabLook::of(Slot::BarPlace, settings),
                ) {
                    (TabLook::BarHome(a), TabLook::BarText(b), TabLook::BarPlace(c)) => {
                        *a != *base_home || *b != *base_text || *c != *base_place
                    }
                    _ => false,
                }
            }
        }
    }

    /// Resets all tab histories and baseline for `monitor` when its window closes.
    pub fn clear(&mut self, monitor: Monitor) {
        let slots: &[Slot] = match monitor {
            Monitor::Desktop => &Slot::DESKTOP,
            Monitor::Taskbar => &Slot::TASKBAR,
        };
        for &slot in slots {
            self.track_mut(slot).clear();
        }
        match monitor {
            Monitor::Desktop => self.desk_baseline = None,
            Monitor::Taskbar => self.bar_baseline = None,
        }
    }

    /// `[can_undo, can_redo]` for `(monitor, sheet)`.
    pub fn ways_for(
        &self,
        monitor: Monitor,
        sheet: Sheet,
        designer: Option<&crate::frontend::pages::components::DeskDesignerState>,
    ) -> [bool; 2] {
        if monitor == Monitor::Desktop && sheet == Sheet::Home {
            return designer.map_or([false, false], |ds| [ds.can_undo(), ds.can_redo()]);
        }
        let Some(slot) = Slot::from_tab(monitor, sheet) else {
            return [false, false];
        };
        let track = self.track(slot);
        [!track.undo.is_empty(), !track.redo.is_empty()]
    }
}

impl Desktop {
    /// Observes changes in the open monitor editor(s) and records them into
    /// their corresponding tab track. Zero-allocation fast path when unchanged.
    pub(super) fn note_monitors(&mut self) {
        let held = self.editor_dragging();
        let settings = &self.held.settings.settings;
        let now_at = Instant::now();
        if self.editor.desktop_open.is_some() {
            for &slot in &Slot::DESKTOP {
                let now = TabLook::of(slot, settings);
                if self.editor.history.track_mut(slot).note(now, held, now_at) {
                    self.editor.said = None;
                }
            }
        }
        if self.editor.taskbar_open.is_some() {
            for &slot in &Slot::TASKBAR {
                let now = TabLook::of(slot, settings);
                if self.editor.history.track_mut(slot).note(now, held, now_at) {
                    self.editor.said = None;
                }
            }
        }
    }

    /// Steps undo (`back = true`) or redo (`back = false`) for `(monitor, sheet)` only.
    pub(super) fn step_monitor_for(
        &mut self,
        monitor: Monitor,
        sheet: Sheet,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if monitor == Monitor::Desktop && sheet == Sheet::Home {
            if back {
                self.undo_desk_designer(cx);
            } else {
                self.redo_desk_designer(cx);
            }
            return;
        }
        if self.dragged().is_some() {
            return;
        }
        self.note_monitors();
        let Some(slot) = Slot::from_tab(monitor, sheet) else {
            return;
        };
        let Some(then) = self.editor.history.track_mut(slot).step(back) else {
            return;
        };
        self.editor.said = None;
        self.editor.card = None;
        self.apply_tab_look(then, window, cx);
        self.notify_editor(cx);
    }

    fn apply_tab_look(&mut self, then: TabLook, window: &mut Window, cx: &mut Context<Self>) {
        match then {
            TabLook::DeskText(t) => {
                let dm = &self.held.settings.desktop_monitor;
                let patch = DesktopMonitorPatch {
                    font: (dm.font != t.font).then(|| t.font.clone()),
                    format: (dm.format != t.format).then(|| t.format.clone()),
                    opacity: (dm.opacity != t.opacity).then_some(t.opacity),
                    ..Default::default()
                };
                if patch.font.is_some() || patch.format.is_some() || patch.opacity.is_some() {
                    self.change_monitor(MonitorPatch::Desktop(patch), window, cx);
                }
                self.send_alcor_update(
                    move |a| {
                        a.desktop_bg_theme = t.bg_theme;
                        a.desktop_minimal_bg_theme = t.minimal_bg_theme;
                        a.desktop_minimal_strip_bg_theme = t.minimal_strip_bg_theme;
                        a.desktop_font_scale_pct = t.font_scale_pct;
                        a.desktop_section_gap = t.section_gap;
                        a.desktop_minimal_font_scale_pct = t.minimal_font_scale_pct;
                        a.desktop_minimal_section_gap = t.minimal_section_gap;
                        a.desktop_minimal_strip_font_scale_pct = t.minimal_strip_font_scale_pct;
                        a.desktop_minimal_strip_section_gap = t.minimal_strip_section_gap;
                        a.desktop_transparent = t.transparent;
                        a.desktop_text_shadow = t.text_shadow;
                        a.desktop_minimal_transparent = t.minimal_transparent;
                        a.desktop_minimal_text_shadow = t.minimal_text_shadow;
                        a.desktop_minimal_opacity = t.minimal_opacity;
                        a.desktop_minimal_strip_transparent = t.minimal_strip_transparent;
                        a.desktop_minimal_strip_text_shadow = t.minimal_strip_text_shadow;
                        a.desktop_minimal_strip_opacity = t.minimal_strip_opacity;
                    },
                    window,
                    cx,
                );
            }
            TabLook::DeskPlace(t) => {
                let dm = &self.held.settings.desktop_monitor;
                let patch = DesktopMonitorPatch {
                    locked: (dm.locked != t.locked).then_some(t.locked),
                    click_through: (dm.click_through != t.click_through).then_some(t.click_through),
                    ..Default::default()
                };
                if patch.locked.is_some() || patch.click_through.is_some() {
                    self.change_monitor(MonitorPatch::Desktop(patch), window, cx);
                }
                self.send_alcor_update(
                    move |a| {
                        a.gamebar_hotkey = t.gamebar_hotkey;
                        a.desktop_hotkey_mode = t.hotkey_mode;
                        a.desktop_preset_hotkey = t.preset_hotkey;
                        a.desktop_style_cycle_hotkey = t.style_cycle_hotkey;
                        a.desktop_toast_position = t.toast_position;
                        a.desktop_toast_duration_ms = t.toast_duration_ms;
                        a.desktop_toast_suppress_in_fullscreen = t.toast_suppress_fullscreen;
                        a.desktop_auto_open_with_game = t.auto_open_with_game;
                        a.desktop_auto_switch_preset = t.auto_switch_preset;
                        a.desktop_game_preset_id = t.game_preset_id;
                        a.desktop_idle_preset_id = t.idle_preset_id;
                    },
                    window,
                    cx,
                );
            }
            TabLook::BarHome(t) => {
                let patch = TaskbarMonitorPatch {
                    style: Some(t.style),
                    rows: Some(t.rows),
                    graph: t.graph,
                    plate: t.plate,
                    align: Some(t.align),
                    separator: Some(t.separator),
                    metrics: Some(t.metrics),
                    order: Some(t.order),
                    ..Default::default()
                };
                self.change_monitor(MonitorPatch::Taskbar(patch), window, cx);
            }
            TabLook::BarText(t) => {
                let patch = TaskbarMonitorPatch {
                    font: Some(t.font),
                    size: Some(t.size),
                    width_mode: Some(t.width_mode),
                    card_width: Some(t.card_width),
                    font_weight: Some(t.font_weight),
                    format: Some(t.format),
                    label_color_mode: Some(t.label_color_mode),
                    label_color: Some(t.label_color.into_boxed_str()),
                    value_color_mode: Some(t.value_color_mode),
                    value_color: Some(t.value_color.into_boxed_str()),
                    opacity: Some(t.opacity),
                    density: Some(t.density),
                    gaps: Some(gap_changes_from(&t.gaps)),
                    ..Default::default()
                };
                self.change_monitor(MonitorPatch::Taskbar(patch), window, cx);
            }
            TabLook::BarPlace(t) => {
                let (disable_hover, disable_left, disable_right) =
                    (t.disable_hover, t.disable_left, t.disable_right);
                let patch = TaskbarMonitorPatch {
                    display: Some(t.display),
                    place: Some(t.place),
                    tray_offset: Some(t.tray_offset),
                    start_offset: Some(t.start_offset),
                    card: Some(t.card),
                    ..Default::default()
                };
                self.change_monitor(MonitorPatch::Taskbar(patch), window, cx);
                self.send_alcor_update(
                    move |a| {
                        a.taskbar_disable_hover_panel = disable_hover;
                        a.taskbar_disable_left_click = disable_left;
                        a.taskbar_disable_right_click = disable_right;
                    },
                    window,
                    cx,
                );
            }
        }
    }

    /// Reverts all unsaved edits for `monitor` back to its session baseline.
    pub(super) fn revert_monitor_to_baseline(
        &mut self,
        monitor: Monitor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match monitor {
            Monitor::Desktop => {
                if self.monitors.desk_designer.take().is_some() {
                    crate::shell::main_wndproc::set_desk_designer_dirty(false);
                }
                if let Some((base_text, base_place)) = self.editor.history.desk_baseline.clone() {
                    let cur_text = TabLook::of(Slot::DeskText, &self.held.settings.settings);
                    let cur_place = TabLook::of(Slot::DeskPlace, &self.held.settings.settings);
                    if cur_text != TabLook::DeskText(Box::new(base_text.clone())) {
                        self.apply_tab_look(TabLook::DeskText(Box::new(base_text)), window, cx);
                    }
                    if cur_place != TabLook::DeskPlace(Box::new(base_place.clone())) {
                        self.apply_tab_look(TabLook::DeskPlace(Box::new(base_place)), window, cx);
                    }
                }
                self.sync_monitors(Some(window), cx);
            }
            Monitor::Taskbar => {
                if let Some((base_home, base_text, base_place)) =
                    self.editor.history.bar_baseline.clone()
                {
                    let s = &self.held.settings.settings;
                    let cur_home = TabLook::of(Slot::BarHome, s);
                    let cur_text = TabLook::of(Slot::BarText, s);
                    let cur_place = TabLook::of(Slot::BarPlace, s);
                    if cur_home != TabLook::BarHome(Box::new(base_home.clone())) {
                        self.apply_tab_look(TabLook::BarHome(Box::new(base_home)), window, cx);
                    }
                    if cur_text != TabLook::BarText(Box::new(base_text.clone())) {
                        self.apply_tab_look(TabLook::BarText(Box::new(base_text)), window, cx);
                    }
                    if cur_place != TabLook::BarPlace(Box::new(base_place.clone())) {
                        self.apply_tab_look(TabLook::BarPlace(Box::new(base_place)), window, cx);
                    }
                }
                self.sync_monitors(Some(window), cx);
            }
        }
    }

    /// ↶ and ↷ in the editor window's titlebar, scoped to `(monitor, sheet)`.
    pub(super) fn history_buttons_for(
        &self,
        monitor: Monitor,
        sheet: Sheet,
        cx: &Context<Self>,
    ) -> [AnyElement; 2] {
        let ways =
            self.editor
                .history
                .ways_for(monitor, sheet, self.monitors.desk_designer.as_ref());
        [("undo", "UndoIcon", ways[0]), ("redo", "RedoIcon", ways[1])].map(
            |(name, glyph, there)| {
                let id = SharedString::from(format!("editor-{name}"));
                let tip = label(&format!("components.editor.{name}"));
                self.btn_small(id.clone(), "", Some(glyph), Tone::Ghost)
                    .inert_dimmed(!there)
                    .accessibility_label(tip.clone())
                    .tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx))
                    .children(self.editor_anchor(id))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.step_monitor_for(monitor, sheet, name == "undo", window, cx);
                    }))
                    .into_any_element()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{DeskTextLook, History, Monitor, Sheet, Slot, TOGETHER, TabLook, Track};
    use crate::settings::Settings;
    use std::time::{Duration, Instant};

    fn desk_scale(pct: u8) -> TabLook {
        let mut s = Settings::default();
        s.alcor.desktop_font_scale_pct = pct;
        TabLook::of(Slot::DeskText, &s)
    }

    fn desk_opacity(opacity: u8) -> TabLook {
        let mut s = Settings::default();
        s.desktop_monitor.opacity = opacity;
        TabLook::of(Slot::DeskText, &s)
    }

    #[test]
    fn coalesces_same_field_within_together_window() {
        let mut track = Track::default();
        let start = Instant::now();
        track.seed(desk_scale(100));
        assert!(track.note(desk_scale(105), false, start));
        assert!(track.note(desk_scale(110), false, start + Duration::from_millis(120)));
        assert_eq!(track.undo.len(), 1);
        assert_eq!(track.step(true), Some(desk_scale(100)));
        assert_eq!(track.step(false), Some(desk_scale(110)));
        // Different field starts a new step immediately.
        assert!(track.note(desk_opacity(50), false, start + Duration::from_millis(200)));
        assert_eq!(track.undo.len(), 2);
        // Same field after TOGETHER starts a new step.
        assert!(track.note(desk_opacity(70), false, start + TOGETHER * 2));
        assert_eq!(track.undo.len(), 3);
    }

    #[test]
    fn tabs_are_isolated_and_clear_on_close() {
        let mut h = History::default();
        let mut s = Settings::default();
        h.seed(Monitor::Desktop, &s);
        h.seed(Monitor::Taskbar, &s);
        s.alcor.desktop_font_scale_pct = 120;
        let now = Instant::now();
        assert!(
            h.track_mut(Slot::DeskText)
                .note(TabLook::of(Slot::DeskText, &s), false, now)
        );
        // DeskText has undo, DeskPlace & BarText do not.
        assert_eq!(
            h.ways_for(Monitor::Desktop, Sheet::Text, None),
            [true, false]
        );
        assert_eq!(
            h.ways_for(Monitor::Desktop, Sheet::Place, None),
            [false, false]
        );
        assert_eq!(
            h.ways_for(Monitor::Taskbar, Sheet::Text, None),
            [false, false]
        );
        // Clearing Desktop resets only Desktop, keeping Taskbar intact.
        h.clear(Monitor::Desktop);
        assert_eq!(
            h.ways_for(Monitor::Desktop, Sheet::Text, None),
            [false, false]
        );
        let _ = std::mem::size_of::<DeskTextLook>();
    }
}
