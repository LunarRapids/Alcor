//! The monitors' editor: what the desktop or the taskbar monitor shows, how
//! it looks and where it is, on a window of its own beside the main one.
//!
//! A stage shows the monitor as it is set (`stage`) and keeps its size and
//! place whatever changes beside or under it. What it shows is changed where
//! it shows: a click on a reading or a group opens a card beside it
//! (`card`), both are dragged to other places (`arrange`), and the gaps
//! between groups are dragged apart. Beside or under the stage are the pages
//! of settings under their tabs (`tabs`): what is changed most (`home`), the
//! shape and the colours of the desktop's (`look`) or the taskbar's (`bar`),
//! the gaps (`spacing`), its groups (`board`), and where it is. Each is as it
//! was left when one comes back to it. Every change can be taken back
//! (`history`).
//!
//! The window draws what the desktop holds and is told of every sample; the
//! answers to its commands come through the main window (`Desktop::request`),
//! which is there to take them however soon this one closes.
use super::monitors::{Monitor, MonitorPatch};
use super::tool_window::ToolWindow;
use super::widgets::Tone;
use super::*;
use crate::app_command::{AppCommand, UiCommand};
use crate::settings::{
    DeskLayout, DesktopMonitorPatch, Metric, Reading, TaskbarMonitorPatch, TaskbarStyle,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::slider::SliderState;

mod arrange;
mod bar;
mod board;
mod card;
mod color_picker;
mod content;
mod dress;
mod font;
mod glide;
mod history;
mod home;
mod lift;
mod look;
mod looks;
mod names;
mod offset;
mod parts;
mod preset_share;
mod restage;
mod shots;
mod spacing;
mod stage;
mod tabs;
mod tour;
mod value_format;

pub(in crate::frontend) use stage::backdrop;

/// The window's size at first and the least it can be made: at first the
/// first page of either monitor shows whole.
const SIZE: Size<f32> = Size {
    width: 1040.,
    height: 740.,
};
const LEAST: Size<f32> = Size {
    width: 860.,
    height: 480.,
};
/// The height of the title, with the monitors to choose from in it.
const TITLE: f32 = 48.;
/// The width of the settings beside the stage, and of the room around them.
const SETTINGS: f32 = 570.;
const AROUND: f32 = 20.;
/// Under the stage they stand in two columns from this width on.
const TWO_COLUMNS: f32 = 780.;
/// How much wider the first is than the second, but on the first page.
const FIRST_PART: f32 = 1.35;

/// A page of a monitor's settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::frontend) enum Sheet {
    /// What is changed most: the style, the density and what it shows.
    #[default]
    Home,
    /// How its readings are laid out.
    Shape,
    Spacing,
    /// The font, the number format and the colours.
    Text,
    /// Its groups and their readings in turn.
    Order,
    /// How the desktop's window behaves; where on the taskbar the other is.
    Place,
}

impl Sheet {
    pub const ALL: [Self; 6] = [
        Self::Home,
        Self::Shape,
        Self::Spacing,
        Self::Text,
        Self::Order,
        Self::Place,
    ];

    pub const DESKTOP_SHEETS: [Self; 3] = [Self::Home, Self::Text, Self::Place];
    pub const TASKBAR_SHEETS: [Self; 3] = [Self::Home, Self::Text, Self::Place];

    pub fn for_monitor(monitor: Monitor) -> &'static [Self] {
        match monitor {
            Monitor::Desktop => &Self::DESKTOP_SHEETS,
            Monitor::Taskbar => &Self::TASKBAR_SHEETS,
        }
    }

    /// What tests know it by.
    pub fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Shape => "shape",
            Self::Spacing => "spacing",
            Self::Text => "text",
            Self::Order => "order",
            Self::Place => "place",
        }
    }

    pub fn name(self, monitor: Monitor) -> String {
        label(match (self, monitor) {
            (Self::Home, Monitor::Desktop) => "components.editor.sheet.layout",
            (Self::Home, Monitor::Taskbar) => "components.editor.sheet.taskbarStyleContent",
            (Self::Shape, _) => "components.editor.sheet.shape",
            (Self::Spacing, _) => "components.spacing.title",
            (Self::Text, Monitor::Desktop) => "components.editor.sheet.appearance",
            (Self::Text, Monitor::Taskbar) => "components.editor.sheet.taskbarLookFormat",
            (Self::Order, _) => "components.editor.sheet.order",
            (Self::Place, Monitor::Desktop) => "components.editor.sheet.window",
            (Self::Place, Monitor::Taskbar) => "components.editor.sheet.taskbarPlaceInteract",
        })
    }
}

/// What `monitor` is called.
pub(in crate::frontend) fn monitor_name(monitor: Monitor) -> String {
    label(match monitor {
        Monitor::Desktop => "components.desktop.title",
        Monitor::Taskbar => "components.taskbar.title",
    })
}

/// The title of the window: the monitor's own has its name already.
fn window_title(monitor: Monitor) -> String {
    label(match monitor {
        Monitor::Desktop => "components.editor.title.desktop",
        Monitor::Taskbar => "components.editor.title.taskbar",
    })
}

/// The window, while it is open.
struct Open {
    handle: AnyWindowHandle,
    view: WeakEntity<EditorWindow>,
}

/// Active mouse/touch vertical drag reordering a device row in the Taskbar Editor.
pub(super) struct DeviceDrag {
    pub monitor: Monitor,
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub chips: Vec<(String, bool)>,
    pub metric: Metric,
    pub start_y: f32,
    pub offset_y: f32,
    pub fixed_left: f32,
    pub width: f32,
    pub height: f32,
    pub cur_y: f32,
    pub active: bool,
    pub is_touch: bool,
}

/// The editor's windows and what they show: desktop and taskbar each open
/// in their own independent pure editor window.
#[derive(Default)]
pub(in crate::frontend) struct Editor {
    desktop_open: Option<Open>,
    desktop_opening: bool,
    taskbar_open: Option<Open>,
    taskbar_opening: bool,
    desktop_confirm_close: bool,
    taskbar_confirm_close: bool,
    desktop_closing_confirmed: bool,
    taskbar_closing_confirmed: bool,
    preset_import: Option<preset_share::PresetImportModal>,
    pub(in crate::frontend) preset_pick_target: Option<Monitor>,
    desktop_sheet: Sheet,
    taskbar_sheet: Sheet,
    desktop_scroll: ScrollHandle,
    taskbar_scroll: ScrollHandle,
    pub(in crate::frontend) subject: Monitor,
    sheet: Sheet,
    pub(super) device_drag: Option<DeviceDrag>,
    pub(super) device_row_bounds: Rc<RefCell<Vec<(String, Bounds<Pixels>)>>>,
    /// Accordion state for Taskbar Editor's right-column "Add device" categories:
    /// `None` / `Some("")` = all collapsed, `Some(kind)` = that category expanded.
    pub(super) add_device_expanded: Option<&'static str>,
    /// How far each page was scrolled when it was left.
    left_at: HashMap<(Monitor, Sheet), Point<Pixels>>,
    /// The devices the first page lists even with no reading left on, so
    /// that the last can be put back where it was taken off (`home`).
    listed: Vec<String>,
    /// The card over what was clicked on the stage (`card`).
    card: Option<card::Card>,
    /// The cards show what is done less often as well: from one to the next.
    card_more: bool,
    /// The text boxes of the names in the card (`names`).
    names: names::Fields,
    /// What was done last, said on the stage with the way back.
    said: Option<String>,
    history: history::History,
    /// The hint shown of those on how the editor is used (`tour`).
    tour: Option<tour::Hint>,
    /// What is behind the monitor on the stage; as the theme is until one
    /// is chosen.
    backdrop: Option<stage::Backdrop>,
    /// The width being dragged on the stage, or the gap between devices.
    stretching: Option<stage::Stretching>,
    spreading: Option<stage::Spreading>,
    /// A reading or a group pressed, and dragged once the pointer has moved
    /// (`arrange`).
    lifting: Option<lift::Lifting>,
    /// One was let go just now: the click that ends with it is no click.
    dropped: bool,
    /// The size the strip took when it was last laid out.
    strip: Rc<Cell<Option<(f32, f32)>>>,
    /// Where the groups and the values on the stage were when it was last
    /// laid out, from the monitor's top left corner.
    spots: Rc<RefCell<stage::Spots>>,
    values: Rc<RefCell<stage::Spots>>,
    /// The taskbar's monitor as drawn on the stage, and the choices as they
    /// would have either monitor look.
    bar: monitors::BarImage,
    shots: shots::Shots,
    /// What moves on the stage and on the page of groups as the monitor is
    /// arranged anew.
    glides: Rc<glide::Glides>,
    board_glides: Rc<glide::Glides>,
    /// The gap whose row the pointer is on: marked on the stage.
    pointed: Option<crate::settings::Gap>,
    /// The items of a number format of one's own are shown (isolated per editor window).
    desktop_format_open: bool,
    taskbar_format_open: bool,
    /// The families the monitor's text can be set in are listed.
    fonts: font::Chooser,
    /// What glides as the window draws: the main window steps its own.
    motions: shift::LiveMotions,
    sliders: HashMap<look::Slide, Entity<SliderState>>,
    offset: Option<Entity<SliderState>>,
    /// Its text boxes by name, made once each and kept while it is open.
    inputs: HashMap<&'static str, Entity<InputState>>,
    /// What listens to them and to the sliders.
    subscriptions: Vec<Subscription>,
    scroll: ScrollHandle,
    stage_scroll: ScrollHandle,
    /// The main window showed while this one was open: this one goes with it
    /// when it hides in the tray. Opened from a monitor's menu with no main
    /// window there, it stays by itself.
    main_shown: bool,
}

impl Editor {
    pub fn window(&self) -> Option<AnyWindowHandle> {
        self.window_for(self.subject)
            .or_else(|| self.desktop_window())
            .or_else(|| self.taskbar_window())
    }

    pub fn window_for(&self, monitor: Monitor) -> Option<AnyWindowHandle> {
        match monitor {
            Monitor::Desktop => self.desktop_window(),
            Monitor::Taskbar => self.taskbar_window(),
        }
    }

    pub fn desktop_window(&self) -> Option<AnyWindowHandle> {
        self.desktop_open.as_ref().map(|open| open.handle)
    }

    pub fn taskbar_window(&self) -> Option<AnyWindowHandle> {
        self.taskbar_open.as_ref().map(|open| open.handle)
    }

    fn any_open(&self) -> bool {
        self.desktop_open.is_some() || self.taskbar_open.is_some()
    }

    fn sheet_for(&self, monitor: Monitor) -> Sheet {
        match monitor {
            Monitor::Desktop => self.desktop_sheet,
            Monitor::Taskbar => self.taskbar_sheet,
        }
    }

    fn set_sheet_for(&mut self, monitor: Monitor, sheet: Sheet) {
        match monitor {
            Monitor::Desktop => self.desktop_sheet = sheet,
            Monitor::Taskbar => self.taskbar_sheet = sheet,
        }
    }

    fn scroll_for(&self, monitor: Monitor) -> ScrollHandle {
        match monitor {
            Monitor::Desktop => self.desktop_scroll.clone(),
            Monitor::Taskbar => self.taskbar_scroll.clone(),
        }
    }

    fn activate(&mut self, monitor: Monitor) {
        self.subject = monitor;
        self.sheet = self.sheet_for(monitor);
        self.scroll = self.scroll_for(monitor);
    }

    /// Goes to `sheet` of `monitor`, as far down as it was left.
    fn go(&mut self, monitor: Monitor, sheet: Sheet) {
        let old_sheet = self.sheet_for(monitor);
        let handle = self.scroll_for(monitor);
        if old_sheet != sheet {
            self.left_at.insert((monitor, old_sheet), handle.offset());
            self.set_sheet_for(monitor, sheet);
            let at = self.left_at.get(&(monitor, sheet)).copied();
            handle.set_offset(at.unwrap_or_default());
        }
        self.activate(monitor);
    }

    /// Scrolls the settings until what is at `bounds` is in the middle of
    /// them, as far as they go.
    pub fn scroll_to(&self, bounds: Bounds<Pixels>) {
        let handle = &self.scroll;
        let wanted = handle.offset().y - (bounds.center().y - handle.bounds().center().y);
        let offset = wanted.max(-handle.max_offset().y).min(px(0.));
        handle.set_offset(point(px(0.), offset));
    }

    /// A text box of the window by the name tests know it by.
    pub fn text_box(&self, name: &str) -> Option<Entity<InputState>> {
        self.inputs
            .get(name)
            .cloned()
            .or_else(|| self.names.text_box(name))
    }
}

/// The window's view: it draws one monitor's pure editor.
pub(in crate::frontend) struct EditorWindow {
    desktop: WeakEntity<Desktop>,
    focus: FocusHandle,
    pub(in crate::frontend) subject: Monitor,
    last_snapshot_seq: u64,
}

impl Render for EditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus.clone();
        let subject = self.subject;
        self.desktop
            .update(cx, |desktop, cx| {
                desktop.editor_view(subject, &focus, window, cx)
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl Desktop {
    /// Opens the independent editor of `monitor` at `sheet` (or brings its
    /// existing window to the front).
    pub(in crate::frontend) fn open_editor(
        &mut self,
        monitor: Monitor,
        sheet: Option<Sheet>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.show_in_editor(monitor, sheet, cx);
        if let Some(handle) = self.editor.window_for(monitor) {
            // A test instance's windows stay beneath the desktop's.
            let front = !self.options.test;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| {
                    window.set_window_title(&window_title(monitor));
                    if front {
                        window.activate_window();
                    }
                });
            });
            return;
        }
        let opening = match monitor {
            Monitor::Desktop => self.editor.desktop_opening,
            Monitor::Taskbar => self.editor.taskbar_opening,
        };
        if opening {
            return;
        }
        let flag: fn(&mut Desktop) -> &mut bool = match monitor {
            Monitor::Desktop => |this| &mut this.editor.desktop_opening,
            Monitor::Taskbar => |this| &mut this.editor.taskbar_opening,
        };
        let on_opened: fn(&mut Desktop, &Entity<EditorWindow>, &mut Window, &mut Context<Desktop>) =
            match monitor {
                Monitor::Desktop => Self::desktop_editor_opened,
                Monitor::Taskbar => Self::taskbar_editor_opened,
            };
        self.open_tool_window(
            ToolWindow {
                size: SIZE,
                least: LEAST,
                beside: self.main_visible(),
                creation: "monitor editor creation",
            },
            flag,
            move |desktop, focus| EditorWindow {
                desktop,
                focus,
                subject: monitor,
                last_snapshot_seq: 0,
            },
            on_opened,
            window,
            cx,
        );
    }

    /// Prepares `monitor`'s editor state before opening or focusing its window.
    fn show_in_editor(&mut self, monitor: Monitor, sheet: Option<Sheet>, cx: &mut Context<Self>) {
        let clamped = |s: Sheet| {
            if Sheet::for_monitor(monitor).contains(&s) {
                s
            } else {
                Sheet::Home
            }
        };
        let current = clamped(self.editor.sheet_for(monitor));
        self.editor.set_sheet_for(monitor, current);
        self.editor.activate(monitor);
        if let Some(sheet) = sheet {
            self.turn_sheet_for(monitor, clamped(sheet), cx);
            self.editor.scroll_for(monitor).set_offset(Point::default());
        } else if monitor == Monitor::Desktop && current == Sheet::Home {
            self.ensure_desk_designer_open(cx);
        }
        self.notify_editor(cx);
    }

    /// Opens or focuses `monitor`'s independent editor window.
    pub(in crate::frontend) fn turn_editor(
        &mut self,
        monitor: Monitor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_editor(monitor, None, window, cx);
    }

    /// Turns to `sheet` of the active monitor editor.
    fn turn_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        let subject = self.editor.subject;
        self.turn_sheet_for(subject, sheet, cx);
    }

    /// Turns to `sheet` of `monitor`'s editor window.
    pub(super) fn turn_sheet_for(
        &mut self,
        monitor: Monitor,
        sheet: Sheet,
        cx: &mut Context<Self>,
    ) {
        let sheet = if Sheet::for_monitor(monitor).contains(&sheet) {
            sheet
        } else {
            Sheet::Home
        };
        self.editor.go(monitor, sheet);
        self.editor.card = None;
        if monitor == Monitor::Desktop && sheet == Sheet::Home {
            self.ensure_desk_designer_open(cx);
        }
        self.notify_editor(cx);
    }

    /// Says on the stage what was just done, with the way back, until
    /// something else changes.
    fn say(&mut self, said: String, cx: &mut Context<Self>) {
        self.note_monitors();
        self.editor.said = Some(said);
        self.notify_editor(cx);
    }

    /// Whether the main window is there to see: not hidden in the tray.
    fn main_visible(&self) -> bool {
        self.host
            .get_window("main")
            .is_some_and(|main| main.is_visible().unwrap_or(false))
    }

    fn desktop_editor_opened(
        &mut self,
        view: &Entity<EditorWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor_opened(Monitor::Desktop, view, window, cx);
    }

    fn taskbar_editor_opened(
        &mut self,
        view: &Entity<EditorWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor_opened(Monitor::Taskbar, view, window, cx);
    }

    /// Takes up `monitor`'s window before its first frame.
    fn editor_opened(
        &mut self,
        monitor: Monitor,
        view: &Entity<EditorWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.observe_release(view, move |this, _, cx| this.editor_closed(monitor, cx))
            .detach();
        let opened = Open {
            handle: window.window_handle(),
            view: view.downgrade(),
        };
        match monitor {
            Monitor::Desktop => self.editor.desktop_open = Some(opened),
            Monitor::Taskbar => self.editor.taskbar_open = Some(opened),
        }
        self.editor.activate(monitor);
        self.editor
            .history
            .seed(monitor, &self.held.settings.settings);
        self.editor.main_shown = self.main_visible();
        if monitor == Monitor::Desktop && self.editor.desktop_sheet == Sheet::Home {
            self.ensure_desk_designer_open(cx);
        }
        self.style_editor_for(monitor, window, cx);
        let desktop_entity = cx.entity();
        let close_owner = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            close_owner
                .update(cx, |this, cx| {
                    this.request_close_editor(monitor, window, cx)
                })
                .unwrap_or(true)
        });
        let initial_seq = self.snapshot.as_ref().map_or(0, |s| s.seq);
        view.update(cx, |view, cx| {
            view.last_snapshot_seq = initial_seq;
            // Skip pure 1 Hz telemetry repaints on static editor tabs (Appearance,
            // Window & Hotkeys, Position & Interaction, Desktop Standard/Grid) to save
            // idle GPU/CPU power; interactive edits and settings changes still notify immediately.
            cx.observe(&desktop_entity, move |view, desktop, cx| {
                let d = desktop.read(cx);
                let seq = d.snapshot.as_ref().map_or(0, |s| s.seq);
                let snap_tick = seq != view.last_snapshot_seq;
                view.last_snapshot_seq = seq;
                if snap_tick && !d.editor_shows_live_telemetry(monitor) {
                    return;
                }
                cx.notify();
            })
            .detach();
            view.focus.focus(window, cx);
            // Much of what is clicked goes with the click: the window takes
            // the focus then, for its keys.
            cx.on_focus_lost(window, |view, window, cx| view.focus.focus(window, cx))
                .detach();
        });
    }

    /// Whether `monitor`'s currently active editor tab displays live 1 Hz readings.
    fn editor_shows_live_telemetry(&self, monitor: Monitor) -> bool {
        match (monitor, self.editor.sheet_for(monitor)) {
            (Monitor::Taskbar, Sheet::Home) => true,
            (Monitor::Desktop, Sheet::Home) => {
                self.monitors.desk_designer.as_ref().is_some_and(|ds| {
                    ds.minimal_mode && ds.minimal_form == crate::settings::MinimalLayoutForm::Strip
                })
            }
            _ => false,
        }
    }

    /// `monitor`'s window is gone.
    fn editor_closed(&mut self, monitor: Monitor, cx: &mut Context<Self>) {
        self.editor.history.clear(monitor);
        match monitor {
            Monitor::Desktop => {
                self.editor.desktop_open = None;
                self.editor.desktop_opening = false;
                self.editor.desktop_confirm_close = false;
                self.editor.desktop_closing_confirmed = false;
                self.editor.desktop_format_open = false;
                if self.monitors.desk_designer.take().is_some() {
                    crate::shell::main_wndproc::set_desk_designer_dirty(false);
                    self.sync_monitors(None, cx);
                }
            }
            Monitor::Taskbar => {
                self.editor.taskbar_open = None;
                self.editor.taskbar_opening = false;
                self.editor.taskbar_confirm_close = false;
                self.editor.taskbar_closing_confirmed = false;
                self.editor.taskbar_format_open = false;
                self.editor.add_device_expanded = None;
            }
        }
        self.overlay.color_picker = None;
        if !self.editor.any_open() {
            self.editor = Editor::default();
        } else {
            let remaining = if self.editor.desktop_open.is_some() {
                Monitor::Desktop
            } else {
                Monitor::Taskbar
            };
            self.editor.card = None;
            self.editor.tour = None;
            self.editor.lifting = None;
            self.editor.fonts.close();
            self.editor.activate(remaining);
        }
        cx.notify();
    }

    /// Gives `monitor`'s window the scale, title and frame of the main one.
    fn style_editor_for(&self, monitor: Monitor, window: &mut Window, cx: &mut Context<Self>) {
        appearance::apply_scale(self.nav.ui_scale, window, cx);
        window.set_window_title(&window_title(monitor));
        crate::platform::dark_frame(window, self.nav.palette.dark);
        window.refresh();
    }

    /// The theme, the language or the scale changed.
    pub(in crate::frontend) fn restyle_editor(&self, cx: &mut Context<Self>) {
        for monitor in [Monitor::Desktop, Monitor::Taskbar] {
            let Some(handle) = self.editor.window_for(monitor) else {
                continue;
            };
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.style_editor_for(monitor, window, cx));
                });
            });
        }
    }

    /// Draws all open editor windows again, and nothing of the main one.
    pub(in crate::frontend) fn notify_editor(&self, cx: &mut Context<Self>) {
        for open in [&self.editor.desktop_open, &self.editor.taskbar_open]
            .into_iter()
            .flatten()
        {
            let _ = open.view.update(cx, |_, cx| cx.notify());
        }
    }

    /// Follows the main window: hidden in the tray, it takes open editors along.
    pub(in crate::frontend) fn tick_editor(&mut self, cx: &mut Context<Self>) {
        let handles: Vec<AnyWindowHandle> =
            [self.editor.desktop_window(), self.editor.taskbar_window()]
                .into_iter()
                .flatten()
                .collect();
        if handles.is_empty() {
            return;
        }
        if self.main_visible() {
            self.editor.main_shown = true;
        } else if self.editor.main_shown {
            cx.defer(move |cx| {
                for handle in handles {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
            });
        }
    }

    // ---- The view ----------------------------------------------------------

    fn editor_view(
        &mut self,
        monitor: Monitor,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.editor.activate(monitor);
        self.editor.motions.tick(Instant::now(), cx);
        if monitor == Monitor::Desktop
            && let Some(ds) = self.monitors.desk_designer.as_mut()
            && ds.take_live_sync_needed()
        {
            // Defer window mutation out of `render()` to prevent re-entrant
            // window borrow failures (`remove_window` / `open_window`).
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = this.update(cx, |this, cx| this.sync_desk_monitor(cx));
            });
        }
        self.note_monitors();
        self.editor.device_row_bounds.borrow_mut().clear();
        let sheet = self.editor.sheet;
        let p = self.nav.palette;
        let width = f32::from(window.viewport_size().width);
        let embedded_designer = monitor == Monitor::Desktop && sheet == Sheet::Home;
        let title = self.editor_title(monitor, window, cx);
        let tabs = self.sheet_tabs(width, cx);
        let body = if embedded_designer {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .children(self.desk_designer_embedded(window, cx))
        } else {
            let two = width >= TWO_COLUMNS;
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(self.editor_settings_body(two, width - 2. * AROUND, window, cx))
        };
        self.editor.shots.tidy(window);
        if self.editor.motions.active() {
            window.request_animation_frame();
        }
        let view_id = match monitor {
            Monitor::Desktop => "monitor-editor-desktop",
            Monitor::Taskbar => "monitor-editor-taskbar",
        };
        div()
            .id(view_id)
            .size_full()
            .flex()
            .flex_col()
            .bg(p.background)
            .text_color(p.ink)
            .font_family(cx.theme().font_family.clone())
            .text_size(theme::font(13.))
            .line_height(theme::line_height())
            .track_focus(focus)
            .on_key_down(cx.listener(move |this, event, window, cx| {
                this.editor_key(monitor, event, window, cx);
            }))
            .child(title)
            .child(tabs)
            .child(body)
            .children(self.device_drag_ghost(monitor))
            .children(self.color_picker_layer(window, cx))
            .children(self.select_overlay(window, cx))
            .children(
                (monitor == Monitor::Desktop)
                    .then(|| self.desk_designer_save_as_modal(window, cx))
                    .flatten(),
            )
            .children(self.preset_import_modal(monitor, window, cx))
            .children(self.editor_close_confirm_overlay(monitor, window, cx))
            .when(self.editor_dragging(), |view| {
                view.child(self.editor_drag_capture(cx))
            })
            .into_any_element()
    }

    fn is_editor_dirty(&self, monitor: Monitor) -> bool {
        self.editor.history.is_dirty(
            monitor,
            &self.held.settings.settings,
            self.monitors.desk_designer.as_ref(),
        )
    }

    pub(in crate::frontend) fn mark_editor_saved(&mut self, monitor: Monitor) {
        self.editor
            .history
            .mark_saved(monitor, &self.held.settings.settings);
    }

    fn save_editor(&mut self, monitor: Monitor, window: &mut Window, cx: &mut Context<Self>) {
        if monitor == Monitor::Desktop
            && self
                .monitors
                .desk_designer
                .as_ref()
                .is_some_and(|ds| ds.is_dirty())
        {
            self.commit_desk_designer_ex(true, window, cx);
        }
        self.editor
            .history
            .mark_saved(monitor, &self.held.settings.settings);
        match monitor {
            Monitor::Desktop => self.editor.desktop_confirm_close = false,
            Monitor::Taskbar => self.editor.taskbar_confirm_close = false,
        }
        self.notify_editor(cx);
        cx.notify();
    }

    fn request_close_editor(
        &mut self,
        monitor: Monitor,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let confirmed = match monitor {
            Monitor::Desktop => self.editor.desktop_closing_confirmed,
            Monitor::Taskbar => self.editor.taskbar_closing_confirmed,
        };
        if confirmed || !self.is_editor_dirty(monitor) {
            return true;
        }
        match monitor {
            Monitor::Desktop => self.editor.desktop_confirm_close = true,
            Monitor::Taskbar => self.editor.taskbar_confirm_close = true,
        }
        self.notify_editor(cx);
        cx.notify();
        false
    }

    fn editor_close_confirm_overlay(
        &self,
        monitor: Monitor,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = match monitor {
            Monitor::Desktop => self.editor.desktop_confirm_close,
            Monitor::Taskbar => self.editor.taskbar_confirm_close,
        };
        if !open {
            return None;
        }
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
                .id("editor-close-confirm-scrim")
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
                        .w(px(400.))
                        .max_w(relative(0.9))
                        .p(px(20.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(p.stroke_strong)
                        .bg(widgets::solid(p.background))
                        .shadow(vec![shadow])
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(theme::font(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.ink)
                                        .child(label("components.editor.unsavedTitle")),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(12.5))
                                        .line_height(relative(1.52))
                                        .text_color(p.muted)
                                        .child(label("components.editor.unsavedBody")),
                                ),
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
                                        "editor-confirm-keep",
                                        label("components.editor.keepEditing"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            match monitor {
                                                Monitor::Desktop => {
                                                    this.editor.desktop_confirm_close = false
                                                }
                                                Monitor::Taskbar => {
                                                    this.editor.taskbar_confirm_close = false
                                                }
                                            }
                                            this.notify_editor(cx);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        "editor-confirm-discard",
                                        label("components.editor.discardAndClose"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .text_color(p.danger)
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.revert_monitor_to_baseline(monitor, window, cx);
                                            match monitor {
                                                Monitor::Desktop => {
                                                    this.editor.desktop_confirm_close = false;
                                                    this.editor.desktop_closing_confirmed = true;
                                                }
                                                Monitor::Taskbar => {
                                                    this.editor.taskbar_confirm_close = false;
                                                    this.editor.taskbar_closing_confirmed = true;
                                                }
                                            }
                                            window.remove_window();
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        "editor-confirm-save",
                                        label("components.editor.saveAndClose"),
                                        None,
                                        Tone::Accent,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.save_editor(monitor, window, cx);
                                            match monitor {
                                                Monitor::Desktop => {
                                                    this.editor.desktop_closing_confirmed = true;
                                                }
                                                Monitor::Taskbar => {
                                                    this.editor.taskbar_closing_confirmed = true;
                                                }
                                            }
                                            window.remove_window();
                                        },
                                    )),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Pure editor titlebar: static monitor editor title on the left,
    /// unified per-tab undo/redo + Save (and Save As for Desktop) + native window buttons on the right.
    fn editor_title(
        &self,
        monitor: Monitor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.nav.palette;
        let sheet = self.editor.sheet_for(monitor);
        let dirty = self.is_editor_dirty(monitor);
        let bar = |id: &'static str| {
            div()
                .id(id)
                .h_full()
                .window_control_area(WindowControlArea::Drag)
        };
        let export_btn = self
            .btn_small(
                "editor-title-export-preset",
                label("components.editor.presetShare.exportBtn"),
                None,
                Tone::Plain,
            )
            .tooltip(|window, cx| {
                widgets::tooltip(label("components.editor.presetShare.exportTip"), window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.export_monitor_preset(monitor, window, cx);
            }))
            .into_any_element();
        let import_btn = self
            .btn_small(
                "editor-title-import-preset",
                label("components.editor.presetShare.importBtn"),
                None,
                Tone::Plain,
            )
            .tooltip(|window, cx| {
                widgets::tooltip(label("components.editor.presetShare.importTip"), window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick_monitor_preset_to_import(monitor, window, cx);
            }))
            .into_any_element();
        let save_as_btn = (monitor == Monitor::Desktop && sheet == Sheet::Home).then(|| {
            self.btn_small(
                "editor-title-save-as",
                label("components.editor.saveAs"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_designer_save_as(window, cx);
            }))
            .into_any_element()
        });
        let save_btn = self
            .btn_small(
                "editor-title-save",
                label("components.editor.save"),
                None,
                if dirty { Tone::Accent } else { Tone::Plain },
            )
            .when(!dirty, |b| b.disabled(true).opacity(0.45).cursor_default())
            .when(dirty, |b| {
                b.on_click(cx.listener(move |this, _, window, cx| {
                    this.save_editor(monitor, window, cx);
                }))
            })
            .into_any_element();
        caption::drags_window(div().id("monitor-editor-title"))
            .h(px(TITLE))
            .flex_shrink_0()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(p.stroke)
            .child(
                bar("editor-title-lead")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .pl(px(16.))
                    .pr(px(12.))
                    .child(icon("PenIcon", p.accent).size(px(16.)).flex_shrink_0())
                    .child(
                        div()
                            .text_size(theme::font(14.))
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(window_title(monitor)),
                    ),
            )
            .child(bar("editor-title-rest").flex_1().min_w(px(16.)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .children(self.history_buttons_for(monitor, sheet, cx))
                    .child(export_btn)
                    .child(import_btn)
                    .children(save_as_btn)
                    .child(save_btn),
            )
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_none()
                    .pl(px(10.))
                    .children(caption::window_buttons(window, cx)),
            )
            .into_any_element()
    }

    /// The scrollable settings body beneath the fixed full-width tab strip.
    fn editor_settings_body(
        &mut self,
        two: bool,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let monitor = self.editor.subject;
        let sheet = self.editor.sheet;
        let (first, second) = match (sheet, monitor) {
            (Sheet::Home, Monitor::Taskbar) => self.taskbar_home_cards(two, room, window, cx),
            (Sheet::Text, Monitor::Desktop) => self.desk_text_cards(window, cx),
            (Sheet::Text, Monitor::Taskbar) => self.taskbar_look_cards(two, room, window, cx),
            (Sheet::Place, Monitor::Desktop) => self.desk_window_cards(window, cx),
            (Sheet::Place, Monitor::Taskbar) => self.bar_place_cards(window, cx),
            _ => (Vec::new(), Vec::new()),
        };
        let column = |cards: Vec<AnyElement>| {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(18.))
                .children(cards)
        };
        let cards = if two && !second.is_empty() {
            let first_part = if sheet == Sheet::Home {
                1.25
            } else {
                FIRST_PART
            };
            div()
                .flex()
                .items_start()
                .gap(px(AROUND))
                .child(column(first).flex_basis(px(0.)).flex_grow(first_part))
                .child(column(second).flex_basis(px(0.)).flex_grow(1.))
        } else {
            column(first.into_iter().chain(second).collect())
        };
        let scroll = self.editor.scroll.clone();
        div()
            .id("editor-settings-frame")
            .relative()
            .size_full()
            .child(
                div()
                    .id("editor-settings")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(div().px(px(AROUND)).pt(px(16.)).pb(px(22.)).child(cards)),
            )
            .child(scrollbar::scrollbar(
                "editor-settings-scrollbar",
                &scroll,
                self.nav.palette.dark,
            ))
            .into_any_element()
    }

    // ---- Input --------------------------------------------------------------

    fn editor_key(
        &mut self,
        monitor: Monitor,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.activate(monitor);
        let key = event.keystroke.key.as_str();
        // The list of a drop-down that does not hold the focus itself.
        if self.select_in(window) && self.select_key(key, window, cx) {
            cx.stop_propagation();
            return;
        }
        // A text box has steps of its own and keeps these to itself.
        let modifiers = event.keystroke.modifiers;
        if modifiers.control && !modifiers.alt && !modifiers.shift && key == "s" {
            if self.is_editor_dirty(monitor) {
                self.save_editor(monitor, window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if modifiers.control && !modifiers.alt && matches!(key, "z" | "y") {
            let sheet = self.editor.sheet_for(monitor);
            self.step_monitor_for(monitor, sheet, key == "z" && !modifiers.shift, window, cx);
            cx.stop_propagation();
            return;
        }
        if key != "escape" || modifiers.modified() {
            return;
        }
        if self.dismiss_preset_import_modal(cx) {
            cx.stop_propagation();
            return;
        }
        let confirm_open = match monitor {
            Monitor::Desktop => self.editor.desktop_confirm_close,
            Monitor::Taskbar => self.editor.taskbar_confirm_close,
        };
        if confirm_open {
            match monitor {
                Monitor::Desktop => self.editor.desktop_confirm_close = false,
                Monitor::Taskbar => self.editor.taskbar_confirm_close = false,
            }
            self.notify_editor(cx);
            cx.stop_propagation();
            return;
        }
        let embedded_designer =
            self.editor.subject == Monitor::Desktop && self.editor.sheet == Sheet::Home;
        if embedded_designer {
            if !self
                .monitors
                .desk_designer
                .as_mut()
                .is_some_and(|ds| ds.dismiss_modals())
            {
                return;
            }
        } else if self.overlay.color_picker.is_some() {
            self.close_color_picker(false, window, cx);
        } else if self.editor.fonts.open && self.editor.sheet == Sheet::Text {
            self.editor.fonts.close();
        } else {
            return;
        }
        self.notify_editor(cx);
        cx.stop_propagation();
    }

    /// Something is dragged that follows the pointer wherever it goes.
    fn editor_dragging(&self) -> bool {
        self.editor.stretching.is_some()
            || self.editor.spreading.is_some()
            || self.editor.lifting.is_some()
            || self.editor.device_drag.is_some()
            || self.overlay.color_picker.is_some()
            || self.overlay.slider_drag.is_some()
    }

    /// While something is dragged: follows the pointer and ends the drag on
    /// release wherever they happen, as the main window's splitters do
    /// (`drag_capture`).
    fn editor_drag_capture(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let desktop = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moving = desktop.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = moving.update(cx, |this, cx| {
                            if let Some(drag) = this.overlay.slider_drag.as_ref() {
                                if !drag.is_touch {
                                    if event.pressed_button != Some(MouseButton::Left) {
                                        this.handle_slider_release_outside(window, cx);
                                    } else {
                                        this.handle_slider_mouse_move(event.position.x, window, cx);
                                    }
                                }
                                return;
                            }
                            if let Some(dd) = this.editor.device_drag.as_ref() {
                                if !dd.is_touch {
                                    if event.pressed_button != Some(MouseButton::Left) {
                                        this.end_device_drag(cx);
                                    } else {
                                        this.follow_device_drag(event.position, window, cx);
                                    }
                                }
                                return;
                            }
                            // A move without the button: its release came
                            // before these listeners were there.
                            if event.pressed_button != Some(MouseButton::Left) {
                                this.end_editor_drag(window, cx);
                            } else {
                                this.follow_picker(event.position, window, cx);
                                this.follow_stretch(event.position, window, cx);
                                this.follow_spread(event.position, window, cx);
                                this.follow_lift(event.position, cx);
                            }
                        });
                    }
                });
                let ending = desktop.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let _ = ending.update(cx, |this, cx| {
                            if this
                                .overlay
                                .slider_drag
                                .as_ref()
                                .is_some_and(|d| !d.is_touch)
                            {
                                this.handle_slider_mouse_up(event.position.x, window, cx);
                                return;
                            }
                            if this
                                .editor
                                .device_drag
                                .as_ref()
                                .is_some_and(|d| !d.is_touch)
                            {
                                this.end_device_drag(cx);
                                return;
                            }
                            this.end_editor_drag(window, cx);
                        });
                    }
                });
                let touch_drag = desktop.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let _ = touch_drag.update(cx, |this, cx| match event.phase {
                        TouchPhase::Moved => {
                            if this.overlay.slider_drag.is_some() {
                                this.handle_slider_mouse_move(event.position.x, window, cx);
                                return;
                            }
                            if this.editor.device_drag.as_ref().is_some_and(|d| d.is_touch) {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.follow_device_drag(event.position, window, cx);
                                return;
                            }
                            this.follow_picker(event.position, window, cx);
                            this.follow_stretch(event.position, window, cx);
                            this.follow_spread(event.position, window, cx);
                            this.follow_lift(event.position, cx);
                        }
                        TouchPhase::Ended => {
                            if this.overlay.slider_drag.is_some() {
                                this.handle_slider_mouse_up(event.position.x, window, cx);
                                return;
                            }
                            if this.editor.device_drag.as_ref().is_some_and(|d| d.is_touch) {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.end_device_drag(cx);
                                return;
                            }
                            this.end_editor_drag(window, cx);
                        }
                        TouchPhase::Cancelled => {
                            if this.overlay.slider_drag.is_some() {
                                this.handle_slider_release_outside(window, cx);
                                return;
                            }
                            if this.editor.device_drag.as_ref().is_some_and(|d| d.is_touch) {
                                this.end_device_drag(cx);
                                return;
                            }
                            this.end_editor_drag(window, cx);
                        }
                        TouchPhase::Started => {}
                    });
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn end_editor_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_picker_drag(window, cx);
        let dropped = self.drop_lift(window, cx);
        let dev_dropped = self.editor.device_drag.take().is_some();
        let editor = &mut self.editor;
        let let_go =
            dev_dropped | editor.stretching.take().is_some() | editor.spreading.take().is_some();
        if dropped || let_go {
            cx.notify();
            self.notify_editor(cx);
        }
    }

    // ---- Tests ---------------------------------------------------------------

    /// The window as tests check it.
    pub(in crate::frontend) fn editor_state(&self, cx: &App) -> Value {
        let editor = &self.editor;
        let monitor = editor.subject;
        let open = editor.any_open();
        let sheet = editor.sheet_for(monitor);
        let scroll = editor.scroll_for(monitor);
        json!({
            "open": open,
            "desktopOpen": editor.desktop_open.is_some(),
            "taskbarOpen": editor.taskbar_open.is_some(),
            "monitor": match monitor {
                Monitor::Desktop => "desktop",
                Monitor::Taskbar => "taskbar",
            },
            "sheet": sheet.key(),
            "card": editor.card.as_ref().map(card::Card::test_state),
            "cardMore": editor.card_more,
            // Never the negative nought of a page at its top.
            "scrolled": f32::from(scroll.offset().y).round().abs(),
            "said": editor.said,
            "hint": editor.tour.map(tour::Hint::key),
            "steps": editor.history.ways_for(monitor, sheet, self.monitors.desk_designer.as_ref()),
            "looks": self.looks_test_state(monitor),
            "fonts": editor.fonts.open,
            "settingsScrolls": open
                && scroll.max_offset().y >= px(0.5),
            "names": editor.names.test_state(cx),
            "devices": self.device_test_state(monitor),
            "groups": self.groups_test_state(monitor),
            "drag": self.drag_test_state(),
            // Where the stage and the monitor on it are: neither moves while
            // a setting changes.
            "stage": self.nav.anchors.borrow().get("editor-stage").map(|stage| {
                [stage.left(), stage.top(), stage.size.width, stage.size.height]
                    .map(f32::from)
                    .map(f32::round)
            }),
        })
    }
}
