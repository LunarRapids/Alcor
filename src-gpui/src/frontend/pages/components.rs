//! Components: the parts of Alcor that stay on the desktop outside its
//! window: the tray, the desktop monitor, the taskbar monitor and, as it
//! arrives, the lookout. Each available component has a section of its
//! settings, and the limits that colour their readings one of their own
//! (`thresholds`); a planned one is listed with what it will be. A list of
//! the sections on the left follows the scroll (`section_rail`).
mod alcor;
mod desk_designer;
mod names;
mod offset;
mod swap;
mod thresholds;
mod value_format;

pub(in crate::frontend) use desk_designer::DeskDesignerState;
pub(in crate::frontend) use names::NAME_BOX;

use super::section_rail::{RailEntry, RailSection, SectionCard};
use super::*;
use crate::frontend::monitors::{
    Kind, Monitor, PagePreviews, absent_name, arrange, arranged, device_kind, devices,
    main_gpu_key, metric_color, metric_key, offered, with_kinds, with_metrics,
};
use crate::frontend::reorder::{Flow, Lift, Lifted, Unseen};
use crate::frontend::shift;
use crate::frontend::widgets::Tone;
use crate::settings::{
    DeskStyle, Metric, Reading, TaskbarStyle, TrayIcon, TrayMenu,
};

/// A component of the page: its key (`components.*` texts), its icon and
/// whether it is available yet. Settings of a component that ships go in a
/// section of its own, before the planned ones.
pub(in crate::frontend) struct Component {
    pub key: &'static str,
    pub glyph: &'static str,
    pub available: bool,
}

pub(in crate::frontend) const COMPONENTS: [Component; 3] = [
    Component {
        key: "tray",
        glyph: "TrayIcon",
        available: true,
    },
    Component {
        key: "desktop",
        glyph: "ComputerIcon",
        available: true,
    },
    Component {
        key: "taskbar",
        glyph: "GaugeIcon",
        available: true,
    },
];

/// The width of the device names beside the options.
const NAME_COLUMN: f32 = 240.;
/// An option to check, and the space between options across and down.
const OPTION: f32 = 32.;
const OPTION_GAP: f32 = 4.;
const OPTION_LINE_GAP: f32 = 2.;
/// What a block of options reaches past the table on either side: its grip
/// in the column of the card's icon on the left, room for its outline on
/// the right.
const BLOCK_START: f32 = 36.;
const BLOCK_END: f32 = 8.;
/// The space above and below a block's rows: a line between two blocks
/// sits in the middle of twice this.
const BLOCK_PAD: f32 = 8.;

/// A row of options: a device, the default one of its kind, or the CPU, the
/// memory and the rest.
struct OptionRow {
    /// Its place in the card's element ids and test anchors.
    id: String,
    title: String,
    detail: String,
    /// The device its readings name; none for the default.
    device: Option<String>,
    /// The device's own key, when the row holds the readings without one
    /// (the main GPU): readings that name it are checked here too.
    alias: Option<String>,
    metrics: Vec<Metric>,
}

/// The page's sections, in order: one per available component, the limits
/// their readings share, then the planned ones.
pub(in crate::frontend) const SECTIONS: [&str; 8] = [
    "tray",
    "desktop",
    "taskbar",
    "media",
    "lockkeys",
    "replay",
    "screenshot",
    "thresholds",
];
/// The icon of the thresholds' section, which is no component.
const THRESHOLDS_GLYPH: &str = "WarningIcon";

/// The height of a style's preview: the taskbar's middle band, up to
/// Large's 44 px.
const STYLE_PREVIEW: f32 = 44.;
const STYLE_GAP: f32 = 6.;
/// The height of a desktop monitor style's preview: its first group and a
/// part of the next.
const DESK_PREVIEW: f32 = 128.;

/// The taskbar monitor's styles, as saved, in the order offered.
pub(in crate::frontend) const TASKBAR_STYLES: [&str; 5] =
    ["labels", "graphs", "curves", "capsules", "figures"];

/// What a control of the taskbar monitor's panel does.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) enum TaskbarChoice {
    Style(&'static str),
    /// The readings with one added or taken away, as saved.
    Readings(Vec<String>),
    /// The kinds of reading in another order, by key (`monitors::KINDS`).
    Kinds(Vec<String>),
    /// A kind's metrics in another order, by name (`metric_key`).
    Metrics(Vec<String>),
    /// The display whose taskbar it sits on, by its key; empty for the
    /// primary display.
    Display(String),
    /// Which side of the taskbar it sits on (automatically swaps the taskbar media player).
    Place(crate::settings::TaskbarPlace),
    /// The components page in the window.
    Settings,
    Hide,
}

/// A kind of reading in the taskbar monitor's panel: the CPU, the memory,
/// the GPUs, the disks, the network adapters or the rest.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct PanelKind {
    pub key: &'static str,
    pub title: String,
    /// What tells its only device apart, for its tip.
    pub tip: String,
    pub tone: Hsla,
    /// One with no tab, or a tab per device of several.
    pub devices: Vec<PanelDevice>,
    /// Its options are its metrics, which can be dragged into another
    /// order, rather than a device each (network adapters).
    pub sortable: bool,
}

/// A device's options, or all of a kind's when it has no tabs.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct PanelDevice {
    pub tab: String,
    pub tip: String,
    /// Some of its readings are chosen: its tab carries a dot.
    pub chosen: bool,
    pub options: Vec<PanelOption>,
}

/// A reading to check: its key (`Reading::text`), its name and tip,
/// whether it shows, and the readings with it added or taken away.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct PanelOption {
    pub key: String,
    /// Its metric's name (`metric_key`), what it is dragged by.
    pub metric: &'static str,
    pub text: String,
    pub tip: String,
    pub on: bool,
    /// Chosen, but the taskbar has no room for it (`shell::taskbar_cut`).
    pub cut: bool,
    pub readings: Vec<String>,
}

impl Desktop {
    pub(in crate::frontend) fn components_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.nav.located.is_some() {
            window.request_animation_frame();
        }
        let tray = self.tray_cards(window, cx);
        let desktop = self.desktop_cards(window, cx);
        let (taskbar, taskbar_overlays) = self.taskbar_cards(window, cx);
        let media = self.alcor_media_cards(window, cx);
        let lockkeys = self.alcor_lock_keys_cards(window, cx);
        let replay = self.alcor_replay_cards(window, cx);
        let screenshot = self.alcor_screenshot_cards(window, cx);
        let thresholds = self.threshold_cards(window, cx);
        let section =
            |key: &'static str, cards: Vec<SectionCard>, overlays: Vec<AnyElement>| RailSection {
                entry: RailEntry {
                    key,
                    name: label(&format!("components.sections.{key}")),
                    icon: match key {
                        "thresholds" => THRESHOLDS_GLYPH,
                        "media" => "PlayIcon",
                        "lockkeys" => "LockIcon",
                        "replay" => "ChartLineIcon",
                        "screenshot" => "SquareDashedIcon",
                        key => COMPONENTS
                            .iter()
                            .find(|component| component.key == key)
                            .map_or("ComponentsIcon", |component| component.glyph),
                    },
                    dot: None,
                },
                cards,
                overlays,
            };
        let sections = vec![
            section("tray", tray, Vec::new()),
            section("desktop", desktop, Vec::new()),
            section("taskbar", taskbar, taskbar_overlays),
            section("media", media, Vec::new()),
            section("lockkeys", lockkeys, Vec::new()),
            section("replay", replay, Vec::new()),
            section("screenshot", screenshot, Vec::new()),
            section("thresholds", thresholds, Vec::new()),
        ];
        self.section_page(
            "components",
            |this| &mut this.nav.components_rail,
            sections,
            window,
            cx,
        )
    }

    /// Opens the page at a section (`SECTIONS`), as the tray's and the
    /// monitors' settings entries do.
    pub(in crate::frontend) fn open_components(
        &mut self,
        section: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_section_search("components", window, cx);
        if let Some(index) = SECTIONS.iter().position(|key| *key == section) {
            self.nav.components_rail.open_at(index);
            if self.prefs.get::<String>("componentsSection", String::new()) != section {
                self.prefs.set("componentsSection", section);
            }
        }
        if self.nav.page != Page::Components {
            self.act(FrontendAction::Page(Page::Components), window, cx);
        }
        cx.notify();
    }

    /// The tray's look, its hover card, what a right click opens, and how
    /// Alcor stays in the tray.
    fn tray_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<SectionCard> {
        let settings = &self.held.settings;
        let (look, menu, card, close) = (
            settings.tray_icon,
            settings.tray_menu,
            settings.tray_card,
            settings.close_to_tray,
        );
        let looks = [
            ("logo", TrayIcon::Logo),
            ("load", TrayIcon::Load),
            ("share", TrayIcon::Share),
            ("number", TrayIcon::Number),
            ("runner", TrayIcon::Runner),
            ("hidden", TrayIcon::Hidden),
        ];
        let icon = self.select(
            "setting-trayIcon",
            label("components.tray.icon.title"),
            looks
                .iter()
                .map(|(name, _)| label(&format!("components.tray.icon.{name}")))
                .collect(),
            looks.iter().position(|(_, value)| *value == look),
            false,
            move |this, index, window, cx| {
                this.request(
                    crate::app_command::AppCommand::SetTray {
                        icon: Some(looks[index].1),
                        card: None,
                        menu: None,
                    },
                    Some(Answer::Settings),
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            },
            cx,
        );
        let tray_hidden = look == TrayIcon::Hidden;
        let menu = self.segments_disabled(
            "setting-trayMenu",
            [("panel", TrayMenu::Panel), ("menu", TrayMenu::Menu)]
                .iter()
                .map(|&(name, value)| {
                    (
                        label(&format!("components.tray.menu.{name}")),
                        None,
                        FrontendAction::Invoke(crate::app_command::UiCommand::SetTray {
                            icon: None,
                            card: None,
                            menu: Some(value),
                        }),
                        menu == value,
                    )
                })
                .collect(),
            tray_hidden,
            cx,
        );
        let card = self.toggle(
            "trayCard",
            label("components.tray.card.title"),
            card,
            tray_hidden,
            |this, card, window, cx| {
                this.request(
                    crate::app_command::AppCommand::SetTray {
                        icon: None,
                        card: Some(card),
                        menu: None,
                    },
                    Some(Answer::Settings),
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
        let close = self.setting_toggle(
            "closeToTray",
            "settings.startup.closeToTray.title",
            close,
            |enabled| crate::app_command::AppCommand::SetCloseToTray { enabled },
            window,
            cx,
        );
        let icon_terms = looks
            .iter()
            .map(|(name, _)| label(&format!("components.tray.icon.{name}")));
        let middle_actions = [
            crate::settings::TrayMiddleAction::None,
            crate::settings::TrayMiddleAction::ToggleDesktopMonitor,
            crate::settings::TrayMiddleAction::QuickScreenshot,
            crate::settings::TrayMiddleAction::ToggleRecord,
            crate::settings::TrayMiddleAction::SaveReplay,
        ];
        let cur_mid = self.held.settings.alcor.tray_middle_action;
        let mid_sel = middle_actions.iter().position(|a| *a == cur_mid).or(Some(0));
        let mid_labels = vec![
            label("components.tray.middle.none"),
            label("components.tray.middle.desktop"),
            label("components.tray.middle.screenshot"),
            label("components.tray.middle.record"),
            label("components.tray.middle.replay"),
        ];
        let middle_select = self.select(
            "setting-trayMiddle",
            label("components.tray.middle.title"),
            mid_labels,
            mid_sel,
            tray_hidden,
            move |this, idx, window, cx| {
                let act = middle_actions[idx];
                this.send_alcor_update(|a| a.tray_middle_action = act, window, cx);
            },
            cx,
        );
        vec![
            self.setting_text(
                "trayIcon",
                "TrayIcon",
                "components.tray.icon.title",
                "components.tray.icon.desc",
                vec![icon],
            )
            .with_terms(icon_terms),
            self.setting_text(
                "trayCard",
                "PointerIcon",
                "components.tray.card.title",
                "components.tray.card.desc",
                vec![card],
            )
            .disabled(tray_hidden),
            self.setting_text(
                "trayMenu",
                "DashboardIcon",
                "components.tray.menu.title",
                "components.tray.menu.desc",
                vec![menu],
            )
            .disabled(tray_hidden),
            self.setting_text(
                "trayMiddle",
                "BoltIcon",
                "components.tray.middle.title",
                "components.tray.middle.desc",
                vec![middle_select],
            )
            .disabled(tray_hidden),
            self.setting_text(
                "closeToTray",
                "CloseIcon",
                "settings.startup.closeToTray.title",
                "settings.startup.closeToTray.desc",
                vec![close],
            ),
        ]
    }

    /// The rows of options for one kind of reading, from the sample: one row
    /// for the CPU, the memory and the rest; for GPUs, disks and network
    /// adapters one row for the only device, or with several a row for the
    /// default (all of them, or the main GPU) and one for each, and a row
    /// for each device chosen before that is away now.
    fn option_rows(&self, kind: &Kind, chosen: &[Reading]) -> Vec<OptionRow> {
        let (group, metrics) = (kind.key, kind.metrics.as_slice());
        let snapshot = self.snapshot.as_deref();
        let hardware = snapshot.map(|s| &s.hardware);
        let group_title = label(&format!("components.metrics.group.{group}"));
        let row = |id: String, title: String, detail: String, device: Option<String>| OptionRow {
            id,
            title,
            detail,
            device,
            alias: None,
            metrics: metrics.to_vec(),
        };
        let Some(kind) = metrics.first().and_then(|metric| device_kind(*metric)) else {
            let detail = match group {
                "cpu" => hardware
                    .map(|h| h.cpu.name.trim().to_owned())
                    .unwrap_or_default(),
                "memory" => {
                    let total = snapshot.map_or(0., |s| s.system.mem_total as f64);
                    if total > 0. {
                        theme::bytes(total, false)
                    } else {
                        String::new()
                    }
                }
                _ => String::new(),
            };
            let mut only = row(group.into(), group_title, detail, None);
            // The battery group is offered only where a physical battery exists, or once chosen.
            if group == "battery"
                && hardware.is_none_or(|h| h.batteries.is_empty())
                && !chosen.iter().any(|reading| {
                    matches!(
                        reading.metric,
                        Metric::Battery | Metric::BatteryPower | Metric::BatteryRemaining
                    )
                })
            {
                return Vec::new();
            }
            only.metrics.retain(|&metric| {
                offered(snapshot, metric, None)
                    || chosen
                        .iter()
                        .any(|r| r.metric == metric && r.device.is_none())
            });
            return if only.metrics.is_empty() {
                Vec::new()
            } else {
                vec![only]
            };
        };
        let devices = devices(snapshot, kind);
        if kind == "fan"
            && devices.is_empty()
            && !chosen.iter().any(|r| r.metric == Metric::BoardFan)
        {
            return Vec::new();
        }
        let mut rows = match devices.as_slice() {
            [] => vec![row(group.into(), group_title, String::new(), None)],
            [only] => {
                let detail = if kind == "gpu" {
                    only.title.clone()
                } else {
                    [only.title.as_str(), only.detail.as_str()]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                vec![row(group.into(), group_title, detail, None)]
            }
            many if kind == "gpu" => {
                // Keep exact Windows Task Manager GPU 0, GPU 1, ... enumeration order;
                // no primary/secondary labels — each GPU is identified by its simplified name.
                let main = main_gpu_key(snapshot, many);
                let mut rows = Vec::with_capacity(many.len());
                for (index, device) in many.iter().enumerate() {
                    let is_main = main.as_deref() == Some(device.key.as_str());
                    let mut gpu = row(
                        format!("gpu-{index}"),
                        format!("GPU {index} {}", device.name),
                        device.detail.clone(),
                        (!is_main).then(|| device.key.clone()),
                    );
                    if is_main {
                        gpu.alias = Some(device.key.clone());
                    }
                    rows.push(gpu);
                }
                rows
            }
            many => std::iter::once(row(
                group.into(),
                label(&format!("components.metrics.all.{group}")),
                label(&format!("components.metrics.all.{group}Detail")),
                None,
            ))
            .chain(many.iter().enumerate().map(|(index, device)| {
                row(
                    format!("{group}-{index}"),
                    device.title.clone(),
                    device.detail.clone(),
                    Some(device.key.clone()),
                )
            }))
            .collect(),
        };
        // Devices chosen before and away now, so that they can be unchosen.
        let mut away: Vec<&str> = Vec::new();
        for reading in chosen {
            if let Some(key) = reading.device.as_deref()
                && device_kind(reading.metric) == Some(kind)
                && !devices.iter().any(|device| device.key == key)
                && !away.contains(&key)
            {
                away.push(key);
            }
        }
        for (index, key) in away.into_iter().enumerate() {
            rows.push(row(
                format!("{group}-away-{index}"),
                absent_name(key),
                label("components.metrics.absent"),
                Some(key.to_owned()),
            ));
        }
        for row in &mut rows {
            row.metrics.retain(|&metric| {
                offered(snapshot, metric, row.device.as_deref())
                    || chosen.iter().any(|r| {
                        r.metric == metric
                            && (r.device == row.device
                                || (row.alias.is_some() && r.device == row.alias))
                    })
            });
        }
        rows.retain(|row| !row.metrics.is_empty());
        rows
    }

    /// `metric` of `row`: its reading, whether it is among `chosen`, and
    /// the readings with it added or taken away, as saved, in the order
    /// `order` arranges.
    fn toggled(
        &self,
        chosen: &[Reading],
        order: &[Metric],
        row: &OptionRow,
        metric: Metric,
    ) -> (Reading, bool, Vec<String>) {
        let reading = Reading {
            metric,
            device: row.device.clone(),
        };
        let alias = row.alias.clone().map(|device| Reading {
            metric,
            device: Some(device),
        });
        let on =
            chosen.contains(&reading) || alias.as_ref().is_some_and(|alias| chosen.contains(alias));
        let mut next = chosen
            .iter()
            .filter(|other| **other != reading && Some(*other) != alias.as_ref())
            .cloned()
            .collect::<Vec<_>>();
        if !on {
            next.push(reading.clone());
        }
        let next = arrange(self.snapshot.as_deref(), order, next)
            .iter()
            .map(Reading::text)
            .collect::<Vec<_>>();
        (reading, on, next)
    }

    /// The readings the taskbar monitor's panel offers, as the components
    /// page offers them and in the order arranged there: per kind, one set
    /// of options, or with several devices of a kind a tab per device (the
    /// GPUs, the disks); network adapters, with one reading each, are
    /// options of their own.
    pub(in crate::frontend) fn taskbar_panel_kinds(&self) -> Vec<PanelKind> {
        let (chosen, order) = self.monitor_readings(Monitor::Taskbar);
        let cut = crate::shell::taskbar_cut();
        let option = |row: &OptionRow, metric: Metric, text: String, tip: String| {
            let (reading, on, readings) = self.toggled(chosen, order, row, metric);
            // Chosen under its device's other key, it is cut under that.
            let alias = row.alias.clone().map(|device| {
                Reading {
                    metric,
                    device: Some(device),
                }
                .text()
            });
            let cut = on
                && (cut.contains(&reading.text())
                    || alias.is_some_and(|alias| cut.contains(&alias)));
            PanelOption {
                key: reading.text(),
                metric: metric_key(metric),
                text,
                tip,
                on,
                cut,
                readings,
            }
        };
        let metric_name =
            |metric: Metric| label(&format!("components.metric.{}.option", metric_key(metric)));
        let mut kinds = Vec::new();
        for kind in arranged(order) {
            let group = kind.key;
            let rows = self.option_rows(&kind, chosen);
            let sortable = !(rows.len() > 1 && rows.iter().all(|row| row.metrics.len() == 1));
            let devices = match rows.as_slice() {
                [] => continue,
                [row] => vec![PanelDevice {
                    tab: String::new(),
                    tip: String::new(),
                    chosen: false,
                    options: row
                        .metrics
                        .iter()
                        .map(|metric| option(row, *metric, metric_name(*metric), String::new()))
                        .collect(),
                }],
                rows if rows.iter().all(|row| row.metrics.len() == 1) => vec![PanelDevice {
                    tab: String::new(),
                    tip: String::new(),
                    chosen: false,
                    options: rows
                        .iter()
                        .map(|row| {
                            option(row, row.metrics[0], row.title.clone(), row.detail.clone())
                        })
                        .collect(),
                }],
                rows => rows
                    .iter()
                    .map(|row| {
                        let options = row
                            .metrics
                            .iter()
                            .map(|metric| option(row, *metric, metric_name(*metric), String::new()))
                            .collect::<Vec<_>>();
                        PanelDevice {
                            tab: row.title.clone(),
                            tip: row.detail.clone(),
                            chosen: options.iter().any(|option| option.on),
                            options,
                        }
                    })
                    .collect(),
            };
            kinds.push(PanelKind {
                key: group,
                title: label(&format!("components.metrics.group.{group}")),
                tip: match rows.as_slice() {
                    [row] => row.detail.clone(),
                    _ => String::new(),
                },
                tone: metric_color(kind.metrics[0], self.nav.palette),
                devices,
                sortable,
            });
        }
        kinds
    }

    /// What the control the tests name by `key` does: "style:curves",
    /// "reading:<reading>" (as saved), "kinds:<kind>,<kind>…" or
    /// "metrics:<metric>,<metric>…" (as dragged into that order),
    /// "display:<display>" (empty for the primary one), "settings" or
    /// "hide".
    pub(in crate::frontend) fn taskbar_panel_choice(&self, key: &str) -> Option<TaskbarChoice> {
        let list = |keys: &str| keys.split(',').map(str::to_owned).collect::<Vec<_>>();
        if let Some(keys) = key.strip_prefix("kinds:") {
            return Some(TaskbarChoice::Kinds(list(keys)));
        }
        if let Some(keys) = key.strip_prefix("metrics:") {
            return Some(TaskbarChoice::Metrics(list(keys)));
        }
        if let Some(display) = key.strip_prefix("display:") {
            return Some(TaskbarChoice::Display(display.to_owned()));
        }
        if let Some(style) = key.strip_prefix("style:") {
            return TASKBAR_STYLES
                .iter()
                .find(|value| **value == style)
                .map(|value| TaskbarChoice::Style(value));
        }
        if let Some(reading) = key.strip_prefix("reading:") {
            return self
                .taskbar_panel_kinds()
                .into_iter()
                .flat_map(|kind| kind.devices)
                .flat_map(|device| device.options)
                .find(|option| option.key == reading)
                .map(|option| TaskbarChoice::Readings(option.readings));
        }
        match key {
            "settings" => Some(TaskbarChoice::Settings),
            "hide" => Some(TaskbarChoice::Hide),
            _ => None,
        }
    }

    /// A monitor's readings, checked in a table under its card's
    /// description: a block per kind of reading (the CPU, the memory, the
    /// GPUs …) with a row per device in it, its name and what tells it apart
    /// on the left, its options in fixed columns on the right. A click adds
    /// or removes one; checking changes only its box. A block dragged by its
    /// grip or its names, or an option dragged, takes another place, and the
    /// monitor shows its readings in that order (`order`, as saved).
    #[allow(clippy::too_many_arguments)]
    fn metric_card(
        &self,
        id: &'static str,
        monitor: Monitor,
        command: &'static str,
        chosen: &[Reading],
        order: &[Metric],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let p = self.nav.palette;
        let reorder = &self.perf.readings_order;
        let now = Instant::now();
        let lift = reorder.lifted(id);
        // Let go where nothing takes the drop: it ends all the same.
        if lift.is_some() && !cx.has_active_drag() {
            cx.defer_in(window, move |this, window, cx| {
                this.finish_readings_drag(id, monitor, command, window, cx)
            });
        }
        if reorder.moving(now) {
            window.request_animation_frame();
        }
        // The kinds, and each one's options, as the drag has arranged them.
        let mut kinds = arranged(order);
        let mut kind_keys: Vec<String> = if monitor == Monitor::Desktop {
            let mut keys: Vec<String> = Vec::with_capacity(kinds.len() + 1);
            for key in &self.held.settings.alcor.desktop_cat_order {
                let valid = key == "fps" || kinds.iter().any(|k| k.key == key.as_str());
                if valid && !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
            for kind in &kinds {
                let k = kind.key.to_owned();
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
            if !keys.iter().any(|k| k == "fps") {
                keys.push("fps".to_owned());
            }
            keys
        } else {
            kinds.iter().map(|kind| kind.key.to_owned()).collect()
        };
        const ALL_FPS_KEYS: [&str; 6] = [
            "fps",
            "fps_low",
            "fps_frametime",
            "fps_low_01",
            "fps_avg",
            "fps_api",
        ];
        let mut fps_keys: Vec<String> = {
            let mut keys: Vec<String> = Vec::with_capacity(ALL_FPS_KEYS.len());
            for k in &self.held.settings.alcor.desktop_fps_order {
                if ALL_FPS_KEYS.contains(&k.as_str()) && !keys.contains(k) {
                    keys.push(k.clone());
                }
            }
            for fallback in ALL_FPS_KEYS {
                if !keys.iter().any(|k| k == fallback) {
                    keys.push(fallback.to_owned());
                }
            }
            keys
        };
        if let Some(lift) = &lift {
            if lift.list == id {
                kind_keys = lift.order.clone();
                kinds = lift
                    .order
                    .iter()
                    .filter_map(|key| kinds.iter().find(|kind| kind.key == *key).cloned())
                    .collect();
            } else if monitor == Monitor::Desktop && lift.list == format!("{id}/fps") {
                fps_keys = lift.order.clone();
            } else if let Some(kind) = kinds
                .iter_mut()
                .find(|kind| lift.list == format!("{id}/{}", kind.key))
            {
                kind.metrics = metrics_named(&lift.order);
            }
        }
        let desktop = cx.entity().downgrade();
        let animate = !cx.reduce_motion();
        let test = self.options.test;
        // What tests take hold of.
        let anchor = |name: String| {
            let anchors = self.nav.anchors.clone();
            let name = SharedString::from(name);
            canvas(
                move |bounds, _, _| {
                    anchors.borrow_mut().insert(name.clone(), bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let record = |list: &str, part: &str, key: &str| {
            canvas(reorder.recorder(list, part, key), |_, _, _, _| {})
                .absolute()
                .inset_0()
        };
        // An option as it looks: its box and its name.
        let face = |on: bool, name: String| {
            div()
                .h(px(OPTION))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .rounded(px(4.))
                .text_size(theme::font(13.))
                .text_color(p.ink)
                .child(self.check_box(on, false))
                .child(div().min_w_0().truncate().child(name))
        };
        let name_cell = |row: &OptionRow| {
            div()
                .w(px(NAME_COLUMN))
                .flex_shrink_0()
                .min_h(px(OPTION))
                .flex()
                .flex_col()
                .justify_center()
                .child(
                    div()
                        .truncate()
                        .text_size(theme::font(13.))
                        .text_color(p.ink)
                        .child(row.title.clone()),
                )
                .when(!row.detail.is_empty(), |cell| {
                    cell.child(
                        div()
                            .truncate()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(row.detail.clone()),
                    )
                })
        };
        let grid = || {
            div()
                .flex_1()
                .min_w_0()
                .grid()
                .grid_cols(3)
                .gap_x(px(OPTION_GAP))
                .gap_y(px(OPTION_LINE_GAP))
        };
        let option_name =
            |metric: Metric| label(&format!("components.metric.{}.option", metric_key(metric)));
        // An option to check and to drag along its row.
        let option = |kind: &Kind, row: &OptionRow, metric: Metric| {
            let (_, on, next) = self.toggled(chosen, order, row, metric);
            let key = metric_key(metric);
            let list = format!("{id}/{}", kind.key);
            let lifted = lift
                .as_ref()
                .is_some_and(|lift| lift.list == list && lift.key == key);
            let offset = reorder.offset(&list, &row.id, key, now);
            if lifted && lift.as_ref().is_some_and(|lift| lift.part == row.id) {
                // Its place in the row it was taken from, tinted, to drop it into.
                return div()
                    .relative()
                    .h(px(OPTION))
                    .rounded(px(4.))
                    .bg(p.accent.opacity(0.08))
                    .child(record(&list, &row.id, key))
                    .into_any_element();
            }
            let name = option_name(metric);
            let anchor_name = format!("{id}-{}-{key}", row.id);
            // A reading the taskbar shows can be named there, and a pair of
            // rates turned the other way up.
            let named = (monitor == Monitor::Taskbar && on).then(|| {
                let group = SharedString::from(format!("{anchor_name}-option"));
                let key = names::chosen_text(chosen, row, metric);
                let swap = metric.paired().then(|| {
                    self.swap_control(
                        key.clone(),
                        format!("{anchor_name}-swap"),
                        group.clone(),
                        cx,
                    )
                });
                let controls =
                    self.name_controls(key, format!("{anchor_name}-name"), group.clone(), swap, cx);
                (group, controls)
            });
            let keys = row
                .metrics
                .iter()
                .map(|metric| metric_key(*metric).to_owned())
                .collect::<Vec<_>>();
            let part = row.id.clone();
            let desktop = desktop.clone();
            let (group, controls) = named.unzip();
            let opt_group = group
                .clone()
                .unwrap_or_else(|| SharedString::from(format!("{anchor_name}-drag")));
            let sortable_opt = row.metrics.len() > 1;
            // Compute 1-based rank among currently enabled metrics in this row.
            let in_group_rank: Option<usize> = if on {
                let mut rank = 0usize;
                for m in &row.metrics {
                    let (_, m_on, _) = self.toggled(chosen, order, row, *m);
                    if m_on {
                        rank += 1;
                        if *m == metric {
                            break;
                        }
                    }
                }
                Some(rank)
            } else {
                None
            };
            let tip_text = {
                let base = label(&format!("components.alcor.metricTip.{key}"));
                if sortable_opt {
                    format!("{base}\n{}", label("components.alcor.order.dragChipTip"))
                } else {
                    base
                }
            };
            let element = Button::new(SharedString::from(anchor_name.clone()))
                .group(opt_group.clone())
                .relative()
                .h(px(OPTION + 2.))
                .min_w_0()
                .flex()
                .items_center()
                .justify_start()
                .gap(px(6.))
                .px(px(8.))
                .rounded(px(7.))
                .border_1()
                .border_color(if on {
                    p.accent.opacity(0.55)
                } else {
                    p.stroke
                })
                .bg(if on {
                    p.accent.opacity(0.10)
                } else {
                    p.layer
                })
                .text_size(theme::font(12.5))
                .line_height(theme::line_height())
                .text_color(if on { p.ink } else { p.muted })
                .role(Role::CheckBox)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .accessibility_label(format!("{} {name}", row.title))
                .tooltip(move |window, cx| widgets::tooltip(tip_text.clone(), window, cx))
                .when(!lifted, |option| {
                    option
                        .hover(move |style| style.bg(p.hover).border_color(p.accent.opacity(0.75)))
                        .active(move |style| style.bg(p.press))
                })
                .when(sortable_opt && !lifted, |option| option.cursor_grab())
                .when(sortable_opt, |option| {
                    option.child(
                        div()
                            .flex_shrink_0()
                            .opacity(0.55)
                            .group_hover(opt_group, |s| s.opacity(1.0))
                            .child(icon("GripIcon", p.muted).size(px(12.))),
                    )
                })
                .child(self.check_box(on, false))
                .when_some(in_group_rank, |option, rank| {
                    option.child(
                        div()
                            .w(px(16.))
                            .h(px(16.))
                            .rounded_full()
                            .bg(p.accent)
                            .text_color(hsla(0., 0., 1., 0.98))
                            .text_size(theme::font(10.5))
                            .font_weight(FontWeight::BOLD)
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(format!("{rank}")),
                    )
                })
                .child(div().flex_1().min_w_0().truncate().child(name))
                .when_some(controls, |option, (shown, actions)| {
                    option.children(shown).child(actions)
                })
                .child(record(&list, &row.id, key))
                .when(test, |option| option.child(anchor(anchor_name)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.perf.readings_order.press(event.position);
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_metrics(monitor, next.clone(), window, cx);
                }))
                .when(row.metrics.len() > 1, |option| {
                    option.on_drag(Lifted, move |_, _, window, cx| {
                        let pointer = window.mouse_position();
                        let flow = Flow::Lines {
                            gap: OPTION_GAP,
                            line_gap: OPTION_LINE_GAP,
                        };
                        let _ = desktop.update(cx, |this, cx| {
                            this.perf.readings_order.take(
                                &list,
                                &part,
                                key,
                                flow,
                                keys.clone(),
                                pointer,
                            );
                            cx.notify();
                        });
                        cx.new(|_| Unseen)
                    })
                });
            shift::shifted(element, offset, 1.).into_any_element()
        };
        let row_element = |kind: &Kind, row: &OptionRow| {
            let full = if row.detail.is_empty() {
                row.title.clone()
            } else {
                format!("{}\n{}", row.title, row.detail)
            };
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .child(
                    name_cell(row)
                        .id(SharedString::from(format!("{id}-{}-name", row.id)))
                        .cursor_grab()
                        .tooltip(move |window, cx| widgets::tooltip(full.clone(), window, cx)),
                )
                .child(
                    grid()
                        .relative()
                        .child(record(&format!("{id}/{}", kind.key), &row.id, ""))
                        .children(row.metrics.iter().map(|metric| option(kind, row, *metric))),
                )
        };
        // A block as it looks, taking no input: drawn under the pointer
        // while it is dragged.
        let block_face = |rows: &[OptionRow]| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(rows.iter().map(|row| {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.))
                        .child(name_cell(row))
                        .child(grid().children(row.metrics.iter().map(|metric| {
                            let (_, on, _) = self.toggled(chosen, order, row, *metric);
                            face(on, option_name(*metric))
                        })))
                }))
        };
        let grip = |color: Hsla| {
            div()
                .absolute()
                .left_0()
                .top(px(BLOCK_PAD))
                .w(px(20.))
                .h(px(OPTION))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("GripIcon", color).size(px(14.)))
        };
        let rtss_live = self.held.settings.alcor.rtss.enabled
            && crate::shell::alcor_rtss::status(&self.held.settings.alcor.rtss).is_connected();
        let fps_is_rtss_only = |key: &str| -> bool {
            matches!(key, "fps_frametime" | "fps_low_01" | "fps_avg" | "fps_api")
        };
        let fps_label = |key: &str| -> String {
            match key {
                "fps_low" => "1% Low".into(),
                "fps_frametime" => label("components.metrics.fpsFrametime"),
                "fps_low_01" => "0.1% Low".into(),
                "fps_avg" => label("components.metrics.fpsAvg"),
                "fps_api" => label("components.metrics.fpsApi"),
                _ => label("components.metrics.fpsLive"),
            }
        };
        let fps_enabled = |key: &str| -> bool {
            let a = &self.held.settings.alcor;
            match key {
                "fps_low" => a.gamebar_show_low_fps,
                "fps_frametime" => a.rtss.show_frametime,
                "fps_low_01" => a.rtss.show_low_01_fps,
                "fps_avg" => a.rtss.show_avg_fps,
                "fps_api" => a.rtss.show_api,
                _ => a.gamebar_show_fps,
            }
        };
        let fps_face = |keys: &[String]| {
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(NAME_COLUMN))
                        .flex_shrink_0()
                        .min_h(px(OPTION))
                        .flex()
                        .items_center()
                        .text_size(theme::font(13.))
                        .text_color(p.ink)
                        .child(label("components.metrics.fpsGroup")),
                )
                .child(grid().children(keys.iter().map(|k| face(fps_enabled(k), fps_label(k)))))
        };
        let fps_option = |key: &str| -> AnyElement {
            let list = format!("{id}/fps");
            let on = fps_enabled(key);
            let name = fps_label(key);
            let item_disabled = fps_is_rtss_only(key) && !rtss_live;
            let lifted = lift
                .as_ref()
                .is_some_and(|lift| lift.list == list && lift.key == key);
            let offset = reorder.offset(&list, "fps", key, now);
            if lifted && lift.as_ref().is_some_and(|lift| lift.part == "fps") {
                return div()
                    .relative()
                    .h(px(OPTION))
                    .rounded(px(4.))
                    .bg(p.accent.opacity(0.08))
                    .child(record(&list, "fps", key))
                    .into_any_element();
            }
            let desktop = desktop.clone();
            let keys = fps_keys.clone();
            let key_owned = key.to_owned();
            let key_click = key.to_owned();
            let opt_group = SharedString::from(format!("{id}-fps-{key}-grp"));
            let fps_in_rank: Option<usize> = if on && !item_disabled {
                let mut rank = 0usize;
                for fk in &fps_keys {
                    let fk_dis = fps_is_rtss_only(fk) && !rtss_live;
                    if !fk_dis && fps_enabled(fk) {
                        rank += 1;
                        if fk == key {
                            break;
                        }
                    }
                }
                Some(rank)
            } else {
                None
            };
            let fps_tip = format!(
                "{}\n{}",
                label(&format!("components.alcor.metricTip.{key}")),
                label("components.alcor.order.dragChipTip")
            );
            let element = Button::new(SharedString::from(format!("{id}-fps-{key}")))
                .group(opt_group.clone())
                .relative()
                .h(px(OPTION + 2.))
                .min_w_0()
                .flex()
                .items_center()
                .justify_start()
                .gap(px(6.))
                .px(px(8.))
                .rounded(px(7.))
                .border_1()
                .border_color(if item_disabled {
                    p.stroke
                } else if on {
                    p.accent.opacity(0.55)
                } else {
                    p.stroke
                })
                .bg(if !item_disabled && on {
                    p.accent.opacity(0.10)
                } else {
                    p.layer
                })
                .text_size(theme::font(12.5))
                .line_height(theme::line_height())
                .text_color(if item_disabled || !on { p.muted } else { p.ink })
                .when(item_disabled, |opt| opt.opacity(0.55))
                .role(Role::CheckBox)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .tooltip(move |window, cx| widgets::tooltip(fps_tip.clone(), window, cx))
                .when(!lifted && !item_disabled, |opt| {
                    opt.cursor_grab()
                        .hover(move |s| s.bg(p.hover).border_color(p.accent.opacity(0.75)))
                        .active(move |s| s.bg(p.press))
                })
                .when(!item_disabled, |opt| {
                    opt.child(
                        div()
                            .flex_shrink_0()
                            .opacity(0.55)
                            .group_hover(opt_group, |s| s.opacity(1.0))
                            .child(icon("GripIcon", p.muted).size(px(12.))),
                    )
                })
                .child(self.check_box(on, item_disabled))
                .when_some(fps_in_rank, |opt, rank| {
                    opt.child(
                        div()
                            .w(px(16.))
                            .h(px(16.))
                            .rounded_full()
                            .bg(p.accent)
                            .text_color(hsla(0., 0., 1., 0.98))
                            .text_size(theme::font(10.5))
                            .font_weight(FontWeight::BOLD)
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(format!("{rank}")),
                    )
                })
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(record(&list, "fps", key))
                .when(!item_disabled, |opt| {
                    opt.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.perf.readings_order.press(event.position);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let k = key_click.clone();
                        this.send_alcor_update(
                            |a| match k.as_str() {
                                "fps_low" => a.gamebar_show_low_fps = !on,
                                "fps_frametime" => a.rtss.show_frametime = !on,
                                "fps_low_01" => a.rtss.show_low_01_fps = !on,
                                "fps_avg" => a.rtss.show_avg_fps = !on,
                                "fps_api" => a.rtss.show_api = !on,
                                _ => a.gamebar_show_fps = !on,
                            },
                            window,
                            cx,
                        );
                    }))
                    .on_drag(Lifted, move |_, _, window, cx| {
                        let pointer = window.mouse_position();
                        let flow = Flow::Lines {
                            gap: OPTION_GAP,
                            line_gap: OPTION_LINE_GAP,
                        };
                        let _ = desktop.update(cx, |this, cx| {
                            this.perf.readings_order.take(
                                &list,
                                "fps",
                                &key_owned,
                                flow,
                                keys.clone(),
                                pointer,
                            );
                            cx.notify();
                        });
                        cx.new(|_| Unseen)
                    })
                });
            shift::shifted(element, offset, 1.).into_any_element()
        };

        // Compute sequential 1-based rank for each category that has at least one active reading.
        let mut active_cat_ranks: HashMap<String, usize> = HashMap::new();
        {
            let mut rank = 0usize;
            for key_str in &kind_keys {
                let has_active = if monitor == Monitor::Desktop && key_str == "fps" {
                    let a = &self.held.settings.alcor;
                    a.gamebar_show_fps
                        || a.gamebar_show_low_fps
                        || (rtss_live
                            && (a.rtss.show_frametime
                                || a.rtss.show_low_01_fps
                                || a.rtss.show_avg_fps
                                || a.rtss.show_api))
                } else if let Some(kind) = kinds.iter().find(|k| k.key == key_str.as_str()) {
                    chosen.iter().any(|r| kind.metrics.contains(&r.metric))
                } else {
                    false
                };
                if has_active {
                    rank += 1;
                    active_cat_ranks.insert(key_str.clone(), rank);
                }
            }
        }
        let rank_badge = |rank: Option<usize>| -> AnyElement {
            match rank {
                Some(n) => div()
                    .min_w(px(18.))
                    .h(px(18.))
                    .px(px(4.))
                    .rounded_full()
                    .bg(p.accent.opacity(0.14))
                    .text_color(p.accent)
                    .text_size(theme::font(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(n.to_string())
                    .into_any_element(),
                None => div().w(px(18.)).flex_shrink_0().into_any_element(),
            }
        };

        let block_lifted = lift.as_ref().filter(|lift| lift.list == id);
        let mut raised = None;
        let blocks = kind_keys
            .iter()
            .enumerate()
            .filter_map(|(index, key_str)| {
                let is_fps = monitor == Monitor::Desktop && key_str == "fps";
                let kind_opt = (!is_fps)
                    .then(|| kinds.iter().find(|k| k.key == key_str.as_str()))
                    .flatten();
                if !is_fps && kind_opt.is_none() {
                    return None;
                }
                let lifted = block_lifted.is_some_and(|lift| lift.key == *key_str);
                let group = SharedString::from(format!("{id}-block-{key_str}"));
                let block = div()
                    .id(group.clone())
                    .group(group.clone())
                    .relative()
                    .ml(px(-BLOCK_START))
                    .mr(px(-BLOCK_END))
                    .pl(px(BLOCK_START))
                    .pr(px(BLOCK_END))
                    .py(px(BLOCK_PAD))
                    .rounded(px(6.))
                    .child(record(id, "", key_str))
                    .when(test, |block| block.child(anchor(group.to_string())));
                if is_fps {
                    if lifted {
                        if let Some((lift, body)) = block_lifted.zip(reorder.bounds(id, "", "")) {
                            let at = lift.origin() - body.origin;
                            raised = Some(
                                div()
                                    .absolute()
                                    .left(at.x)
                                    .top(at.y)
                                    .w(lift.start.size.width)
                                    .pl(px(BLOCK_START - 1.))
                                    .pr(px(BLOCK_END - 1.))
                                    .py(px(BLOCK_PAD - 1.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(p.accent.opacity(0.6))
                                    .bg(widgets::solid(p.flyout))
                                    .cursor_grabbing()
                                    .child(grip(p.muted).left(px(-1.)).top(px(BLOCK_PAD - 1.)))
                                    .child(fps_face(&fps_keys)),
                            );
                        }
                        return Some(
                            block
                                .bg(p.accent.opacity(0.08))
                                .child(fps_face(&fps_keys).invisible())
                                .into_any_element(),
                        );
                    }
                    let keys = kind_keys.clone();
                    let desktop = desktop.clone();
                    let fps_rank = active_cat_ranks.get("fps").copied();
                    let fps_grid = div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            grid()
                                .relative()
                                .child(record(&format!("{id}/fps"), "fps", ""))
                                .children(fps_keys.iter().map(|k| fps_option(k))),
                        )
                        .when(!rtss_live, |col| {
                            col.child(
                                div()
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(icon("InfoIcon", p.muted).size(px(13.)))
                                    .child(label("components.alcor.rtss.deskHint"))
                                    .child(
                                        Button::new("desk-goto-rtss-settings")
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .text_size(theme::font(12.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.accent)
                                            .hover(move |s| s.bg(p.hover))
                                            .child(label("components.alcor.rtss.gotoSettings"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.locate_setting(
                                                    "privilege",
                                                    "rtssSampling",
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            )
                        });
                    let fps_row = div()
                        .flex()
                        .items_start()
                        .gap(px(12.))
                        .child(
                            div()
                                .id(SharedString::from(format!("{id}-fps-name")))
                                .w(px(NAME_COLUMN))
                                .flex_shrink_0()
                                .min_h(px(OPTION))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .cursor_grab()
                                .text_size(theme::font(13.))
                                .text_color(p.ink)
                                .child(rank_badge(fps_rank))
                                .child(label("components.metrics.fpsGroup")),
                        )
                        .child(fps_grid);
                    let block = block
                        .hover(move |s| s.bg(p.hover.opacity(0.45)))
                        .when(index > 0, |block| {
                            block.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left(px(BLOCK_START))
                                    .right(px(BLOCK_END))
                                    .h(px(1.))
                                    .bg(p.stroke),
                            )
                        })
                        .child(
                            grip(p.muted)
                                .opacity(0.55)
                                .group_hover(group.clone(), |s| s.opacity(1.0))
                                .cursor_grab(),
                        )
                        .child(fps_row)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, _| {
                                this.perf.readings_order.press(event.position);
                            }),
                        )
                        .on_drag(Lifted, move |_, _, window, cx| {
                            let pointer = window.mouse_position();
                            let _ = desktop.update(cx, |this, cx| {
                                this.perf.readings_order.take(
                                    id,
                                    "",
                                    "fps",
                                    Flow::Stack { gap: 0. },
                                    keys.clone(),
                                    pointer,
                                );
                                cx.notify();
                            });
                            cx.new(|_| Unseen)
                        });
                    return Some(
                        shift::shifted(block, reorder.offset(id, "", "fps", now), 1.)
                            .into_any_element(),
                    );
                }
                let kind = kind_opt?;
                let rows = self.option_rows(kind, chosen);
                if rows.is_empty() {
                    return None;
                }
                if lifted {
                    if let Some((lift, body)) = block_lifted.zip(reorder.bounds(id, "", "")) {
                        let at = lift.origin() - body.origin;
                        raised = Some(
                            div()
                                .absolute()
                                .left(at.x)
                                .top(at.y)
                                .w(lift.start.size.width)
                                .pl(px(BLOCK_START - 1.))
                                .pr(px(BLOCK_END - 1.))
                                .py(px(BLOCK_PAD - 1.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(p.accent.opacity(0.6))
                                .bg(widgets::solid(p.flyout))
                                .cursor_grabbing()
                                .child(grip(p.muted).left(px(-1.)).top(px(BLOCK_PAD - 1.)))
                                .child(block_face(&rows)),
                        );
                    }
                    return Some(
                        block
                            .bg(p.accent.opacity(0.08))
                            .child(block_face(&rows).invisible())
                            .into_any_element(),
                    );
                }
                let keys = kind_keys.clone();
                let key = kind.key;
                let desktop = desktop.clone();
                let kind_rank = active_cat_ranks.get(key).copied();
                let block = block
                    .hover(move |s| s.bg(p.hover.opacity(0.45)))
                    .when(index > 0, |block| {
                        block.child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(BLOCK_START))
                                .right(px(BLOCK_END))
                                .h(px(1.))
                                .bg(p.stroke),
                        )
                    })
                    .child(
                        grip(p.muted)
                            .opacity(0.55)
                            .group_hover(group.clone(), |s| s.opacity(1.0))
                            .cursor_grab()
                            .when(test, |grip| {
                                grip.child(anchor(format!("{id}-grip-{}", kind.key)))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .children(rows.iter().enumerate().map(|(ri, row)| {
                                let row_el = row_element(kind, row);
                                if ri == 0 {
                                    div()
                                        .relative()
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(-16.))
                                                .top(px(7.))
                                                .child(rank_badge(kind_rank)),
                                        )
                                        .pl(px(8.))
                                        .child(row_el)
                                        .into_any_element()
                                } else {
                                    div().pl(px(8.)).child(row_el).into_any_element()
                                }
                            })),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            this.perf.readings_order.press(event.position);
                        }),
                    )
                    .on_drag(Lifted, move |_, _, window, cx| {
                        let pointer = window.mouse_position();
                        let _ = desktop.update(cx, |this, cx| {
                            this.perf.readings_order.take(
                                id,
                                "",
                                key,
                                Flow::Stack { gap: 0. },
                                keys.clone(),
                                pointer,
                            );
                            cx.notify();
                        });
                        cx.new(|_| Unseen)
                    });
                Some(
                    shift::shifted(block, reorder.offset(id, "", kind.key, now), 1.)
                        .into_any_element(),
                )
            })
            .collect::<Vec<_>>();
        // An option dragged: drawn under the pointer, over the others.
        let raised = raised.or_else(|| {
            let lift = lift.as_ref().filter(|lift| lift.list != id)?;
            let body = reorder.bounds(id, "", "")?;
            let at = lift.origin() - body.origin;
            if monitor == Monitor::Desktop && lift.list == format!("{id}/fps") {
                return Some(
                    face(fps_enabled(&lift.key), fps_label(&lift.key).into())
                        .absolute()
                        .left(at.x)
                        .top(at.y)
                        .w(lift.start.size.width)
                        .px(px(7.))
                        .border_1()
                        .border_color(p.accent.opacity(0.6))
                        .bg(widgets::solid(p.flyout))
                        .cursor_grabbing(),
                );
            }
            let metric = *metrics_named(std::slice::from_ref(&lift.key)).first()?;
            let kind = kinds.iter().find(|kind| kind.metrics.contains(&metric))?;
            let row = self
                .option_rows(kind, chosen)
                .into_iter()
                .find(|row| row.id == lift.part)?;
            let (_, on, _) = self.toggled(chosen, order, &row, metric);
            Some(
                face(on, option_name(metric))
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .w(lift.start.size.width)
                    .px(px(7.))
                    .border_1()
                    .border_color(p.accent.opacity(0.6))
                    .bg(widgets::solid(p.flyout))
                    .cursor_grabbing(),
            )
        });
        let preview_bar = self.alcor_order_preview_bar(monitor, &kind_keys, chosen, window, cx);
        let drag_area = div()
            .relative()
            .flex()
            .flex_col()
            .child(record(id, "", ""))
            .children(blocks)
            .children(raised)
            // A drag of this card's blocks or options follows the pointer.
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Lifted>, _, cx| {
                    let reorder = &this.perf.readings_order;
                    if reorder.lifted(id).is_some() {
                        reorder.follow(event.event.position, animate, Instant::now());
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(move |this, _: &Lifted, window, cx| {
                this.finish_readings_drag(id, monitor, command, window, cx);
            }));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(preview_bar)
            .child(drag_area)
            .into_any_element();
        self.setting_with_body(
            id,
            "ListIcon",
            "components.metrics.title",
            match monitor {
                Monitor::Desktop => "components.metrics.desc",
                // How to name a reading on the taskbar, too.
                Monitor::Taskbar => "components.metrics.taskbarDesc",
            },
            body,
        )
    }

    /// Lets go of a block or an option dragged on `card`: it glides into
    /// its place, and the monitor shows its readings in the order arranged.
    fn finish_readings_drag(
        &mut self,
        card: &str,
        monitor: Monitor,
        _command: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reorder = &self.perf.readings_order;
        if reorder.lifted(card).is_none() {
            return;
        }
        let released = reorder.release(!cx.reduce_motion(), Instant::now());
        if let Some(lift) = released
            && let Some(order) = lift.moved()
        {
            if monitor == Monitor::Desktop && lift.list == format!("{card}/fps") {
                let next_fps = order.to_vec();
                self.send_alcor_update(|a| a.desktop_fps_order = next_fps, window, cx);
            } else if monitor == Monitor::Desktop && lift.list == card {
                let next_cats = order.to_vec();
                self.send_alcor_update(|a| a.desktop_cat_order = next_cats, window, cx);
                let non_fps: Vec<String> = order
                    .iter()
                    .filter(|k| k.as_str() != "fps")
                    .cloned()
                    .collect();
                let (_, saved) = self.monitor_readings(monitor);
                let arranged = arranged_order(&lift, card, saved, &non_fps);
                self.arrange_readings(monitor, arranged, window, cx);
            } else {
                let (_, saved) = self.monitor_readings(monitor);
                let arranged = arranged_order(&lift, card, saved, order);
                self.arrange_readings(monitor, arranged, window, cx);
            }
        }
        cx.notify();
    }

    /// The desktop monitor: on or off, its metrics, how it sits among the
    /// other windows and how it answers the pointer.
    fn desktop_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<SectionCard> {
        use crate::settings::DesktopMonitorPatch;
        let monitor = self.held.settings.desktop_monitor.clone();
        let mut toggle =
            |id: &str,
             title: &str,
             value: bool,
             make: fn(bool) -> crate::app_command::AppCommand| {
                self.setting_toggle(id, title, value, make, window, cx)
            };
        let enabled = toggle(
            "desktopMonitor",
            "components.desktop.title",
            monitor.enabled,
            |enabled| {
                crate::app_command::AppCommand::SetDesktopMonitor(DesktopMonitorPatch {
                    enabled: Some(enabled),
                    ..Default::default()
                })
            },
        );
        let desk_off = !monitor.enabled;
        let is_minimal = self.held.settings.alcor.desktop_minimal_mode;
        let pure_transparent = if is_minimal {
            self.held.settings.alcor.desktop_minimal_transparent
        } else {
            self.held.settings.alcor.desktop_transparent
        };
        let cur_desk_op = if is_minimal {
            self.held.settings.alcor.desktop_minimal_opacity.clamp(5, 100)
        } else {
            monitor.opacity.clamp(5, 100)
        };
        let opacity = self.slider(
            "components-desktop-opacity",
            f32::from(cur_desk_op),
            5.0,
            100.0,
            1.0,
            150.0,
            format!("{cur_desk_op}%"),
            desk_off || pure_transparent,
            move |this, val, _, cx| {
                let op = val.round().clamp(5.0, 100.0) as u8;
                if is_minimal {
                    this.held.settings.settings.alcor.desktop_minimal_opacity = op;
                } else {
                    this.held.settings.settings.desktop_monitor.opacity = op;
                }
                this.sync_desk_monitor(cx);
            },
            move |this, val, window, cx| {
                let op = val.round().clamp(5.0, 100.0) as u8;
                if is_minimal {
                    this.send_alcor_update(|a| a.desktop_minimal_opacity = op, window, cx);
                } else {
                    this.desk_look(
                        DesktopMonitorPatch {
                            opacity: Some(op),
                            ..Default::default()
                        },
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
        let p = self.nav.palette;
        let locked_and_through = monitor.locked && monitor.click_through;
        let lock_title = label("components.alcor.desk.lockAndThroughTitle");
        let lock_desc = if locked_and_through {
            label("components.alcor.desk.lockAndThroughOnDesc")
        } else {
            label("components.alcor.desk.lockAndThroughOffDesc")
        };
        let lock_toggle = self.toggle(
            "desktopLockAndThrough",
            lock_title.clone(),
            locked_and_through,
            desk_off,
            |this, v, window, cx| {
                this.request(
                    crate::app_command::AppCommand::SetDesktopMonitor(DesktopMonitorPatch {
                        locked: Some(v),
                        click_through: Some(v),
                        ..Default::default()
                    }),
                    Some(Answer::Settings),
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
        let lock_sub_row = div()
            .w_full()
            .when(desk_off, |d| d.opacity(0.48))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(14.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(theme::font(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if desk_off { p.muted } else { p.ink })
                            .child(lock_title.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .line_height(px(17.))
                            .text_color(p.muted)
                            .child(lock_desc),
                    ),
            )
            .child(div().flex_shrink_0().child(lock_toggle))
            .into_any_element();

        let desk_title = label("components.desktop.title");
        let mut cards = vec![SectionCard::new(
            self.setting_card(
                "desktopMonitor",
                self.glyph("ComputerIcon"),
                desk_title.clone(),
                None,
                None,
                vec![enabled],
                Some(lock_sub_row),
            ),
            [desk_title, lock_title],
        )];
        cards.extend(self.alcor_desktop_extra_cards(opacity, window, cx));
        cards
    }

    /// The desktop monitor's panel styles: a card each with the panel's
    /// first two groups in that style, as wide as the card, and its name
    /// beside a radio mark; a click chooses one.
    fn desk_style_card(
        &mut self,
        chosen: DeskStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let p = self.nav.palette;
        let (test, anchors) = (self.options.test, self.nav.anchors.clone());
        let cards = [DeskStyle::List, DeskStyle::Curves, DeskStyle::Gauges]
            .into_iter()
            .map(|style| {
                let on = style == chosen;
                let key = String::from(style);
                let name = label(&format!("components.desktop.style.{key}"));
                let anchor = SharedString::from(format!("desktopStyle-{key}"));
                Button::new(anchor.clone())
                    .relative()
                    .flex_1()
                    .min_w(px(180.))
                    .flex_col()
                    .items_stretch()
                    .justify_start()
                    .gap(px(6.))
                    .p(px(4.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if on { p.accent } else { p.stroke_strong })
                    .when(on, |card| card.bg(p.accent.opacity(0.08)))
                    .hover(move |card| card.bg(if on { p.accent.opacity(0.12) } else { p.hover }))
                    .active(move |card| card.bg(p.press))
                    .role(Role::RadioButton)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .accessibility_label(name.clone())
                    .child(
                        div()
                            .h(px(DESK_PREVIEW))
                            .rounded(px(4.))
                            .bg(p.layer)
                            .overflow_hidden()
                            .p(px(8.))
                            .child(self.desk_preview(style, window, cx)),
                    )
                    .child(style_caption(name, on, p))
                    // Where tests take hold of it.
                    .when(test, |card| {
                        let anchors = anchors.clone();
                        card.child(
                            canvas(
                                move |bounds, _, _| {
                                    anchors.borrow_mut().insert(anchor.clone(), bounds);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.desk_look(
                            crate::settings::DesktopMonitorPatch {
                                style: Some(style),
                                ..Default::default()
                            },
                            window,
                            cx,
                        );
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let body = div()
            .flex()
            .flex_wrap()
            .gap(px(STYLE_GAP))
            .children(cards)
            .into_any_element();
        let title = label("components.desktop.style.title");
        let mut terms = vec![title.clone()];
        terms.extend(
            [DeskStyle::List, DeskStyle::Curves, DeskStyle::Gauges]
                .into_iter()
                .map(|style| label(&format!("components.desktop.style.{}", String::from(style)))),
        );
        let element = self.setting_card(
            "desktopStyle",
            self.glyph("ThemeIcon"),
            title,
            None,
            None,
            Vec::new(),
            Some(body),
        );
        SectionCard::new(element, terms)
    }

    /// A change to the desktop monitor's look: shown at once, on this page
    /// and by the monitor, and saved.
    pub(in crate::frontend) fn desk_look(
        &mut self,
        patch: crate::settings::DesktopMonitorPatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_monitor(
            crate::frontend::monitors::MonitorPatch::Desktop(patch),
            window,
            cx,
        );
    }

    /// The taskbar monitor: on or off, its metrics and where it sits.
    fn taskbar_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<SectionCard>, Vec<AnyElement>) {
        use crate::settings::{TaskbarMonitorPatch, TaskbarPlace, TaskbarSize};
        let monitor = self.held.settings.taskbar_monitor.clone();
        let command = "set_taskbar_monitor";
        let enabled = self.setting_toggle(
            "taskbarMonitor",
            "components.taskbar.title",
            monitor.enabled,
            |enabled| {
                crate::app_command::AppCommand::SetTaskbarMonitor(TaskbarMonitorPatch {
                    enabled: Some(enabled),
                    ..Default::default()
                })
            },
            window,
            cx,
        );
        let tb_off = !monitor.enabled;
        let place = self.segments_disabled(
            "setting-taskbarPlace",
            [
                ("start", TaskbarPlace::Start),
                ("tray", TaskbarPlace::Tray),
            ]
            .iter()
            .map(|&(name, place_val)| {
                (
                    label(&format!("components.taskbar.place.{name}")),
                    None,
                    FrontendAction::Invoke(crate::app_command::UiCommand::SetTaskbarMonitor(
                        TaskbarMonitorPatch {
                            place: Some(place_val),
                            ..Default::default()
                        },
                    )),
                    monitor.place == place_val,
                )
            })
            .collect(),
            tb_off,
            cx,
        );
        let labels = monitor.style == TaskbarStyle::Labels;
        let previews = self.page_previews(window);
        let style = self.style_card(monitor.style, &previews, cx).disabled(tb_off);
        let format = self
            .format_card(&monitor.format, &previews, window, cx)
            .disabled(tb_off);
        let rows = self.segments_disabled(
            "setting-taskbarRows",
            [(2u8, "two"), (1u8, "one")]
                .iter()
                .map(|&(value, name)| {
                    (
                        label(&format!("components.taskbar.rows.{name}")),
                        None,
                        FrontendAction::Invoke(crate::app_command::UiCommand::SetTaskbarMonitor(
                            TaskbarMonitorPatch {
                                rows: Some(value),
                                ..Default::default()
                            },
                        )),
                        monitor.rows.clamp(1, 2) == value,
                    )
                })
                .collect(),
            tb_off,
            cx,
        );
        let colored = self.segments_disabled(
            "setting-taskbarColor",
            [(false, "ink"), (true, "tone")]
                .iter()
                .map(|&(value, name)| {
                    (
                        label(&format!("components.taskbar.color.{name}")),
                        None,
                        FrontendAction::Invoke(crate::app_command::UiCommand::SetTaskbarMonitor(
                            TaskbarMonitorPatch {
                                colored: Some(value),
                                ..Default::default()
                            },
                        )),
                        monitor.colored == value,
                    )
                })
                .collect(),
            tb_off,
            cx,
        );
        let size = self.segments_disabled(
            "setting-taskbarSize",
            [
                ("small", TaskbarSize::Small),
                ("medium", TaskbarSize::Medium),
                ("large", TaskbarSize::Large),
            ]
            .iter()
            .map(|&(name, size_val)| {
                (
                    label(&format!("components.taskbar.size.{name}")),
                    None,
                    FrontendAction::Invoke(crate::app_command::UiCommand::SetTaskbarMonitor(
                        TaskbarMonitorPatch {
                            size: Some(size_val),
                            ..Default::default()
                        },
                    )),
                    monitor.size == size_val,
                )
            })
            .collect(),
            tb_off,
            cx,
        );
        let tb_opacity_applicable = matches!(
            monitor.style,
            TaskbarStyle::Curves | TaskbarStyle::Capsules
        );
        let tb_opacity_disabled = tb_off || !tb_opacity_applicable;
        let cur_tb_op = monitor.opacity.min(100);
        let opacity = self.slider(
            "components-taskbar-opacity",
            f32::from(cur_tb_op),
            0.0,
            100.0,
            1.0,
            150.0,
            format!("{cur_tb_op}%"),
            tb_opacity_disabled,
            move |this, val, window, cx| {
                let op = val.round().clamp(0.0, 100.0) as u8;
                this.held.settings.settings.taskbar_monitor.opacity = op;
                crate::shell::apply_taskbar_monitor(&this.host, &this.held.settings.taskbar_monitor);
                let _ = (window, cx);
            },
            move |this, val, window, cx| {
                let op = val.round().clamp(0.0, 100.0) as u8;
                this.change_monitor(
                    crate::frontend::monitors::MonitorPatch::Taskbar(TaskbarMonitorPatch {
                        opacity: Some(op),
                        ..Default::default()
                    }),
                    window,
                    cx,
                );
            },
            cx,
        );
        let choices = display_choices(&monitor.display, true);
        let chosen = choices.iter().position(|(key, _)| *key == monitor.display);
        let keys = choices
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let display = self.select(
            "components-taskbar-display",
            label("components.taskbar.display.title"),
            choices.into_iter().map(|(_, name)| name).collect(),
            chosen,
            tb_off,
            move |this, index, window, cx| {
                if let Some(key) = keys.get(index) {
                    this.taskbar_choice(TaskbarChoice::Display(key.clone()), window, cx);
                }
            },
            cx,
        );
        let mut cards = vec![
            self.setting_text(
                "taskbarMonitor",
                "GaugeIcon",
                "components.taskbar.title",
                "components.taskbar.desc",
                vec![enabled],
            ),
            self.taskbar_place_card(place, tb_off, window, cx),
            self.setting_text(
                "taskbarDisplay",
                "DisplayIcon",
                "components.taskbar.display.title",
                "components.taskbar.display.desc",
                vec![display],
            )
            .disabled(tb_off),
            self.metric_card(
                "taskbarMetrics",
                Monitor::Taskbar,
                command,
                &monitor.metrics,
                &monitor.order,
                window,
                cx,
            )
            .disabled(tb_off),
            style,
        ];
        // The box asking a reading's name, over the page: it takes no room.
        let overlays: Vec<AnyElement> = self.naming_layer(window, cx).into_iter().collect();
        // One row or two on a horizontal taskbar, and device-coloured values,
        // belong to the labels style alone.
        if labels {
            cards.push(
                self.setting_text(
                    "taskbarRows",
                    "ColumnsIcon",
                    "components.taskbar.rows.title",
                    "components.taskbar.rows.desc",
                    vec![rows],
                )
                .disabled(tb_off),
            );
            cards.push(
                self.setting_text(
                    "taskbarColor",
                    "ThemeIcon",
                    "components.taskbar.color.title",
                    "components.taskbar.color.desc",
                    vec![colored],
                )
                .disabled(tb_off),
            );
        }
        cards.push(format);
        cards.extend([
            self.setting_text(
                "taskbarSize",
                "FontSizeIcon",
                "components.taskbar.size.title",
                "components.taskbar.size.desc",
                vec![size],
            )
            .disabled(tb_off),
            self.taskbar_font_setting(cx).disabled(tb_off),
            self.setting_text(
                "taskbarOpacity",
                "EyeIcon",
                "components.taskbar.opacity.title",
                if tb_opacity_applicable {
                    "components.taskbar.opacity.desc"
                } else {
                    "components.taskbar.opacity.onlyCards"
                },
                vec![opacity],
            )
            .disabled(tb_opacity_disabled),
        ]);
        cards.extend(
            self.alcor_taskbar_interaction_cards(window, cx)
                .into_iter()
                .map(|c| c.disabled(tb_off)),
        );
        (cards, overlays)
    }

    /// The taskbar monitor's styles as its panel offers them: a card each
    /// with the monitor's look in it on the taskbar's colour and its name
    /// beside a radio mark; a click chooses one. Four in a row where the
    /// card has the room, else two by two: the cards go in pairs, and the
    /// second pair wraps.
    fn style_card(
        &self,
        chosen: TaskbarStyle,
        previews: &PagePreviews,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let mut cards = TASKBAR_STYLES
            .iter()
            .enumerate()
            .map(|(index, style)| {
                let style: &'static str = style;
                let on = TaskbarStyle::from(style.to_owned()) == chosen;
                self.preview_card(
                    format!("taskbarStyle-{style}"),
                    label(&format!("components.taskbar.style.{style}")),
                    None,
                    on,
                    Preview {
                        image: previews.styles.get(index).cloned().flatten(),
                        ground: previews.ground,
                        span: None,
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.taskbar_choice(TaskbarChoice::Style(style), window, cx);
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let second = cards.split_off(2);
        let pair = |cards: Vec<AnyElement>| {
            div()
                .flex()
                .gap(px(STYLE_GAP))
                .w_full()
                .min_w_0()
                .children(cards)
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(STYLE_GAP))
            .child(pair(cards))
            .child(pair(second))
            .into_any_element();
        self.setting_with_body(
            "taskbarStyle",
            "PulseIcon",
            "components.taskbar.style.title",
            "components.taskbar.style.desc",
            body,
        )
        .with_terms(
            TASKBAR_STYLES
                .iter()
                .map(|key| label(&format!("components.taskbar.style.{key}"))),
        )
    }

    /// A choice shown as a card (a style of the taskbar monitor, a number
    /// format): its preview on the taskbar's colour, its name beside a radio
    /// mark and, where there is more to say, what it does under the name.
    /// Tests take hold of it by `anchor`; the caller says what a click does.
    fn preview_card(
        &self,
        anchor: String,
        name: String,
        detail: Option<String>,
        on: bool,
        preview: Preview,
    ) -> Button {
        let p = self.nav.palette;
        let anchor = SharedString::from(anchor);
        Button::new(anchor.clone())
            .relative()
            .flex_1()
            .min_w_0()
            .flex_col()
            .items_stretch()
            .justify_start()
            .gap(px(6.))
            .p(px(CARD_PADDING))
            .when(detail.is_some(), |card| card.pb(px(8.)))
            .rounded(px(7.))
            .border_1()
            .border_color(if on { p.accent } else { p.stroke_strong })
            .when(on, |card| card.bg(p.accent.opacity(0.08)))
            .hover(move |card| card.bg(if on { p.accent.opacity(0.12) } else { p.hover }))
            .active(move |card| card.bg(p.press))
            .role(Role::RadioButton)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .accessibility_label(name.clone())
            .child(
                div()
                    .h(px(STYLE_PREVIEW))
                    .rounded(px(4.))
                    .bg(preview.ground)
                    .overflow_hidden()
                    .children(
                        preview
                            .image
                            .map(|image| preview_image(image, preview.span)),
                    ),
            )
            .child(style_caption(name, on, p))
            .when_some(detail, |card, detail| {
                card.child(
                    div()
                        .pl(px(CAPTION_TEXT))
                        .pr(px(CAPTION_PADDING))
                        .text_size(theme::font(12.))
                        .line_height(theme::line_height())
                        .text_color(p.muted)
                        .child(detail),
                )
            })
            // Where tests take hold of it.
            .when(self.options.test, |card| {
                card.child(crate::frontend::layout::anchor_probe(
                    anchor,
                    self.nav.anchors.clone(),
                ))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    /// Where Settings points to the tray's settings on this page.
    pub(in crate::frontend) fn components_link(&self, cx: &mut Context<Self>) -> SectionCard {
        let open = self
            .btn(
                "open-components",
                label("components.tray.moved.open"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(FrontendAction::Page(Page::Components), window, cx)
            }))
            .into_any_element();
        self.setting_text(
            "trayMoved",
            "ComponentsIcon",
            "components.tray.moved.title",
            "components.tray.moved.desc",
            vec![open],
        )
    }
}

/// What a preview card shows above its name: its image once drawn, on the
/// taskbar's colour. Cards side by side whose images should show at one
/// scale give the widest image's width in device pixels as `span`.
struct Preview {
    image: Option<Arc<RenderImage>>,
    ground: Hsla,
    span: Option<u32>,
}

/// A preview in its box: scaled down to fit, never up, and on whole pixels
/// at its own size. With a `span` it scales as an image that wide would.
pub(in crate::frontend) fn preview_image(
    image: Arc<RenderImage>,
    span: Option<u32>,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scale = window.scale_factor();
            let size = image.size(0);
            let width = u32::from(size.width) as f32 / scale;
            let height = u32::from(size.height) as f32 / scale;
            let span = span.map_or(width, |span| span as f32 / scale);
            let fit = (f32::from(bounds.size.width) / span)
                .min(f32::from(bounds.size.height) / height)
                .min(1.);
            let size = gpui_kit::size(px(width * fit), px(height * fit));
            let origin = bounds.center() - point(size.width / 2., size.height / 2.);
            let at = Bounds::new(
                point(window.pixel_snap(origin.x), window.pixel_snap(origin.y)),
                size,
            );
            let _ = window.paint_image(at, at, Corners::default(), image, 0, false);
        },
    )
    .size_full()
}

/// A preview card's border and padding, and its caption's padding: the
/// radio mark of a card's name sits this far in.
const CARD_PADDING: f32 = 4.;
const CAPTION_PADDING: f32 = 2.;
/// A radio mark, and where the name beside it starts in its caption.
const MARK: f32 = 14.;
const MARK_GAP: f32 = 6.;
const CAPTION_TEXT: f32 = CAPTION_PADDING + MARK + MARK_GAP;

/// The round mark of a choice, filled when chosen.
fn radio_mark(on: bool, p: Palette) -> Div {
    div()
        .size(px(MARK))
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(if on { p.accent } else { p.stroke_strong })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |mark| {
            mark.child(div().size(px(6.)).rounded_full().bg(p.accent))
        })
}

fn style_caption(name: String, on: bool, p: Palette) -> Div {
    div()
        .min_h(px(20.))
        .px(px(CAPTION_PADDING))
        .flex()
        .items_center()
        .gap(px(MARK_GAP))
        .text_size(theme::font(13.))
        .line_height(theme::line_height())
        .text_color(p.ink)
        .child(radio_mark(on, p))
        .child(div().min_w_0().truncate().child(name))
}

/// The displays the taskbar monitor can sit on, as offered: the primary
/// display (an empty key), whichever that is, then each display by its
/// monitor's name, and its size when `sized`; one chosen and away now
/// follows, so that the choice shows. Alike names are numbered.
pub(in crate::frontend) fn display_choices(chosen: &str, sized: bool) -> Vec<(String, String)> {
    let displays = crate::shell::displays::displays();
    let names = displays
        .iter()
        .enumerate()
        .map(|(index, display)| {
            if display.name.is_empty() {
                tr!("components.taskbar.display.unnamed", index = index + 1)
            } else {
                display.name.clone()
            }
        })
        .collect::<Vec<_>>();
    let mut choices = vec![(String::new(), label("components.taskbar.display.primary"))];
    for (index, display) in displays.iter().enumerate() {
        let alike = names.iter().filter(|name| **name == names[index]).count();
        let name = if alike > 1 {
            let nth = names[..index]
                .iter()
                .filter(|name| **name == names[index])
                .count();
            format!("{} {}", names[index], nth + 1)
        } else {
            names[index].clone()
        };
        let text = if sized {
            tr!(
                "components.taskbar.display.item",
                name = name,
                width = display.width(),
                height = display.height()
            )
        } else {
            name
        };
        choices.push((display.key.clone(), text));
    }
    if !chosen.is_empty() && !displays.iter().any(|display| display.key == chosen) {
        choices.push((
            chosen.to_owned(),
            label("components.taskbar.display.absent"),
        ));
    }
    choices
}

/// The metrics `keys` name (`metric_key`), in turn; names this version
/// does not know are left out.
pub(in crate::frontend) fn metrics_named(keys: &[String]) -> Vec<Metric> {
    keys.iter()
        .filter_map(|key| {
            Metric::ALL
                .into_iter()
                .find(|metric| metric_key(*metric) == key.as_str())
        })
        .collect()
}

/// `saved` (a monitor's order) as a drag on `card` arranged it: its kinds
/// (the drag's list is the card) or one kind's metrics, in `keys`' order.
fn arranged_order(lift: &Lift, card: &str, saved: &[Metric], keys: &[String]) -> Vec<Metric> {
    if lift.list == card {
        let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
        with_kinds(saved, &keys)
    } else {
        with_metrics(saved, &metrics_named(keys))
    }
}

#[cfg(test)]
mod tests {
    use super::{COMPONENTS, SECTIONS, metrics_named};
    use crate::frontend::monitors::{KINDS, metric_key};
    use crate::settings::Metric;

    #[test]
    fn the_kinds_offer_every_metric_once_in_order() {
        let offered = KINDS
            .iter()
            .flat_map(|(_, metrics)| metrics.iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(offered, Metric::ALL);
        let names = Metric::ALL
            .iter()
            .map(|metric| metric_key(*metric).to_owned())
            .chain(["fps".to_owned()])
            .collect::<Vec<_>>();
        assert_eq!(metrics_named(&names), Metric::ALL);
    }

    #[test]
    fn the_tray_and_the_monitors_are_available() {
        let keys = COMPONENTS.map(|component| (component.key, component.available));
        assert_eq!(
            keys,
            [("tray", true), ("desktop", true), ("taskbar", true)]
        );
    }

    #[test]
    fn each_available_component_has_a_section() {
        // The thresholds the components share come after all component sections.
        let mut expected = COMPONENTS
            .iter()
            .filter(|component| component.available)
            .map(|component| component.key)
            .collect::<Vec<_>>();
        expected.extend(["media", "lockkeys", "replay", "screenshot", "thresholds"]);
        assert_eq!(expected, SECTIONS);
    }
}
