//! The first page of the editor: the styles as they look, the readings of
//! each device the monitor shows with the sets that replace them, how dense it
//! is, and the looks of one's own (`looks`).
use super::shots::{Frame, Pick, View};
use super::*;
use crate::frontend::monitors::{DeviceOrder, metric_color};
use crate::frontend::pages::components::TASKBAR_STYLES;
use crate::frontend::widgets::ButtonExt;
use crate::settings::Density;
use alcor_view_logic::reading_sets::{ReadingSet, same_readings};

/// How high the desktop's monitor shows at each density.
const DENSITY: f32 = 124.;
/// The least a picture of a panel of fixed width takes to show all of that.
const PANEL: f32 = 250.;
/// The names of the devices before their readings, in one column: the least
/// and the most it takes, and what is in it before a name.
const DEVICE: (f32, f32) = (92., 150.);
const MARK: f32 = 3. + 8.;
/// How wide the column of `names` is: a name goes on two lines, and the
/// widest word of any fits on one.
fn names_width(names: &[SharedString], window: &Window, cx: &App) -> f32 {
    let widest = names
        .iter()
        .flat_map(|name| name.split_whitespace())
        .map(|word| f32::from(theme::text_width(word, theme::font(13.), window, cx)))
        .fold(0., f32::max);
    // A little more than the word: a line broken at its very end would not
    // hold it.
    (MARK + widest.ceil() + 1.).clamp(DEVICE.0, DEVICE.1)
}

impl Desktop {
    /// The first page, in columns `room` wide: the look, and what the monitor
    /// shows. In one rather than `two`, that comes right under the styles.
    pub(super) fn home_cards(
        &mut self,
        (two, room): (bool, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let monitor = self.editor.subject;
        let (chosen, _) = self.monitor_readings(monitor);
        let sensors = self.chosen_sensor_bar(content::sensors_bar(monitor), chosen, cx);
        let shown = self.shown_card(monitor, window, cx);
        let shown_col: Vec<AnyElement> = sensors.into_iter().chain([shown]).collect();
        if monitor == Monitor::Desktop {
            let alcor = self.alcor_desktop_editor_cards(window, cx);
            let left = vec![alcor.mode, alcor.designer, alcor.presets];
            if two {
                return (left, shown_col);
            }
            return (left, shown_col);
        }
        let styles = self.bar_styles(room, window, cx);
        let heading = label("components.spacing.title");
        let density = self.density_card(heading, monitor, room, window, cx);
        // It comes and goes with the choices made: nothing over it moves.
        let looks = self.looks_card(monitor, room, window, cx);
        let own = std::iter::once(density).chain(looks);
        if two {
            let look = std::iter::once(styles).chain(own);
            (look.collect(), shown_col)
        } else {
            (vec![styles], shown_col.into_iter().chain(own).collect())
        }
    }

    /// `body` under a quiet heading with `controls` at its end.
    pub(super) fn headed(
        &self,
        heading: String,
        controls: Vec<AnyElement>,
        body: AnyElement,
    ) -> AnyElement {
        let p = self.nav.palette;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(12.))
                    .gap_y(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(60.))
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(heading),
                    )
                    .children(controls),
            )
            .child(body)
            .into_any_element()
    }

    /// The taskbar monitor's styles, each as its first readings look in it,
    /// in a column `room` wide.
    pub(super) fn bar_styles(
        &mut self,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = self.held.settings.taskbar_monitor.style;
        let choices = TASKBAR_STYLES
            .iter()
            .map(|&key| {
                let style = TaskbarStyle::from(key.to_owned());
                Pick {
                    key,
                    name: label(&format!("components.taskbar.style.{key}")),
                    patch: MonitorPatch::Taskbar(TaskbarMonitorPatch {
                        style: Some(style),
                        ..Default::default()
                    }),
                    on: style == chosen,
                }
            })
            .collect();
        let (view, frame) = (View::First(2, 1), Frame::new(room, Frame::BAR));
        let choices = self.editor_picks("taskbarStyle", choices, &view, frame, window, cx);
        self.headed(label("components.taskbar.style.title"), Vec::new(), choices)
    }

    /// Compact, standard or loose, each as the monitor's first groups look so
    /// dense, in a column `room` wide: another puts back the gaps set by hand.
    pub(super) fn density_card(
        &mut self,
        heading: String,
        monitor: Monitor,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = &self.held.settings;
        let (now, high) = match monitor {
            Monitor::Desktop => (settings.desktop_monitor.density, DENSITY),
            Monitor::Taskbar => (settings.taskbar_monitor.density(), Frame::BAR),
        };
        let choices = Density::ALL
            .into_iter()
            .map(|density| Pick {
                key: density.name(),
                name: label(&format!("components.spacing.{}", density.name())),
                patch: spacing::density_patch(monitor, density),
                on: density == now,
            })
            .collect();
        let desktop = &settings.desktop_monitor;
        let strip = desktop.layout == DeskLayout::Strip;
        // The panel of these is as wide with few readings as with many.
        let wide = !strip && !desktop.style.blocks();
        let of_desktop = monitor == Monitor::Desktop;
        // Drawn as large as each other, for the gaps to compare.
        let frame = Frame {
            whole: false,
            least: if of_desktop && wide { PANEL } else { 150. },
            ..Frame::new(room, high)
        };
        // Two groups, for what is between them; all of both in a strip.
        let view = View::First(2, if of_desktop && strip { 1 } else { 2 });
        let choices = self.editor_picks("density", choices, &view, frame, window, cx);
        self.headed(heading, Vec::new(), choices)
    }

    /// Reorders two adjacent shown devices on `monitor` via ↑/↓ controls.
    fn move_shown_device(
        &mut self,
        monitor: Monitor,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut shown: Vec<_> = self
            .editor_devices(monitor)
            .into_iter()
            .filter(|d| d.shown())
            .collect();
        if from >= shown.len() || to >= shown.len() || from == to {
            return;
        }
        shown.swap(from, to);
        let next: Vec<String> = shown
            .into_iter()
            .flat_map(|device| {
                device
                    .choices
                    .into_iter()
                    .filter(|c| c.on)
                    .map(|c| c.reading.text())
            })
            .collect();
        self.choose_metrics(monitor, next, window, cx);
        self.notify_editor(cx);
    }

    /// Updates live vertical drag reordering of a device row, swapping with neighbors
    /// smoothly as the pointer/finger crosses their midpoints.
    pub(super) fn follow_device_drag(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur_y = f32::from(pos.y);
        let Some(drag) = self.editor.device_drag.as_mut() else {
            return;
        };
        drag.cur_y = cur_y;
        if !drag.active && (cur_y - drag.start_y).abs() >= 6.0 {
            drag.active = true;
        }
        if !drag.active {
            return;
        }
        let monitor = drag.monitor;
        let key = drag.key.clone();
        let shown_keys: Vec<String> = self
            .editor_devices(monitor)
            .into_iter()
            .filter(|d| d.shown())
            .map(|d| d.key)
            .collect();
        let Some(cur_idx) = shown_keys.iter().position(|k| k == &key) else {
            self.notify_editor(cx);
            return;
        };
        let bounds = self.editor.device_row_bounds.borrow();
        let mid_of = |target_key: &str| -> Option<f32> {
            bounds
                .iter()
                .find(|(k, _)| k == target_key)
                .map(|(_, b)| f32::from(b.origin.y) + f32::from(b.size.height) * 0.5)
        };
        let swap_to =
            if cur_idx > 0 && mid_of(&shown_keys[cur_idx - 1]).is_some_and(|mid| cur_y < mid) {
                Some(cur_idx - 1)
            } else if cur_idx + 1 < shown_keys.len()
                && mid_of(&shown_keys[cur_idx + 1]).is_some_and(|mid| cur_y > mid)
            {
                Some(cur_idx + 1)
            } else {
                None
            };
        drop(bounds);
        if let Some(target_idx) = swap_to {
            self.move_shown_device(monitor, cur_idx, target_idx, window, cx);
        } else {
            self.notify_editor(cx);
        }
    }

    pub(super) fn end_device_drag(&mut self, cx: &mut Context<Self>) {
        if self.editor.device_drag.take().is_some() {
            cx.notify();
            self.notify_editor(cx);
        }
    }

    /// Removes all readings belonging to `device_key`, returning the device to "Add device".
    fn remove_shown_device(
        &mut self,
        monitor: Monitor,
        device_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (chosen, _) = self.monitor_readings(monitor);
        let remaining: Vec<String> = chosen
            .iter()
            .filter(|r| r.device_key() != device_key)
            .map(Reading::text)
            .collect();
        if remaining.is_empty() {
            return;
        }
        self.editor.listed.retain(|k| k != device_key);
        self.choose_metrics(monitor, remaining, window, cx);
    }

    /// Full 2-line floating lifted card rendered while dragging a device row
    /// (matching Desktop Monitor Minimal Strip's full-card drag experience).
    pub(super) fn device_drag_ghost(&self, monitor: Monitor) -> Option<AnyElement> {
        let drag = self
            .editor
            .device_drag
            .as_ref()
            .filter(|d| d.active && d.monitor == monitor)?;
        let p = self.nav.palette;
        let top = (drag.cur_y - drag.offset_y).max(4.);
        let shadow = BoxShadow {
            color: hsla(0., 0., 0., if p.dark { 0.48 } else { 0.16 }),
            offset: point(px(0.), px(8.)),
            blur_radius: px(20.),
            spread_radius: px(-3.),
            inset: false,
        };
        let chip_els: Vec<AnyElement> = drag
            .chips
            .iter()
            .map(|(text, on)| {
                div()
                    .h(px(super::parts::CHIP))
                    .px(px(9.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if *on { p.accent } else { p.stroke })
                    .bg(if *on {
                        p.accent.opacity(if p.dark { 0.22 } else { 0.12 })
                    } else {
                        p.layer_strong
                    })
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(theme::font(12.))
                    .text_color(if *on { p.ink } else { p.muted })
                    .child(if *on { "✓" } else { "+" })
                    .child(text.clone())
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .absolute()
                .left(px(drag.fixed_left))
                .top(px(top))
                .w(px(drag.width.max(240.)))
                .min_h(px(drag.height.max(68.)))
                .px(px(14.))
                .py(px(11.))
                .rounded(px(9.))
                .bg(p.layer)
                .border_2()
                .border_color(p.accent)
                .shadow(vec![shadow])
                .flex()
                .flex_col()
                .gap(px(9.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(theme::font(12.))
                                        .text_color(p.accent)
                                        .child("⋮⋮"),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(3.))
                                        .h(px(14.))
                                        .rounded(px(1.5))
                                        .bg(metric_color(drag.metric, p)),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(theme::LABEL_WEIGHT)
                                        .text_color(p.ink)
                                        .child(drag.title.clone()),
                                )
                                .when(!drag.subtitle.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(theme::font(11.5))
                                            .text_color(p.muted)
                                            .child(drag.subtitle.clone()),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .size(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(theme::font(12.))
                                .text_color(p.faint)
                                .child("×"),
                        ),
                )
                .child(
                    div()
                        .pl(px(24.))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(chip_els),
                )
                .into_any_element(),
        )
    }

    /// The devices the monitor shows, each as a clean 2-line card (full readable device
    /// header with mouse+touch drag handle & × remove button on top, wrapped reading chips below).
    pub(super) fn shown_card(
        &self,
        monitor: Monitor,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.nav.palette;
        let devices = self.editor_devices(monitor);
        let listed: Vec<_> = devices
            .into_iter()
            .filter(|device| device.shown())
            .collect();
        let shown_keys: Vec<String> = listed.iter().map(|d| d.key.clone()).collect();
        let shown_total = shown_keys.len();
        let dragging_key = self
            .editor
            .device_drag
            .as_ref()
            .filter(|d| d.active)
            .map(|d| d.key.as_str());
        let mut rows = listed
            .iter()
            .map(|device| {
                let name = device.title.clone();
                let detail = device.detail.clone();
                let show_sub = !detail.is_empty() && detail != name;
                let mut tip = name.clone();
                if show_sub {
                    tip = format!("{tip}\n{detail}");
                }
                let shown_pos = shown_keys.iter().position(|k| k == &device.key);
                let can_drag = shown_total > 1 && shown_pos.is_some();
                let can_remove = shown_total > 1;
                let is_dragging_this = dragging_key == Some(device.key.as_str());
                let key_remove = device.key.clone();
                let remove_btn = div()
                    .id(SharedString::from(format!("dev-rm-{}", device.key)))
                    .size(px(22.))
                    .rounded(px(5.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(theme::font(13.))
                    .text_color(if can_remove { p.muted } else { p.faint })
                    .when(!can_remove, |d| d.opacity(0.35))
                    .when(can_remove, |d| {
                        d.cursor_pointer()
                            .hover(move |s| {
                                s.bg(p.danger.opacity(if p.dark { 0.22 } else { 0.12 }))
                                    .text_color(p.danger)
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.remove_shown_device(monitor, &key_remove, window, cx);
                            }))
                    })
                    .child("×");

                let row_bounds_store = self.editor.device_row_bounds.clone();
                let key_bounds = device.key.clone();
                let key_mouse = device.key.clone();
                let title_mouse = name.clone();
                let sub_mouse = if show_sub {
                    detail.clone()
                } else {
                    String::new()
                };
                let chips_mouse: Vec<(String, bool)> = device
                    .choices
                    .iter()
                    .map(|c| (c.text.clone(), c.on))
                    .collect();
                let metric_mouse = device.metric;
                let key_touch = device.key.clone();
                let title_touch = name.clone();
                let sub_touch = sub_mouse.clone();
                let chips_touch = chips_mouse.clone();
                let metric_touch = device.metric;
                let touch_owner = cx.entity().downgrade();

                let header = div()
                    .id(SharedString::from(format!("home-{}", device.key)))
                    .relative()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .when(can_drag, |d| {
                        d.cursor_grab().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                let row_b = this
                                    .editor
                                    .device_row_bounds
                                    .borrow()
                                    .iter()
                                    .find(|(k, _)| k == &key_mouse)
                                    .map(|(_, b)| *b);
                                let (bx, by, bw, bh) = row_b.map_or(
                                    (
                                        f32::from(ev.position.x) - 100.,
                                        f32::from(ev.position.y) - 18.,
                                        360.,
                                        76.,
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
                                this.editor.device_drag = Some(DeviceDrag {
                                    monitor,
                                    key: key_mouse.clone(),
                                    title: title_mouse.clone(),
                                    subtitle: sub_mouse.clone(),
                                    chips: chips_mouse.clone(),
                                    metric: metric_mouse,
                                    start_y: f32::from(ev.position.y),
                                    offset_y: (f32::from(ev.position.y) - by).clamp(8., 44.),
                                    fixed_left: bx,
                                    width: bw,
                                    height: bh,
                                    cur_y: f32::from(ev.position.y),
                                    active: false,
                                    is_touch: false,
                                });
                                cx.notify();
                                this.notify_editor(cx);
                            }),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("home-title-{}", device.key)))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(can_drag, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_size(theme::font(12.))
                                        .text_color(p.faint)
                                        .child("⋮⋮"),
                                )
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(3.))
                                    .h(px(14.))
                                    .rounded(px(1.5))
                                    .bg(metric_color(device.metric, p)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(theme::LABEL_WEIGHT)
                                    .text_color(p.ink)
                                    .child(name),
                            )
                            .when(show_sub, |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(theme::font(11.5))
                                        .text_color(p.muted)
                                        .child(detail),
                                )
                            })
                            .tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx)),
                    )
                    .child(remove_btn)
                    .when(can_drag, |d| {
                        d.child(
                            canvas(
                                |bounds, _, _| bounds,
                                move |bounds, _, window, _| {
                                    let owner = touch_owner.clone();
                                    let key_t = key_touch.clone();
                                    let title_t = title_touch.clone();
                                    let sub_t = sub_touch.clone();
                                    let chips_t = chips_touch.clone();
                                    window.on_mouse_event(
                                        move |ev: &TouchDragEvent, phase, window, cx| {
                                            if phase == DispatchPhase::Bubble
                                                && ev.phase == TouchPhase::Started
                                                && !window.default_prevented()
                                                && bounds.contains(&ev.position)
                                            {
                                                // Leave × remove button on the right untouched for taps.
                                                if f32::from(ev.position.x)
                                                    >= f32::from(bounds.right()) - 34.0
                                                {
                                                    return;
                                                }
                                                let mut claimed = false;
                                                let _ = owner.update(cx, |this, cx| {
                                                    let row_b = this
                                                        .editor
                                                        .device_row_bounds
                                                        .borrow()
                                                        .iter()
                                                        .find(|(k, _)| k == &key_t)
                                                        .map(|(_, b)| *b);
                                                    let (bx, by, bw, bh) = row_b.map_or(
                                                        (
                                                            f32::from(bounds.origin.x),
                                                            f32::from(bounds.origin.y),
                                                            f32::from(bounds.size.width),
                                                            76.,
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
                                                    this.editor.device_drag = Some(DeviceDrag {
                                                        monitor,
                                                        key: key_t.clone(),
                                                        title: title_t.clone(),
                                                        subtitle: sub_t.clone(),
                                                        chips: chips_t.clone(),
                                                        metric: metric_touch,
                                                        start_y: f32::from(ev.position.y),
                                                        offset_y: (f32::from(ev.position.y) - by)
                                                            .clamp(8., 44.),
                                                        fixed_left: bx,
                                                        width: bw,
                                                        height: bh,
                                                        cur_y: f32::from(ev.position.y),
                                                        active: false,
                                                        is_touch: true,
                                                    });
                                                    claimed = true;
                                                    cx.notify();
                                                    this.notify_editor(cx);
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
                    });

                div()
                    .relative()
                    .px(px(14.))
                    .py(px(11.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .when(is_dragging_this, |d| {
                        d.opacity(0.28).bg(p.accent.opacity(0.08))
                    })
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                row_bounds_store
                                    .borrow_mut()
                                    .push((key_bounds.clone(), bounds));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(header)
                    .child(
                        div()
                            .pl(px(if can_drag { 24. } else { 11. }))
                            .child(self.reading_chips(monitor, device, cx)),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            rows.push(self.editor_note(label("components.editor.empty")));
        }
        let card = self.editor_card(None, rows);
        let hint = (shown_total > 1).then(|| {
            div()
                .text_size(theme::font(11.5))
                .text_color(p.muted)
                .child(label("components.alcor.minimal.stripDragHint"))
                .into_any_element()
        });
        self.headed(
            label("components.metrics.title"),
            hint.into_iter().collect(),
            card,
        )
    }

    /// The sets of readings to put in place of those shown.
    fn set_chips(
        &self,
        monitor: Monitor,
        offered: &[Reading],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.nav.palette;
        let (chosen, _) = self.monitor_readings(monitor);
        let sets = match monitor {
            Monitor::Desktop => ReadingSet::DESKTOP,
            Monitor::Taskbar => ReadingSet::TASKBAR,
        };
        let show_game = self.held.settings.alcor.game_features_shown_elsewhere();
        let chips = sets.into_iter().filter_map(|set| {
            if set == ReadingSet::Gaming && !show_game {
                return None;
            }
            let readings = set.readings(offered);
            if readings.is_empty() {
                return None;
            }
            let on = same_readings(chosen, &readings);
            let id = SharedString::from(format!("set-{}", set.key()));
            let name = label(&format!("components.editor.set.{}", set.key()));
            Some(
                self.btn_small(id.clone(), name.clone(), None, Tone::Plain)
                    .accessibility_label(format!(
                        "{}: {name}",
                        label("components.editor.set.title")
                    ))
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .when(on, |chip| {
                        chip.border_color(p.accent).bg(p.accent.opacity(0.12))
                    })
                    .children(self.editor_anchor(id))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !on {
                            this.put_set(monitor, set, readings.clone(), window, cx);
                        }
                    })),
            )
        });
        let chips = chips.collect::<Vec<_>>();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .mr(px(2.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("components.editor.set.title")),
            )
            .children(chips)
            .into_any_element()
    }

    /// Has `monitor` show the `readings` of `set` alone, in the order its
    /// devices were arranged in.
    fn put_set(
        &mut self,
        monitor: Monitor,
        set: ReadingSet,
        readings: Vec<Reading>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, order) = self.monitor_readings(monitor);
        let positions = DeviceOrder::saved(order, &readings);
        let readings = positions.readings(self.snapshot.as_deref(), order, readings);
        let readings = readings.iter().map(Reading::text).collect();
        self.editor.listed.clear();
        self.choose_metrics(monitor, readings, window, cx);
        let name = label(&format!("components.editor.set.{}", set.key()));
        self.say(tr!("components.editor.said.set", name = name), cx);
    }
}
