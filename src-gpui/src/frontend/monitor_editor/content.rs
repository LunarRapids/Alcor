//! What a monitor shows, in its editor: the readings each device offers, to
//! show or not, and the names and the looks that the card of a reading or of
//! a group sets.
use super::arrange::Subject;
use super::names::{Name, Named};
use super::*;
use crate::frontend::layout::anchor_probe;
use crate::frontend::monitors::{
    DeviceOrder, Kind, arranged, metric_key, option_name, sensor_backed,
};
use crate::frontend::pages::components::OptionRow;
use crate::settings::{DeskArrange, DeskStyle, DesktopMonitor, desk_name_of};
use alcor_view_logic::desk_blocks::Block;

const CHIP_GAP: f32 = 6.;

/// A reading of a device, to show or not.
pub(super) struct Choice {
    pub metric: Metric,
    pub reading: Reading,
    /// The same reading under the device's own key, where it can also be
    /// saved so (`OptionRow::alias`).
    alias: Option<Reading>,
    pub text: String,
    pub on: bool,
    /// The monitor's readings with this one added or taken away.
    pub next: Vec<String>,
}

impl Choice {
    fn is(&self, reading: &Reading) -> bool {
        self.saved_as().any(|of| of == reading)
    }

    /// What the monitor can have it saved as.
    pub(super) fn saved_as(&self) -> impl Iterator<Item = &Reading> {
        std::iter::once(&self.reading).chain(&self.alias)
    }
}

/// A device in the list, or one that can be added to it.
pub(super) struct Device {
    /// What its settings are kept under (`Reading::device_key`).
    pub key: String,
    /// The kind that supplies its choices and their order.
    pub kind: &'static str,
    pub title: String,
    /// What tells it apart, for its tip.
    pub detail: String,
    pub metric: Metric,
    pub choices: Vec<Choice>,
}

impl Device {
    fn drag_key(&self) -> &str {
        if self.kind == "disk" {
            &self.key
        } else {
            self.kind
        }
    }

    pub(super) fn shown(&self) -> bool {
        self.choices.iter().any(|choice| choice.on)
    }
}

/// The devices of `rows`, options of one kind: a row's readings go to one
/// device each unless their blocks on the desktop differ (the battery, the
/// time since the start), and rows that share one (the fans) become its
/// readings.
fn gathered(
    kind: &'static str,
    rows: &[OptionRow],
    choice: impl Fn(&OptionRow, Metric) -> Choice,
) -> Vec<Device> {
    let mut devices: Vec<Device> = Vec::new();
    for row in rows {
        for &metric in &row.metrics {
            let choice = choice(row, metric);
            let key = choice.reading.device_key();
            if let Some(device) = devices.iter_mut().find(|device| device.key == key) {
                device.choices.push(choice);
            } else {
                devices.push(Device {
                    key,
                    kind,
                    title: row.title.clone(),
                    detail: row.detail.clone(),
                    metric,
                    choices: vec![choice],
                });
            }
        }
    }
    let sundry = kind == "other";
    if kind == "gpu" && devices.len() > 1 {
        for (i, device) in devices.iter_mut().enumerate() {
            let model = device.title.clone();
            device.title = format!("GPU {i}");
            device.detail = model;
        }
    }
    for device in &mut devices {
        if sundry {
            // They share a row: named for themselves.
            device.title = label(&format!(
                "components.metric.{}.name",
                metric_key(device.metric)
            ));
        } else if device.metric == Metric::BoardFan {
            device.title = label("components.metric.boardFan.short");
            device.detail = String::new();
        }
    }
    devices
}

/// The name of `usual`, a block without names of its own.
fn title_field(usual: &Block) -> Name {
    Name {
        of: Named::DeskDevice,
        key: usual.key.clone(),
        caption: label("components.editor.card.name"),
        usual: usual.title.clone(),
    }
}

/// What tests know the bar about the kernel sensors by.
pub(super) fn sensors_bar(monitor: Monitor) -> &'static str {
    match monitor {
        Monitor::Taskbar => "taskbar-sensors",
        Monitor::Desktop => "desk-sensors",
    }
}

/// What leads the chip of a reading that could show, and of one that does.
const READING: [&str; 2] = ["PlusIcon", "CheckIcon"];

impl Desktop {
    /// The devices `monitor` shows or can show, in its order.
    pub(super) fn editor_devices(&self, monitor: Monitor) -> Vec<Device> {
        let (chosen, order) = self.monitor_readings(monitor);
        let positions = DeviceOrder::saved(order, chosen);
        let mut devices = arranged(order)
            .iter()
            .flat_map(|kind: &Kind| {
                let rows = self.option_rows(kind, chosen);
                let rows_differ = rows.len() > 1 && kind.key == "board";
                gathered(kind.key, &rows, |row, metric| {
                    let (reading, on, next) = self.toggled(chosen, order, &positions, row, metric);
                    Choice {
                        metric,
                        reading,
                        alias: row
                            .alias
                            .clone()
                            .map(|device| Reading::of(metric, Some(device))),
                        text: if rows_differ {
                            row.title.clone()
                        } else {
                            option_name(metric)
                        },
                        on,
                        next,
                    }
                })
            })
            .collect::<Vec<_>>();
        devices.sort_by_key(|device| positions.rank(device.drag_key()));
        devices
    }

    /// What `monitor` shows, in its order, each kind of device named once,
    /// and how many devices they are.
    pub(in crate::frontend) fn monitor_shows(&self, monitor: Monitor) -> (Vec<String>, usize) {
        let mut names: Vec<String> = Vec::new();
        let mut count = 0;
        for device in self.editor_devices(monitor) {
            if !device.shown() {
                continue;
            }
            count += 1;
            let name = match device.kind {
                // Named for themselves in the list already.
                "board" | "other" => device.title,
                kind => label(&format!("components.metric.{kind}.name")),
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        (names, count)
    }

    /// Unique `(device_kind, localized_name)` pairs currently shown on `monitor`.
    pub(in crate::frontend) fn monitor_metric_kinds(
        &self,
        monitor: Monitor,
    ) -> Vec<(&'static str, String)> {
        if monitor == Monitor::Desktop {
            let mut seen: Vec<(&'static str, String)> = Vec::new();
            let mut push_cat = |raw: &str| {
                let low = raw.to_ascii_lowercase();
                let base = low.split(':').next().unwrap_or(low.as_str());
                let (kind, name): (&'static str, String) =
                    if base == "cpu" || base.starts_with("cpu") {
                        ("cpu", label("components.metric.cpu.name"))
                    } else if base == "gpu" || base.starts_with("gpu") {
                        ("gpu", label("components.metric.gpu.name"))
                    } else if base == "memory" || base.starts_with("memory") {
                        ("memory", label("components.metric.memory.name"))
                    } else if base == "disk" || base.starts_with("disk") {
                        ("disk", label("components.metric.disk.name"))
                    } else if base == "network" || base.starts_with("network") {
                        ("network", label("components.metric.network.name"))
                    } else if base == "npu" || base.starts_with("npu") {
                        ("npu", label("components.metric.npu.name"))
                    } else if base == "battery" || base.starts_with("battery") {
                        ("battery", label("components.metric.battery.name"))
                    } else if base == "fps" || base.starts_with("fps") {
                        ("fps", label("components.alcor.desk.catFps"))
                    } else if base == "time" || base == "clock" {
                        ("time", label("components.metrics.group.time"))
                    } else if base == "board"
                        || base == "motherboard"
                        || base.starts_with("fan")
                        || base.starts_with("temp")
                    {
                        ("board", label("components.metrics.group.board"))
                    } else {
                        return;
                    };
                if !seen.iter().any(|(k, _)| *k == kind) {
                    seen.push((kind, name));
                }
            };

            let alcor = &self.held.settings.alcor;
            let show_fps = alcor.game_features_enabled;
            let (is_minimal, min_form, strip_groups, modules) =
                if let Some(ds) = self.monitors.desk_designer.as_ref() {
                    (
                        ds.minimal_mode,
                        ds.minimal_form,
                        ds.strip_groups.as_slice(),
                        ds.modules.as_slice(),
                    )
                } else {
                    let mods = if alcor.desktop_minimal_mode {
                        alcor.desktop_minimal_modules.as_slice()
                    } else {
                        alcor.desktop_modules.as_slice()
                    };
                    (
                        alcor.desktop_minimal_mode,
                        alcor.desktop_minimal_form,
                        alcor.desktop_minimal_strip_groups.as_slice(),
                        mods,
                    )
                };

            if is_minimal && min_form == crate::settings::MinimalLayoutForm::Strip {
                for grp in strip_groups {
                    if grp.metrics.is_empty() {
                        continue;
                    }
                    if grp.cat.eq_ignore_ascii_case("fps") && !show_fps {
                        continue;
                    }
                    push_cat(&grp.cat);
                }
            } else if !modules.is_empty() {
                for m in modules {
                    match &m.kind {
                        crate::settings::DeskModuleKind::Group { cat, .. } => {
                            if cat.eq_ignore_ascii_case("fps") && !show_fps {
                                continue;
                            }
                            push_cat(cat);
                        }
                        crate::settings::DeskModuleKind::Curve { metric }
                        | crate::settings::DeskModuleKind::Kpi { metric } => {
                            if metric.to_ascii_lowercase().starts_with("fps") && !show_fps {
                                continue;
                            }
                            push_cat(metric);
                        }
                    }
                }
            }
            if !seen.is_empty() {
                return seen;
            }
        }
        let mut seen: Vec<(&'static str, String)> = Vec::new();
        for device in self.editor_devices(monitor) {
            if !device.shown() {
                continue;
            }
            let name = match device.kind {
                "board" | "other" => device.title,
                kind => label(&format!("components.metric.{kind}.name")),
            };
            if !seen.iter().any(|(_, existing)| existing == &name) {
                seen.push((device.kind, name));
            }
        }
        seen
    }

    /// The device `reading` is of, and which of its choices it is.
    pub(super) fn device_of(&self, monitor: Monitor, reading: &Reading) -> Option<(Device, usize)> {
        self.editor_devices(monitor).into_iter().find_map(|device| {
            let at = device
                .choices
                .iter()
                .position(|choice| choice.is(reading))?;
            Some((device, at))
        })
    }

    pub(super) fn device_test_state(&self, monitor: Monitor) -> Value {
        let devices = self.editor_devices(monitor);
        let (shown, more): (Vec<_>, Vec<_>) = devices.iter().partition(|device| device.shown());
        json!({
            "shown": shown.iter().map(|device| json!({
                "key": device.key,
                "readings": device.choices.iter().filter(|choice| choice.on)
                    .map(|choice| choice.reading.text()).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "more": more.iter().map(|device| &device.key).collect::<Vec<_>>(),
        })
    }

    /// The readings of `device`: a click shows one or no longer does, and one
    /// not shown can be dragged to where it is to go.
    pub(super) fn reading_chips(
        &self,
        monitor: Monitor,
        device: &Device,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on_count = device.choices.iter().filter(|c| c.on).count();
        let chips = device.choices.iter().map(|choice| {
            let id = SharedString::from(format!("reading-{}", choice.reading.text()));
            let sensors = sensor_backed(choice.metric)
                && self
                    .preview_gauges(std::slice::from_ref(&choice.reading))
                    .first()
                    .is_some_and(|gauge| self.needs_sensors(gauge));
            let name = choice.text.clone();
            let next = choice.next.clone();
            let is_sole_active = choice.on && on_count <= 1;
            self.toggle_chip(id.clone(), READING, name.clone(), choice.on)
                .accessibility_label(if sensors {
                    format!("{} {name} {}", device.title, label("common.sensorGap.tag"))
                } else {
                    format!("{} {name}", device.title)
                })
                .when(sensors, |chip| {
                    chip.child(self.sensor_mark(format!("{id}-sensors").into()))
                })
                .children(self.editor_anchor(id))
                .on_click(cx.listener(move |this, _, window, cx| {
                    // Prevent unchecking the last active reading of a device into a 0-item ghost row;
                    // use the row's × button to remove the device back to "Add device".
                    if is_sole_active {
                        return;
                    }
                    this.choose_metrics(monitor, next.clone(), window, cx);
                }))
        });
        let chips = chips.collect::<Vec<_>>();
        div()
            .flex()
            .flex_wrap()
            .gap(px(CHIP_GAP))
            .children(chips)
            .into_any_element()
    }

    /// Has `chip`, which stands for `reading`, dragged to the monitor or to
    /// one of its groups.
    pub(super) fn droppable(&self, chip: Button, reading: Reading, cx: &Context<Self>) -> Button {
        chip.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let name = this.full_name(&reading);
                this.take_hold(Subject::Reading(reading.clone()), name, event.position, cx);
            }),
        )
    }

    /// Categorized collapsible accordion card for devices not yet shown on `monitor`
    /// (matching Desktop Monitor Minimal Strip's right-column grouped library).
    pub(super) fn add_devices_accordion_card(
        &self,
        monitor: Monitor,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.nav.palette;
        let devices = self.editor_devices(monitor);
        let more: Vec<Device> = devices.into_iter().filter(|d| !d.shown()).collect();
        if more.is_empty() {
            return None;
        }
        const KIND_ORDER: [&str; 10] = [
            "cpu", "gpu", "memory", "npu", "disk", "network", "board", "battery", "time", "other",
        ];
        let mut groups: Vec<(&'static str, Vec<&Device>)> = Vec::new();
        for &kind in &KIND_ORDER {
            let items: Vec<&Device> = more.iter().filter(|d| d.kind == kind).collect();
            if !items.is_empty() {
                groups.push((kind, items));
            }
        }
        // Catch any unknown kind just in case.
        let extras: Vec<&Device> = more
            .iter()
            .filter(|d| !KIND_ORDER.contains(&d.kind))
            .collect();
        if !extras.is_empty() {
            groups.push(("other", extras));
        }
        if groups.is_empty() {
            return None;
        }

        let active_expanded: Option<&'static str> = match self.editor.add_device_expanded {
            None | Some("") => None,
            Some(k) if groups.iter().any(|(gk, _)| *gk == k) => Some(k),
            Some(_) => None,
        };

        let add_lbl = label("components.editor.add");
        let cards: Vec<AnyElement> = groups
            .into_iter()
            .map(|(kind, items)| {
                let open = active_expanded == Some(kind);
                let dot_color = match kind {
                    "cpu" => p.cpu,
                    "gpu" => p.gpu,
                    "memory" => p.memory,
                    "disk" => p.io,
                    "network" => p.network,
                    "battery" => p.battery,
                    "npu" => p.npu,
                    _ => p.accent,
                };
                let cat_title = label(&format!("components.metrics.group.{kind}"));
                let count_text = format!("{}", items.len());
                let badge_bg = if open {
                    p.accent.opacity(if p.dark { 0.20 } else { 0.12 })
                } else {
                    p.layer_strong
                };
                let badge_fg = if open { p.accent } else { p.muted };

                let header = div()
                    .id(SharedString::from(format!("add-dev-group-{kind}")))
                    .w_full()
                    .px(px(12.))
                    .py(px(9.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.editor.add_device_expanded = if open { Some("") } else { Some(kind) };
                        this.notify_editor(cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .w(px(12.))
                                    .text_size(theme::font(11.))
                                    .text_color(p.muted)
                                    .child(if open { "▾" } else { "▸" }),
                            )
                            .child(
                                div()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(dot_color)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(theme::font(12.5))
                                    .font_weight(theme::LABEL_WEIGHT)
                                    .text_color(p.ink)
                                    .truncate()
                                    .child(cat_title),
                            ),
                    )
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(1.5))
                            .rounded(px(5.))
                            .bg(badge_bg)
                            .text_size(theme::font(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(badge_fg)
                            .flex_shrink_0()
                            .child(count_text),
                    );

                let rows: Vec<AnyElement> = if open {
                    items
                        .into_iter()
                        .map(|device| {
                            let id = SharedString::from(format!("add-{}", device.key));
                            let first = &device.choices[0];
                            let next = first.next.clone();
                            let detail = device.detail.clone();
                            let title = device.title.clone();
                            let show_detail = !detail.is_empty() && detail != title;
                            div()
                                .id(id.clone())
                                .relative()
                                .w_full()
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(p.stroke)
                                .bg(p.background)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.hover).border_color(p.accent.opacity(0.45)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .when(!detail.is_empty(), |el| {
                                    let tip = detail.clone();
                                    el.tooltip(move |window, cx| {
                                        widgets::tooltip(tip.clone(), window, cx)
                                    })
                                })
                                .children(self.editor_anchor(id))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.choose_metrics(monitor, next.clone(), window, cx);
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(theme::font(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.ink)
                                                .truncate()
                                                .child(title),
                                        )
                                        .when(show_detail, |d| {
                                            d.child(
                                                div()
                                                    .text_size(theme::font(11.))
                                                    .text_color(p.muted)
                                                    .truncate()
                                                    .child(detail),
                                            )
                                        }),
                                )
                                .child(icon("PlusIcon", p.accent).size(px(13.)).flex_shrink_0())
                                .into_any_element()
                        })
                        .collect()
                } else {
                    Vec::new()
                };

                div()
                    .w_full()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if open {
                        p.accent.opacity(0.45)
                    } else {
                        p.stroke
                    })
                    .bg(p.layer)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(header)
                    .when(open && !rows.is_empty(), |d| {
                        d.child(
                            div()
                                .border_t_1()
                                .border_color(p.stroke)
                                .px(px(10.))
                                .pt(px(8.))
                                .pb(px(10.))
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .children(rows),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        Some(
            self.headed(
                add_lbl,
                Vec::new(),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(cards)
                    .into_any_element(),
            ),
        )
    }

    /// The devices the monitor does not show: a click adds one with its
    /// first reading.
    pub(super) fn more_devices(
        &self,
        monitor: Monitor,
        more: &[Device],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let add = label("components.editor.add");
        let chips = more.iter().map(|device| {
            let id = SharedString::from(format!("add-{}", device.key));
            let first = &device.choices[0];
            let next = first.next.clone();
            let detail = device.detail.clone();
            let chip = self
                .btn_small(
                    id.clone(),
                    device.title.clone(),
                    Some("PlusIcon"),
                    Tone::Plain,
                )
                .relative()
                .h(px(super::parts::CHIP))
                .flex_none()
                .max_w_full()
                .accessibility_label(format!("{add}: {}", device.title))
                .when(!detail.is_empty(), |chip| {
                    chip.tooltip(move |window, cx| widgets::tooltip(detail.clone(), window, cx))
                })
                .children(self.editor_anchor(id));
            chip.on_click(cx.listener(move |this, _, window, cx| {
                this.choose_metrics(monitor, next.clone(), window, cx);
            }))
        });
        let chips = chips.collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(self.nav.palette.muted)
                    .child(add),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(CHIP_GAP))
                    .children(chips),
            )
            .into_any_element()
    }

    // ---- Of a card ---------------------------------------------------------

    /// The block of the desktop monitor's group at `group`, as it is and as
    /// it would be without names of its own; none in a style without blocks.
    pub(super) fn group_block(&self, group: usize) -> Option<(Block, Block)> {
        let look = &self.held.settings.desktop_monitor;
        if !look.style.blocks() {
            return None;
        }
        let usual = DesktopMonitor {
            titles: Default::default(),
            names: Default::default(),
            ..look.clone()
        };
        let of = |look: &DesktopMonitor| self.desk_blocks(look).into_iter().nth(group);
        of(look).zip(of(&usual))
    }

    /// The names that can be given to `reading`, of the group at `group`: on
    /// the desktop where its style shows them, on the taskbar a pair's and
    /// those of its rates.
    pub(super) fn reading_fields(
        &self,
        monitor: Monitor,
        group: usize,
        reading: &Reading,
    ) -> Names {
        let paired = reading.rate.is_none() && reading.metric.paired();
        let halves = if paired {
            reading.halves()
        } else {
            vec![reading.clone()]
        };
        let caption = |half: &Reading| {
            arrange::rate_name(half).unwrap_or_else(|| label("components.editor.card.name"))
        };
        let settings = &self.held.settings;
        let key = reading.text();
        let (fields, swapped) =
            match monitor {
                Monitor::Taskbar => {
                    let look = &settings.taskbar_monitor;
                    let usual = self.usual_name(&key);
                    let name = look.names.get(&key).unwrap_or(&usual).clone();
                    let mut fields = vec![Name {
                        of: Named::Taskbar,
                        key: key.clone(),
                        caption: label("components.editor.card.name"),
                        usual,
                    }];
                    let gauges = self.preview_gauges(std::slice::from_ref(reading));
                    let marks = gauges.iter().flat_map(|gauge| &gauge.parts);
                    // Each of a pair goes by the pair's name and its mark.
                    fields.extend(halves.iter().zip(marks).filter(|_| paired).map(
                        |(half, part)| Name {
                            of: Named::Taskbar,
                            key: half.text(),
                            caption: caption(half),
                            usual: format!("{name}{}", part.mark),
                        },
                    ));
                    (fields, &look.swapped)
                }
                Monitor::Desktop => {
                    let look = &settings.desktop_monitor;
                    let fields = self.group_block(group).map(|(block, usual)| {
                        // One that stands under the group's name alone goes by
                        // that.
                        let lead = &usual.main[0];
                        let bare = usual.main.len() == 1
                            && lead.key == desk_name_of(reading, 0)
                            && lead.mark.is_empty()
                            && (block.arrange == DeskArrange::Lead
                                || look.style == DeskStyle::Matrix);
                        if bare {
                            return vec![title_field(&usual)];
                        }
                        let fields = halves.iter().filter_map(|half| {
                            let key = desk_name_of(half, 0);
                            let usual = usual.cells().find(|value| value.key == key)?;
                            Some(Name {
                                of: Named::DeskValue,
                                key,
                                caption: caption(half),
                                usual: usual.name.clone(),
                            })
                        });
                        fields.collect()
                    });
                    (fields.unwrap_or_default(), &look.swapped)
                }
            };
        let pair = paired.then(|| (key.clone(), swapped.contains(&key)));
        Names { fields, pair }
    }

    /// The name of the group at `group`, where the monitor shows one.
    pub(super) fn group_field(&self, monitor: Monitor, group: usize) -> Names {
        let block = match monitor {
            Monitor::Desktop => self.group_block(group),
            Monitor::Taskbar => None,
        };
        Names {
            fields: block.iter().map(|(_, usual)| title_field(usual)).collect(),
            pair: None,
        }
    }

    /// ⇅ for a pair of rates: which of the two comes first.
    pub(super) fn swap_button(
        &self,
        monitor: Monitor,
        key: String,
        on: bool,
        cx: &Context<Self>,
    ) -> Button {
        let p = self.nav.palette;
        let tip = label("components.desktop.devices.swap");
        let id = SharedString::from(format!("swap-{key}"));
        self.btn_small(id.clone(), "", Some("SwapIcon"), Tone::Ghost)
            .relative()
            .flex_none()
            .accessibility_label(tip.clone())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx))
            .when(on, |swap| {
                swap.text_color(p.accent).bg(p.accent.opacity(0.12))
            })
            .child(anchor_probe(id, self.nav.anchors.clone()))
            .on_click(cx.listener(move |this, _, window, cx| {
                // This pair alone: another turned just before and not saved
                // (its save failed) is not saved with it.
                let swap = Some([(key.clone(), !on)].into());
                let patch = match monitor {
                    Monitor::Desktop => MonitorPatch::Desktop(DesktopMonitorPatch {
                        swap,
                        ..Default::default()
                    }),
                    Monitor::Taskbar => MonitorPatch::Taskbar(TaskbarMonitorPatch {
                        swap,
                        ..Default::default()
                    }),
                };
                this.change_monitor(patch, window, cx);
            }))
    }
}

/// The names a card sets, and the pair of rates it is of (the key it is
/// swapped under, and whether it is).
#[derive(Default)]
pub(super) struct Names {
    pub fields: Vec<Name>,
    pub pair: Option<(String, bool)>,
}

#[cfg(test)]
mod tests {
    use super::{Choice, gathered};
    use crate::frontend::pages::components::OptionRow;
    use crate::settings::{Metric, Reading};

    fn row(title: &str, device: Option<&str>, metrics: &[Metric]) -> OptionRow {
        OptionRow {
            title: title.into(),
            detail: String::new(),
            device: device.map(str::to_owned),
            alias: None,
            metrics: metrics.to_vec(),
        }
    }

    fn devices(kind: &'static str, rows: &[OptionRow]) -> Vec<(String, usize)> {
        gathered(kind, rows, |row, metric| Choice {
            metric,
            reading: Reading::of(metric, row.device.clone()),
            alias: None,
            text: String::new(),
            on: false,
            next: Vec::new(),
        })
        .into_iter()
        .map(|device| (device.key, device.choices.len()))
        .collect()
    }

    /// A device a row, but the battery and the time since the start, which
    /// share one, and the fans, each with one of its own.
    #[test]
    fn options_gather_into_the_devices_the_monitor_draws() {
        let disk = [Metric::Disk, Metric::DiskActive, Metric::DiskTemperature];
        assert_eq!(
            devices(
                "disk",
                &[row("disk", None, &disk), row("disk-0", Some("C:"), &disk)]
            ),
            [("disk".to_owned(), 3), ("disk@C:".to_owned(), 3)]
        );
        assert_eq!(
            devices(
                "other",
                &[row(
                    "other",
                    None,
                    &[Metric::Battery, Metric::BatteryPower, Metric::Uptime]
                )]
            ),
            [("battery".to_owned(), 2), ("uptime".to_owned(), 1)]
        );
        assert_eq!(
            devices(
                "board",
                &[
                    row("board", None, &[Metric::BoardFan]),
                    row("board-0", Some("fan:0"), &[Metric::BoardFan]),
                    row("board-1", Some("fan:1"), &[Metric::BoardFan]),
                ]
            ),
            [("fan".to_owned(), 3)]
        );
    }
}
