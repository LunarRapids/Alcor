//! How the taskbar monitor looks and where it is, in its editor: how its
//! readings stand, its text and its colours, and the display, the end of the
//! taskbar and the offset it has. Its styles are on the first page (`home`).
use super::look::Slide;
use super::spacing;
use super::*;
use crate::frontend::pages::components::{TaskbarChoice, display_choices};
use crate::frontend::state::ColorTarget;
use crate::settings::{
    Align, BarGraph, BarPlate, ColorMode, Density, Gap, Separator, TaskbarMonitor, TaskbarPlace,
    TaskbarSize, TaskbarWidthMode,
};

impl Desktop {
    /// Segments that change one field of the taskbar monitor's: a text
    /// (`components.taskbar.*`), the field changed and whether it is so now
    /// for each.
    fn bar_segments(
        &self,
        id: &'static str,
        choices: Vec<(&str, TaskbarMonitorPatch, bool)>,
        cx: &Context<Self>,
    ) -> AnyElement {
        self.monitor_segments(
            id,
            choices
                .into_iter()
                .map(|(text, patch, on)| {
                    (
                        label(&format!("components.taskbar.{text}")),
                        MonitorPatch::Taskbar(patch),
                        on,
                    )
                })
                .collect(),
            cx,
        )
    }

    /// What the taskbar monitor shows of a reading the pointer rests on.
    pub(super) fn bar_card_card(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let title = "components.taskbar.card.title";
        let toggle = self.setting_toggle(
            "editor-taskbarCard",
            title,
            self.held.settings.taskbar_monitor.card,
            |on| {
                AppCommand::SetTaskbarMonitor(TaskbarMonitorPatch {
                    card: Some(on),
                    ..Default::default()
                })
            },
            window,
            cx,
        );
        let desc = label("components.taskbar.card.desc");
        let row = self.editor_row(label(title), Some(desc), vec![toggle]);
        self.editor_card(None, vec![row])
    }

    /// Compact segmented rows for Taskbar layout & shape (`行数` / `图形` / `背景` / `对齐` / `分隔符`),
    /// replacing oversized clipped/overlapping preview boxes.
    fn bar_compact_shape_rows(
        &self,
        monitor: &TaskbarMonitor,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if monitor.style == TaskbarStyle::Labels {
            let lines = self.bar_segments(
                "setting-taskbarRows",
                [("rows.two", 2u8), ("rows.one", 1u8)]
                    .into_iter()
                    .map(|(text, value)| {
                        (
                            text,
                            TaskbarMonitorPatch {
                                rows: Some(value),
                                ..Default::default()
                            },
                            monitor.rows.clamp(1, 2) == value,
                        )
                    })
                    .collect(),
                cx,
            );
            rows.push(self.editor_row(label("components.taskbar.rows.title"), None, vec![lines]));
        }
        let graphs = self.monitor_segments(
            "setting-taskbarGraph",
            [
                ("components.desktop.graph.curve", BarGraph::Curve),
                ("components.desktop.graph.bar", BarGraph::Bar),
                ("components.desktop.graph.none", BarGraph::None),
            ]
            .into_iter()
            .map(|(text, graph)| {
                (
                    label(text),
                    MonitorPatch::Taskbar(TaskbarMonitorPatch {
                        graph: Some(graph),
                        ..Default::default()
                    }),
                    monitor.graph() == graph,
                )
            })
            .collect(),
            cx,
        );
        rows.push(self.editor_row(label("components.desktop.graph.title"), None, vec![graphs]));

        let plates = self.bar_segments(
            "setting-taskbarPlate",
            [
                ("plate.card", BarPlate::Card),
                ("plate.capsule", BarPlate::Capsule),
                ("plate.none", BarPlate::None),
            ]
            .into_iter()
            .map(|(text, plate)| {
                (
                    text,
                    TaskbarMonitorPatch {
                        plate: Some(plate),
                        ..Default::default()
                    },
                    monitor.plate() == plate,
                )
            })
            .collect(),
            cx,
        );
        rows.push(self.editor_row(label("components.taskbar.plate.title"), None, vec![plates]));

        if self.bar_aligns() {
            let align = self.monitor_segments(
                "setting-taskbarAlign",
                [
                    ("components.spacing.align.auto", Align::Auto),
                    ("components.spacing.align.left", Align::Left),
                    ("components.spacing.align.center", Align::Center),
                    ("components.spacing.align.right", Align::Right),
                ]
                .into_iter()
                .map(|(text, side)| {
                    (
                        label(text),
                        MonitorPatch::Taskbar(TaskbarMonitorPatch {
                            align: Some(side),
                            ..Default::default()
                        }),
                        monitor.align == side,
                    )
                })
                .collect(),
                cx,
            );
            rows.push(self.editor_row(label("components.spacing.align.title"), None, vec![align]));
        }

        let sep = self.monitor_segments(
            "setting-taskbarSeparator",
            [
                ("components.spacing.separator.none", Separator::None),
                ("components.spacing.separator.line", Separator::Line),
                ("components.spacing.separator.dot", Separator::Dot),
            ]
            .into_iter()
            .map(|(text, sep)| {
                (
                    label(text),
                    MonitorPatch::Taskbar(TaskbarMonitorPatch {
                        separator: Some(sep),
                        ..Default::default()
                    }),
                    monitor.separator == sep,
                )
            })
            .collect(),
            cx,
        );
        rows.push(self.editor_row(label("components.spacing.separator.title"), None, vec![sep]));
        rows
    }

    /// Tab 1 of the Taskbar Monitor Editor (`样式与内容`): aligned with Desktop Monitor's
    /// left-arrange / right-library workflow —
    /// Left: Style previews + Active readings (drag-to-reorder + ↑/↓ + metric toggles).
    /// Right: Compact layout shape controls + Categorized collapsible "Add device" accordion.
    pub(super) fn taskbar_home_cards(
        &mut self,
        two: bool,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let left_room = if two {
            (room - AROUND) * (1.25 / 2.25)
        } else {
            room
        };
        let styles = self.bar_styles(left_room, window, cx);
        let (chosen, _) = self.monitor_readings(Monitor::Taskbar);
        let sensors = self.chosen_sensor_bar(content::sensors_bar(Monitor::Taskbar), chosen, cx);
        let shown = self.shown_card(Monitor::Taskbar, window, cx);
        let mut left = vec![styles];
        left.extend(sensors);
        left.push(shown);

        let monitor = self.held.settings.taskbar_monitor.clone();
        let dress_rows = self.bar_compact_shape_rows(&monitor, cx);
        let mut right = Vec::new();
        if !dress_rows.is_empty() {
            right.push(
                self.editor_card(Some(label("components.editor.sheet.barShape")), dress_rows),
            );
        }
        if let Some(add_card) = self.add_devices_accordion_card(Monitor::Taskbar, cx) {
            right.push(add_card);
        }
        (left, right)
    }

    /// Tab 2 of the Taskbar Monitor Editor (`外观与格式`): aligned symmetrically with
    /// Desktop Monitor's `外观与排版` — left = Colors/Opacity + Spacing (visual appearance);
    /// right = Text (Font/Size/Weight) + Number format.
    pub(super) fn taskbar_look_cards(
        &mut self,
        _two: bool,
        _room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let (text_and_format, mut appearance) = self.bar_text_cards(window, cx);
        let settings = self.held.settings.settings.clone();
        let cur_density = settings.taskbar_monitor.density();
        let density_seg = self.monitor_segments(
            "setting-taskbarDensity",
            Density::ALL
                .into_iter()
                .map(|density| {
                    (
                        label(&format!("components.spacing.{}", density.name())),
                        spacing::density_patch(Monitor::Taskbar, density),
                        density == cur_density,
                    )
                })
                .collect(),
            cx,
        );
        let mut gap_rows = vec![self.editor_row(
            label("components.spacing.overall"),
            Some(label("components.spacing.desc")),
            vec![density_seg],
        )];
        for gap in Gap::ALL {
            if Slide::Gap(Monitor::Taskbar, gap).usual(&settings).is_some() {
                gap_rows.push(self.slide_row(Slide::Gap(Monitor::Taskbar, gap), window, cx));
            }
        }
        appearance.push(self.editor_card(Some(label("components.spacing.title")), gap_rows));
        (appearance, text_and_format)
    }

    /// The taskbar monitor's text and how its numbers are written, and its
    /// colours.
    pub(super) fn bar_text_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let monitor = self.held.settings.taskbar_monitor.clone();
        let mut text = vec![self.font_part(window, cx)];
        text.extend(self.bar_text_rows(&monitor, cx));
        let text = self.editor_card(Some(label("components.editor.look.text")), text);
        let width_mode = self.bar_segments(
            "setting-taskbarWidthMode",
            [
                ("width.auto", TaskbarWidthMode::Auto),
                ("width.uniform", TaskbarWidthMode::Uniform),
            ]
            .into_iter()
            .map(|(text, mode)| {
                let patch = TaskbarMonitorPatch {
                    width_mode: Some(mode),
                    ..Default::default()
                };
                (text, patch, monitor.width_mode == mode)
            })
            .collect(),
            cx,
        );
        let width_slider = self.slide_row(Slide::BarCardWidth, window, cx);
        let width_card = self.editor_card(
            Some(label("components.taskbar.width.title")),
            vec![
                self.editor_row(
                    label("components.taskbar.width.modeTitle"),
                    Some(label("components.taskbar.width.modeDesc")),
                    vec![width_mode],
                ),
                width_slider,
            ],
        );
        let mut first = vec![text, width_card];
        first.push(self.format_card(Monitor::Taskbar, cx));
        let mut colors = self.bar_color_rows(&monitor, cx);
        colors.push(self.slide_row(Slide::BarOpacity, window, cx));
        let colors = self.editor_card(Some(label("components.editor.look.colors")), colors);
        (first, vec![colors])
    }

    /// How the taskbar monitor's readings stand: in how many lines, with what
    /// drawn of them and behind them, to which side, and with what between two
    /// groups.
    pub(super) fn bar_shape_cards(
        &mut self,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let monitor = self.held.settings.taskbar_monitor.clone();
        let rows = self.bar_dress_rows(&monitor, room, window, cx);
        vec![self.editor_card(None, rows)]
    }

    fn bar_text_rows(&self, monitor: &TaskbarMonitor, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let size = self.bar_segments(
            "setting-taskbarSize",
            [
                ("size.xsmall", TaskbarSize::XSmall),
                ("size.small", TaskbarSize::Small),
                ("size.medium", TaskbarSize::Medium),
                ("size.large", TaskbarSize::Large),
                ("size.xlarge", TaskbarSize::XLarge),
            ]
            .into_iter()
            .map(|(text, size)| {
                let patch = TaskbarMonitorPatch {
                    size: Some(size),
                    ..Default::default()
                };
                (text, patch, monitor.size == size)
            })
            .collect(),
            cx,
        );
        let bold = monitor.font_weight >= 600;
        let weight = self.bar_segments(
            "setting-taskbarFontWeight",
            [
                ("fontWeight.standard", 0u16, !bold),
                ("fontWeight.bold", 700, bold),
            ]
            .into_iter()
            .map(|(text, weight, on)| {
                let patch = TaskbarMonitorPatch {
                    font_weight: Some(weight),
                    ..Default::default()
                };
                (text, patch, on)
            })
            .collect(),
            cx,
        );
        vec![
            self.editor_row(label("components.taskbar.size.title"), None, vec![size]),
            self.editor_row(
                label("components.taskbar.fontWeight.title"),
                None,
                vec![weight],
            ),
        ]
    }

    fn bar_color_rows(&self, monitor: &TaskbarMonitor, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let labels = self.bar_segments(
            "setting-taskbarLabelColor",
            [
                ("labelColor.system", ColorMode::Monochrome),
                ("labelColor.device", ColorMode::Colored),
                ("labelColor.custom", ColorMode::Custom),
            ]
            .into_iter()
            .map(|(text, mode)| {
                let patch = TaskbarMonitorPatch {
                    label_color_mode: Some(mode),
                    ..Default::default()
                };
                (text, patch, monitor.label_color_mode == mode)
            })
            .collect(),
            cx,
        );
        let label_pick = (monitor.label_color_mode == ColorMode::Custom).then(|| {
            self.color_swatch_button(
                ColorTarget::TaskbarLabel,
                label("components.taskbar.labelColor.pick"),
                &monitor.label_color,
                cx,
            )
        });
        let values = self.bar_segments(
            "setting-taskbarColor",
            [
                ("color.ink", ColorMode::Monochrome),
                ("color.tone", ColorMode::Colored),
                ("color.custom", ColorMode::Custom),
            ]
            .into_iter()
            .map(|(text, mode)| {
                let patch = TaskbarMonitorPatch {
                    value_color_mode: Some(mode),
                    ..Default::default()
                };
                (text, patch, monitor.value_color_mode == mode)
            })
            .collect(),
            cx,
        );
        let value_pick = (monitor.value_color_mode == ColorMode::Custom).then(|| {
            self.color_swatch_button(
                ColorTarget::TaskbarValue,
                label("components.taskbar.color.pick"),
                &monitor.value_color,
                cx,
            )
        });
        vec![
            self.editor_row(
                label("components.taskbar.labelColor.title"),
                None,
                label_pick.into_iter().chain([labels]).collect(),
            ),
            self.editor_row(
                label("components.taskbar.color.title"),
                Some(label("components.taskbar.color.desc")),
                value_pick.into_iter().chain([values]).collect(),
            ),
        ]
    }

    /// Where the taskbar monitor is.
    pub(super) fn bar_place_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let monitor = &self.held.settings.taskbar_monitor;
        let choices = display_choices(&monitor.display, true);
        let chosen = choices.iter().position(|(key, _)| *key == monitor.display);
        let (keys, names): (Vec<_>, Vec<_>) = choices.into_iter().unzip();
        let place = crate::shell::taskbar_place(monitor);
        let display = self.select(
            "components-taskbar-display",
            label("components.taskbar.display.title"),
            names,
            chosen,
            false,
            move |this, index, window, cx| {
                if let Some(key) = keys.get(index) {
                    this.taskbar_choice(TaskbarChoice::Display(key.clone()), window, cx);
                }
            },
            cx,
        );
        let ends = self.bar_segments(
            "setting-taskbarPlace",
            [
                ("place.start", TaskbarPlace::Start),
                ("place.tray", TaskbarPlace::Tray),
            ]
            .into_iter()
            .map(|(text, end)| {
                let patch = TaskbarMonitorPatch {
                    place: Some(end),
                    ..Default::default()
                };
                (text, patch, place == end)
            })
            .collect(),
            cx,
        );
        let offset = self.offset_row(window, cx);
        let place = vec![
            self.editor_row(
                label("components.taskbar.display.title"),
                Some(label("components.taskbar.display.desc")),
                vec![display],
            ),
            self.editor_row(
                label("components.editor.place.end"),
                Some(label("components.taskbar.place.desc")),
                vec![ends],
            ),
        ];
        let distance = vec![offset];
        let place = self.editor_card(Some(label("components.editor.sheet.place")), place);
        let distance = self.editor_card(None, distance);
        let interactions = self.alcor_taskbar_interaction_element(window, cx);
        (vec![place, distance], vec![interactions])
    }
}
