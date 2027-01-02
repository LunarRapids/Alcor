//! The desktop's and the taskbar's monitor on the components page: a card
//! each, which shows the monitor as it is, what is on it, its switch and the
//! way to its editor (`monitor_editor`). A search on the page also finds the
//! settings that are in the editor and opens it where they are.
use super::super::section_rail::SectionCard;
use super::*;
use crate::frontend::layout::anchor_probe;
use crate::frontend::monitor_editor::{self, Sheet};
use crate::frontend::monitors::{Monitor, MonitorPatch};
use crate::frontend::widgets::ButtonExt;
use crate::settings::{
    DeskLayout, DeskStyle, DesktopMonitorPatch, TaskbarMonitorPatch, TaskbarPlace, TaskbarStyle,
};
use gpui_kit::gpui::PathBuilder;

/// The redesigned monitor card geometry: unified height for desktop & taskbar,
/// with an inset rounded preview canvas on the right.
const PICTURE: f32 = 392.;
const CARD_HEIGHT: f32 = 174.;
/// The least of its text beside the picture.
const TEXT: f32 = 280.;
/// Corner radii of the outer card and inset preview stage.
const CORNER: f32 = 10.;
const STAGE_CORNER: f32 = 8.;
/// The monitor's preview opacity while the monitor is off.
const OFF: f32 = 0.42;

/// A setting in the editor: its page, its icon, its title and what else it
/// is found by (`components.*`).
struct Moved {
    sheet: Sheet,
    glyph: &'static str,
    title: &'static str,
    terms: &'static [&'static str],
}

const fn moved(
    sheet: Sheet,
    glyph: &'static str,
    title: &'static str,
    terms: &'static [&'static str],
) -> Moved {
    Moved {
        sheet,
        glyph,
        title,
        terms,
    }
}

const DESKTOP: [Moved; 16] = [
    moved(
        Sheet::Home,
        "SortIcon",
        "components.metrics.title",
        &["components.editor.device.names"],
    ),
    moved(
        Sheet::Home,
        "AppsIcon",
        "components.desktop.style.title",
        &[
            "components.desktop.style.tiles",
            "components.desktop.style.matrix",
            "components.desktop.style.list",
            "components.desktop.style.curves",
            "components.desktop.style.gauges",
            "components.desktop.layout.title",
            "components.desktop.layout.strip",
        ],
    ),
    moved(
        Sheet::Home,
        "ChartIcon",
        "components.desktop.graph.title",
        &["components.desktop.graph.desc"],
    ),
    moved(
        Sheet::Text,
        "AppsIcon",
        "components.desktop.grouping.title",
        &["components.desktop.corner.title"],
    ),
    moved(
        Sheet::Home,
        "ColumnsIcon",
        "components.desktop.arrange.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "FitWidthIcon",
        "components.spacing.align.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "FontFamilyIcon",
        "components.taskbar.font.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "NumberFormatIcon",
        "components.taskbar.format.title",
        &[
            "components.taskbar.format.even.title",
            "components.taskbar.format.brief.title",
            "components.taskbar.format.decimals.title",
            "components.taskbar.format.average.title",
        ],
    ),
    moved(
        Sheet::Text,
        "ThemeIcon",
        "components.editor.card.color",
        &[],
    ),
    moved(
        Sheet::Text,
        "FitWidthIcon",
        "components.desktop.width.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "SearchIcon",
        "components.desktop.zoom.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "ThemeIcon",
        "components.desktop.color.title",
        &["components.desktop.color.desc"],
    ),
    moved(
        Sheet::Text,
        "AppIcon",
        "components.desktop.background.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "EyeIcon",
        "components.desktop.opacity.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "FitWidthIcon",
        "components.spacing.title",
        &[
            "components.spacing.compact",
            "components.spacing.loose",
            "components.spacing.edge",
            "components.spacing.groups",
            "components.spacing.inside",
            "components.spacing.within",
        ],
    ),
    moved(
        Sheet::Place,
        "PointerIcon",
        "components.desktop.card.title",
        &["components.desktop.card.desc"],
    ),
];

const TASKBAR: [Moved; 18] = [
    moved(
        Sheet::Home,
        "SortIcon",
        "components.metrics.title",
        &["components.editor.device.names"],
    ),
    moved(
        Sheet::Text,
        "NumberFormatIcon",
        "components.taskbar.format.title",
        &[
            "components.taskbar.format.brief.title",
            "components.taskbar.format.megabytes.title",
            "components.taskbar.format.decimals.title",
            "components.taskbar.format.percent.title",
            "components.taskbar.format.average.title",
        ],
    ),
    moved(
        Sheet::Place,
        "PointerIcon",
        "components.taskbar.card.title",
        &["components.taskbar.card.desc"],
    ),
    moved(
        Sheet::Home,
        "AppsIcon",
        "components.taskbar.style.title",
        &[
            "components.taskbar.style.labels",
            "components.taskbar.style.graphs",
            "components.taskbar.style.curves",
            "components.taskbar.style.capsules",
            "components.taskbar.style.figures",
        ],
    ),
    moved(
        Sheet::Home,
        "ColumnsIcon",
        "components.taskbar.rows.title",
        &[],
    ),
    moved(
        Sheet::Home,
        "ChartIcon",
        "components.desktop.graph.title",
        &[],
    ),
    moved(
        Sheet::Home,
        "AppsIcon",
        "components.taskbar.plate.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "FitWidthIcon",
        "components.spacing.title",
        &[
            "components.spacing.compact",
            "components.spacing.loose",
            "components.spacing.ends",
            "components.spacing.groups",
            "components.spacing.within",
        ],
    ),
    moved(
        Sheet::Home,
        "FitWidthIcon",
        "components.spacing.align.title",
        &[],
    ),
    moved(
        Sheet::Home,
        "ColumnsIcon",
        "components.spacing.separator.title",
        &[
            "components.spacing.separator.line",
            "components.spacing.separator.dot",
        ],
    ),
    moved(
        Sheet::Text,
        "FontFamilyIcon",
        "components.taskbar.font.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "FontSizeIcon",
        "components.taskbar.size.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "FontSizeIcon",
        "components.taskbar.fontWeight.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "ThemeIcon",
        "components.taskbar.labelColor.title",
        &[],
    ),
    moved(
        Sheet::Text,
        "ThemeIcon",
        "components.taskbar.color.title",
        &["components.taskbar.color.desc"],
    ),
    moved(
        Sheet::Text,
        "EyeIcon",
        "components.taskbar.opacity.title",
        &[],
    ),
    moved(
        Sheet::Place,
        "DisplayIcon",
        "components.taskbar.display.title",
        &["components.taskbar.display.desc"],
    ),
    moved(
        Sheet::Place,
        "FitWidthIcon",
        "components.taskbar.place.title",
        &[
            "components.taskbar.offset.title",
            "components.taskbar.place.desc",
        ],
    ),
];

impl Desktop {
    /// Whether the editor offers the setting `title` in the style chosen.
    fn offers(&self, monitor: Monitor, title: &str) -> bool {
        let desktop = &self.held.settings.desktop_monitor;
        let panel = desktop.layout == DeskLayout::Panel;
        let tiles = desktop.style == DeskStyle::Tiles;
        match (monitor, title) {
            (Monitor::Desktop, "components.desktop.graph.title") => tiles,
            (
                Monitor::Desktop,
                "components.desktop.arrange.title" | "components.spacing.align.title",
            ) => tiles && panel,
            (_, "components.desktop.grouping.title") => {
                tiles || panel && matches!(desktop.style, DeskStyle::List | DeskStyle::Curves)
            }
            (_, "components.desktop.width.title") => panel && desktop.style.blocks(),
            (_, "components.taskbar.rows.title") => {
                self.held.settings.taskbar_monitor.style == TaskbarStyle::Labels
            }
            (Monitor::Taskbar, "components.spacing.align.title") => self.bar_aligns(),
            _ => true,
        }
    }

    /// `monitor`'s cards: its own, and while the page is searched one for
    /// each of its settings in the editor.
    pub(super) fn monitor_cards(
        &mut self,
        monitor: Monitor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let mut cards = vec![self.monitor_card(monitor, window, cx)];
        if self
            .section_search_query("components", cx)
            .trim()
            .is_empty()
        {
            return cards;
        }
        let (key, settings): (_, &[Moved]) = match monitor {
            Monitor::Desktop => ("desktop", &DESKTOP),
            Monitor::Taskbar => ("taskbar", &TASKBAR),
        };
        for (index, setting) in settings.iter().enumerate() {
            if !self.offers(monitor, setting.title) {
                continue;
            }
            let sheet = setting.sheet;
            let id = format!("{key}-moved-{index}");
            let title = label(setting.title);
            let place = tr!(
                "components.editor.at",
                monitor = monitor_editor::monitor_name(monitor),
                tab = sheet.name(monitor)
            );
            let open = self
                .btn(
                    format!("{id}-open"),
                    label("components.editor.openAt"),
                    None,
                    Tone::Plain,
                )
                .relative()
                .accessibility_label(format!("{}: {title}", label("components.editor.openAt")))
                .child(anchor_probe(format!("{id}-open"), self.nav.anchors.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_editor(monitor, Some(sheet), window, cx);
                }))
                .into_any_element();
            let element = self.setting(
                &id,
                self.glyph(setting.glyph),
                title.clone(),
                Some(place.clone().into_any_element()),
                None,
                vec![open],
            );
            cards.push(
                SectionCard::new(element, [title, place])
                    .with_terms(setting.terms.iter().map(|term| label(term))),
            );
        }
        cards
    }

    /// What `monitor` is and shows, in a line: its style and its devices,
    /// the fullest text first and then ever shorter ones; what it does while
    /// it is off.
    fn monitor_summary(&self, monitor: Monitor) -> Vec<String> {
        let settings = &self.held.settings;
        let (on, desc, style_text) = match monitor {
            Monitor::Desktop => {
                let desktop = &settings.desktop_monitor;
                let alcor = &settings.alcor;
                let effective_on =
                    desktop.enabled || crate::shell::alcor_runtime::is_game_auto_open_desk_active();
                let resolved_ov = crate::shell::alcor_runtime::runtime_desk_preset_override()
                    .and_then(|id| alcor.resolve_desk_preset_ref(&id));
                let default_preset = label("components.alcor.presets.defaultName");
                let (mode_lbl, preset_name) = match resolved_ov {
                    Some(crate::settings::ResolvedDeskPreset::Standard(p)) => (
                        label("components.alcor.minimal.styleStandard"),
                        if p.name.trim().is_empty() {
                            default_preset
                        } else {
                            p.name.clone()
                        },
                    ),
                    Some(crate::settings::ResolvedDeskPreset::Minimal(p)) => (
                        match p.form {
                            crate::settings::MinimalLayoutForm::Grid => {
                                label("components.alcor.minimal.styleGrid")
                            }
                            crate::settings::MinimalLayoutForm::Strip => {
                                label("components.alcor.minimal.styleStrip")
                            }
                        },
                        if p.name.trim().is_empty() {
                            default_preset
                        } else {
                            p.name.clone()
                        },
                    ),
                    None => {
                        let mode_lbl = if !alcor.desktop_minimal_mode {
                            label("components.alcor.minimal.styleStandard")
                        } else if alcor.desktop_minimal_form
                            == crate::settings::MinimalLayoutForm::Grid
                        {
                            label("components.alcor.minimal.styleGrid")
                        } else {
                            label("components.alcor.minimal.styleStrip")
                        };
                        let preset_name = if alcor.desktop_minimal_mode {
                            let active_id =
                                alcor.active_minimal_preset_id(alcor.desktop_minimal_form);
                            alcor
                                .desktop_minimal_presets
                                .iter()
                                .find(|p| p.id == active_id)
                                .map(|p| {
                                    if p.name.trim().is_empty() {
                                        default_preset.clone()
                                    } else {
                                        p.name.clone()
                                    }
                                })
                                .unwrap_or(default_preset)
                        } else {
                            alcor
                                .desktop_presets
                                .iter()
                                .find(|p| p.id == alcor.desktop_active_preset_id)
                                .map(|p| {
                                    if p.name.trim().is_empty() {
                                        default_preset.clone()
                                    } else {
                                        p.name.clone()
                                    }
                                })
                                .unwrap_or(default_preset)
                        };
                        (mode_lbl, preset_name)
                    }
                };
                (
                    effective_on,
                    "components.desktop.desc",
                    format!("{mode_lbl} ({preset_name})"),
                )
            }
            Monitor::Taskbar => {
                let taskbar = &settings.taskbar_monitor;
                (
                    taskbar.enabled,
                    "components.taskbar.desc",
                    label(&format!(
                        "components.taskbar.style.{}",
                        String::from(taskbar.style)
                    )),
                )
            }
        };
        if !on {
            return vec![label(desc)];
        }
        let (names, count) = self.monitor_shows(monitor);
        summaries(&style_text, &names, count)
    }

    /// The active mode/style headline shown inside the card (Scheme A: outer
    /// section heading says Desktop/Taskbar Monitor; inner title states current mode).
    fn monitor_headline(&self, monitor: Monitor) -> String {
        let settings = &self.held.settings;
        match monitor {
            Monitor::Desktop => {
                let alcor = &settings.alcor;
                let resolved_ov = crate::shell::alcor_runtime::runtime_desk_preset_override()
                    .and_then(|id| alcor.resolve_desk_preset_ref(&id));
                let default_preset = label("components.alcor.presets.defaultName");
                let (mode_lbl, preset_name) = match resolved_ov {
                    Some(crate::settings::ResolvedDeskPreset::Standard(p)) => (
                        label("components.alcor.minimal.styleStandard"),
                        if p.name.trim().is_empty() {
                            default_preset
                        } else {
                            p.name.clone()
                        },
                    ),
                    Some(crate::settings::ResolvedDeskPreset::Minimal(p)) => (
                        match p.form {
                            crate::settings::MinimalLayoutForm::Grid => {
                                label("components.alcor.minimal.styleGrid")
                            }
                            crate::settings::MinimalLayoutForm::Strip => {
                                label("components.alcor.minimal.styleStrip")
                            }
                        },
                        if p.name.trim().is_empty() {
                            default_preset
                        } else {
                            p.name.clone()
                        },
                    ),
                    None => {
                        let mode_lbl = if !alcor.desktop_minimal_mode {
                            label("components.alcor.minimal.styleStandard")
                        } else if alcor.desktop_minimal_form
                            == crate::settings::MinimalLayoutForm::Grid
                        {
                            label("components.alcor.minimal.styleGrid")
                        } else {
                            label("components.alcor.minimal.styleStrip")
                        };
                        let preset_name = if alcor.desktop_minimal_mode {
                            let active_id =
                                alcor.active_minimal_preset_id(alcor.desktop_minimal_form);
                            alcor
                                .desktop_minimal_presets
                                .iter()
                                .find(|p| p.id == active_id)
                                .map(|p| {
                                    if p.name.trim().is_empty() {
                                        default_preset.clone()
                                    } else {
                                        p.name.clone()
                                    }
                                })
                                .unwrap_or(default_preset)
                        } else {
                            alcor
                                .desktop_presets
                                .iter()
                                .find(|p| p.id == alcor.desktop_active_preset_id)
                                .map(|p| {
                                    if p.name.trim().is_empty() {
                                        default_preset.clone()
                                    } else {
                                        p.name.clone()
                                    }
                                })
                                .unwrap_or(default_preset)
                        };
                        (mode_lbl, preset_name)
                    }
                };
                format!("{mode_lbl} · {preset_name}")
            }
            Monitor::Taskbar => {
                let tb = &settings.taskbar_monitor;
                let style_name = label(&format!(
                    "components.taskbar.style.{}",
                    String::from(tb.style)
                ));
                let place_name = label(match crate::shell::taskbar_place(tb) {
                    TaskbarPlace::Tray => "components.taskbar.place.tray",
                    TaskbarPlace::Start => "components.taskbar.place.start",
                });
                format!("{style_name} · {place_name}")
            }
        }
    }

    /// Colored metric pills for the devices currently enabled on `monitor`.
    fn monitor_metric_pills(&self, monitor: Monitor, max_show: usize) -> Vec<AnyElement> {
        let p = self.nav.palette;
        let pill_bg = if p.dark {
            hsla(0., 0., 1., 0.04)
        } else {
            hsla(0., 0., 0., 0.025)
        };
        let seen = self.monitor_metric_kinds(monitor);
        if seen.is_empty() {
            return vec![
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(p.stroke)
                    .text_size(theme::font(11.5))
                    .text_color(p.muted)
                    .child(label("components.editor.nothing"))
                    .into_any_element(),
            ];
        }
        let extra = seen.len().saturating_sub(max_show);
        let mut out: Vec<AnyElement> = seen
            .into_iter()
            .take(max_show)
            .map(|(kind, text)| {
                let dot_color = match kind {
                    "cpu" => p.cpu,
                    "gpu" => p.gpu,
                    "memory" => p.memory,
                    "disk" => p.io,
                    "network" => p.network,
                    "battery" => p.battery,
                    "npu" => p.npu,
                    "fps" => p.danger,
                    "time" => p.accent,
                    _ => p.accent,
                };
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(p.stroke)
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(dot_color)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.5))
                            .text_color(p.muted)
                            .child(text),
                    )
                    .into_any_element()
            })
            .collect();
        if extra > 0 {
            out.push(
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(p.stroke)
                    .text_size(theme::font(11.5))
                    .text_color(p.muted)
                    .child(format!("+{extra}"))
                    .into_any_element(),
            );
        }
        out
    }

    fn monitor_card(
        &mut self,
        monitor: Monitor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let p = self.nav.palette;
        let name = monitor_editor::monitor_name(monitor);
        let headline = self.monitor_headline(monitor);
        let summary = self.monitor_summary(monitor);
        let persisted_desk_on = self.held.settings.desktop_monitor.enabled;
        let auto_open_desk_on = crate::shell::alcor_runtime::is_game_auto_open_desk_active();
        let (key, on, glyph, desc_key, edit_key) = match monitor {
            Monitor::Desktop => (
                "desktop",
                persisted_desk_on || auto_open_desk_on,
                "DisplayIcon",
                "components.desktop.desc",
                "components.editor.editDesktop",
            ),
            Monitor::Taskbar => (
                "taskbar",
                self.held.settings.taskbar_monitor.enabled,
                "GaugeIcon",
                "components.taskbar.desc",
                "components.editor.editTaskbar",
            ),
        };
        let shown = self.switch(
            format!("{key}Monitor"),
            name.clone(),
            on,
            false,
            move |this, next_on, window, cx| {
                if monitor == Monitor::Desktop
                    && !next_on
                    && !this.held.settings.desktop_monitor.enabled
                    && crate::shell::alcor_runtime::is_game_auto_open_desk_active()
                {
                    crate::shell::alcor_runtime::on_manual_desk_toggle(false);
                    crate::shell::alcor_runtime::clear_runtime_desk_preset_override();
                    crate::shell::alcor_runtime::notify_game_auto();
                    this.sync_monitors(Some(window), cx);
                    cx.notify();
                    return;
                }
                let patch = match monitor {
                    Monitor::Desktop => MonitorPatch::Desktop(DesktopMonitorPatch {
                        enabled: Some(next_on),
                        ..Default::default()
                    }),
                    Monitor::Taskbar => MonitorPatch::Taskbar(TaskbarMonitorPatch {
                        enabled: Some(next_on),
                        ..Default::default()
                    }),
                };
                this.change_monitor(patch, window, cx);
            },
            window,
            cx,
        );
        let lock_chip = (monitor == Monitor::Desktop).then(|| self.window_chips(on, cx));
        let edit_id = SharedString::from(format!("{key}Edit"));
        let edit_label = label(edit_key);
        let edit = self
            .btn(
                edit_id.clone(),
                edit_label.clone(),
                Some("PenIcon"),
                Tone::Plain,
            )
            .relative()
            .flex_none()
            .accessibility_label(format!("{edit_label}: {name}"))
            .child(anchor_probe(edit_id, self.nav.anchors.clone()))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_editor(monitor, None, window, cx);
            }));
        let icon_bg = if on {
            p.accent.opacity(if p.dark { 0.16 } else { 0.11 })
        } else if p.dark {
            hsla(0., 0., 1., 0.07)
        } else {
            hsla(0., 0., 0., 0.045)
        };
        let icon_color = if on { p.accent } else { p.muted };
        let status_bg = icon_bg;
        let status_color = icon_color;
        let status_text = label(if on {
            "components.editor.statusOn"
        } else {
            "components.editor.statusOff"
        });
        let stage_border = if p.dark {
            hsla(0., 0., 1., 0.08)
        } else {
            hsla(215. / 360., 0.28, 0.42, 0.14)
        };
        let desc_text = label(desc_key);
        let win_w = f32::from(window.viewport_size().width);
        let narrow_rail = win_w <= 940.;
        let card_w = if narrow_rail {
            (win_w - 48.).min(960.)
        } else {
            (win_w - 260.).min(960.)
        };
        let show_preview = card_w >= 620.;
        let compact_indent = card_w < 480. || (show_preview && card_w < 730.);
        let wrap_actions = card_w < 410.;
        let left_pad = if compact_indent { px(0.) } else { px(46.) };
        let preview_w = (card_w * 0.42).clamp(248., PICTURE);
        let compact_preview = preview_w < 315.;
        let picture = match monitor {
            Monitor::Desktop => self.desk_card_picture(window, cx),
            Monitor::Taskbar => self.bar_card_picture(compact_preview, window, cx),
        };
        let max_pills = if card_w < 460. || (show_preview && card_w < 720.) {
            3
        } else {
            5
        };
        let pills = self.monitor_metric_pills(monitor, max_pills);

        let text = div()
            .flex_1()
            .min_w_0()
            .pl(if compact_indent { px(6.) } else { px(12.) })
            .pr(px(6.))
            .py(px(8.))
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_start()
                            .gap(px(12.))
                            .child(
                                div()
                                    .size(px(34.))
                                    .mt(px(1.))
                                    .rounded(px(8.))
                                    .bg(icon_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(icon(glyph, icon_color).size(px(17.))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(theme::font(14.5))
                                                    .font_weight(theme::LABEL_WEIGHT)
                                                    .text_color(p.ink)
                                                    .child(headline.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(7.))
                                                    .py(px(1.5))
                                                    .rounded(px(5.))
                                                    .bg(status_bg)
                                                    .text_size(theme::font(11.))
                                                    .font_weight(theme::LABEL_WEIGHT)
                                                    .text_color(status_color)
                                                    .child(status_text),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::font(12.))
                                            .line_height(relative(1.52))
                                            .text_color(p.muted)
                                            .truncate()
                                            .child(desc_text),
                                    ),
                            ),
                    )
                    .child(div().pt(px(3.)).flex_shrink_0().child(shown)),
            )
            .child(
                div()
                    .pl(left_pad)
                    .min_w_0()
                    .flex()
                    .flex_nowrap()
                    .overflow_hidden()
                    .items_center()
                    .gap(px(6.))
                    .children(pills),
            )
            .child(
                div()
                    .pl(left_pad)
                    .flex()
                    .when(wrap_actions, |d| d.flex_wrap())
                    .items_center()
                    .gap(px(8.))
                    .child(edit)
                    .when_some(lock_chip, |row, chips| row.children(chips)),
            );

        let element = div()
            .id(SharedString::from(format!("setting-{key}Monitor")))
            .relative()
            .w_full()
            .min_w_0()
            .min_h(px(CARD_HEIGHT))
            .p(px(10.))
            .flex()
            .items_stretch()
            .gap(px(14.))
            .border_1()
            .border_color(p.stroke)
            .rounded(px(CORNER))
            .bg(p.layer)
            .child(text)
            .when(show_preview, |card| {
                card.child(
                    div()
                        .relative()
                        .w(px(preview_w))
                        .flex_shrink_0()
                        .border_1()
                        .border_color(stage_border)
                        .overflow_hidden()
                        .rounded(px(STAGE_CORNER))
                        .child(picture)
                        .child(anchor_probe(
                            format!("{key}Picture"),
                            self.nav.anchors.clone(),
                        )),
                )
            })
            .into_any_element();
        let mut terms = vec![name, headline];
        // The fullest names every kind of device.
        terms.extend(summary.into_iter().next());
        if monitor == Monitor::Desktop {
            terms.push(label("components.alcor.desk.lockAndThroughTitle"));
        }
        SectionCard::new(element, terms)
    }

    /// How the desktop's window behaves, as Alcor's merged quick toggle chip.
    /// Always remains in place (dimmed/disabled when desktop monitor is off) so
    /// toggling the monitor switch never causes layout shifts.
    fn window_chips(&self, monitor_on: bool, cx: &mut Context<Self>) -> [AnyElement; 1] {
        let desktop = &self.held.settings.desktop_monitor;
        let on = desktop.locked && desktop.click_through;
        let name = label("components.alcor.desk.lockAndThroughTitle");
        let tip = SharedString::from(label(if on {
            "components.alcor.desk.lockAndThroughOnDesc"
        } else {
            "components.alcor.desk.lockAndThroughOffDesc"
        }));
        [self
            .toggle_chip(
                "desktopLockAndThrough",
                ["LockIcon", "LockIcon"],
                name,
                on && monitor_on,
            )
            .flex_none()
            .inert_dimmed(!monitor_on)
            .tooltip(move |window, cx| widgets::wrapping_tooltip(tip.clone(), px(280.), window, cx))
            .child(anchor_probe(
                "desktopLockAndThrough",
                self.nav.anchors.clone(),
            ))
            .when(monitor_on, |chip| {
                chip.on_click(cx.listener(move |this, _, window, cx| {
                    let next = !on;
                    this.change_monitor(
                        MonitorPatch::Desktop(DesktopMonitorPatch {
                            locked: Some(next),
                            click_through: Some(next),
                            ..Default::default()
                        }),
                        window,
                        cx,
                    );
                }))
            })
            .into_any_element()]
    }

    /// Centered, crisp mode showcase for the desktop monitor over an inset Scheme D dot grid.
    fn desk_card_picture(&self, _window: &Window, _cx: &mut Context<Self>) -> AnyElement {
        let p = self.nav.palette;
        let monitor = &self.held.settings.desktop_monitor;
        let alcor = &self.held.settings.alcor;
        let dark = p.dark;
        let card_bg = if dark {
            hsla(220. / 360., 0.16, 0.14, 0.96)
        } else {
            hsla(0., 0., 1., 0.96)
        };
        let tile_bg = if dark {
            hsla(220. / 360., 0.14, 0.19, 0.92)
        } else {
            hsla(215. / 360., 0.25, 0.965, 0.96)
        };
        let border = if dark {
            hsla(0., 0., 1., 0.13)
        } else {
            hsla(215. / 360., 0.22, 0.78, 0.78)
        };
        let inner_border = if dark {
            hsla(0., 0., 1., 0.085)
        } else {
            hsla(215. / 360., 0.22, 0.84, 0.68)
        };
        let shadow = BoxShadow {
            color: hsla(
                220. / 360.,
                0.38,
                if dark { 0.02 } else { 0.20 },
                if dark { 0.50 } else { 0.12 },
            ),
            offset: point(px(0.), px(7.)),
            blur_radius: px(18.),
            spread_radius: px(-3.),
            inset: false,
        };
        let cpu_lbl = label("components.metrics.group.cpu");
        let cpu_curve_lbl = label("components.editor.cpuCurve");
        let gpu_lbl = label("components.metrics.group.gpu");
        let mem_lbl = label("components.metrics.group.memory");
        let disk_lbl = label("components.metrics.group.disk");
        let net_lbl = label("components.metrics.group.network");

        let dot = |color: Hsla| div().size(px(5.5)).rounded_full().bg(color).flex_shrink_0();

        let showcase: AnyElement = if !alcor.desktop_minimal_mode {
            // Standard Bento Mode curated showcase with true GPUI polyline + area fill
            let mini_group = |title: String, color: Hsla, v1: &'static str, v2: &'static str| {
                div()
                    .flex_1()
                    .px(px(9.))
                    .py(px(7.))
                    .rounded(px(7.))
                    .bg(tile_bg)
                    .border_1()
                    .border_color(inner_border)
                    .flex()
                    .flex_col()
                    .justify_between()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(dot(color))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_weight(theme::LABEL_WEIGHT)
                                    .text_color(p.ink)
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(theme::LABEL_WEIGHT)
                                    .text_color(p.ink)
                                    .child(v1),
                            )
                            .child(div().text_size(px(9.5)).text_color(p.muted).child(v2)),
                    )
            };
            let curve_tile = div()
                .flex_1()
                .px(px(9.))
                .py(px(7.))
                .rounded(px(7.))
                .bg(tile_bg)
                .border_1()
                .border_color(inner_border)
                .flex()
                .flex_col()
                .justify_between()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(dot(p.cpu))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_weight(theme::LABEL_WEIGHT)
                                        .text_color(p.ink)
                                        .child(cpu_curve_lbl),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_color(p.cpu)
                                .child("18%"),
                        ),
                )
                .child(div().w_full().h(px(32.)).child(mini_curve_canvas(
                    &[0.18, 0.30, 0.24, 0.48, 0.42, 0.66, 0.54, 0.78, 0.62, 0.72],
                    p.cpu,
                    if dark { 0.26 } else { 0.18 },
                    1.7,
                )));
            let mem_tile = div()
                .px(px(9.))
                .py(px(6.))
                .rounded(px(7.))
                .bg(tile_bg)
                .border_1()
                .border_color(inner_border)
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(dot(p.memory))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_weight(theme::LABEL_WEIGHT)
                                        .text_color(p.ink)
                                        .child(mem_lbl),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_color(p.ink)
                                .child("46%"),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(4.))
                        .rounded_full()
                        .bg(if dark {
                            hsla(0., 0., 1., 0.10)
                        } else {
                            hsla(220. / 360., 0.18, 0.85, 0.8)
                        })
                        .child(div().w(relative(0.46)).h_full().rounded_full().bg(p.memory)),
                );
            div()
                .w_full()
                .max_w(px(304.))
                .p(px(9.))
                .rounded(px(11.))
                .bg(card_bg)
                .border_1()
                .border_color(border)
                .shadow(vec![shadow])
                .flex()
                .gap(px(7.))
                .child(
                    div()
                        .flex_basis(px(102.))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(px(7.))
                        .child(mini_group(cpu_lbl, p.cpu, "18%", "52 °C"))
                        .child(mini_group(gpu_lbl, p.gpu, "24%", "48 °C")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(7.))
                        .child(curve_tile)
                        .child(mem_tile),
                )
                .into_any_element()
        } else if alcor.desktop_minimal_form == crate::settings::MinimalLayoutForm::Grid {
            // Minimal Grid curated showcase
            let cell = |title: String, color: Hsla, main: &'static str, sub: &'static str| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(9.))
                    .py(px(7.))
                    .rounded(px(7.))
                    .bg(tile_bg)
                    .border_1()
                    .border_color(inner_border)
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(dot(color))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(main),
                    )
                    .child(div().text_size(px(9.5)).text_color(p.muted).child(sub))
            };
            let foot_cell = |title: String, color: Hsla, val: &'static str| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(9.))
                    .py(px(5.))
                    .rounded(px(7.))
                    .bg(tile_bg)
                    .border_1()
                    .border_color(inner_border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(dot(color))
                            .child(div().text_size(px(9.5)).text_color(p.muted).child(title)),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(val),
                    )
            };
            div()
                .w_full()
                .max_w(px(310.))
                .p(px(9.))
                .rounded(px(11.))
                .bg(card_bg)
                .border_1()
                .border_color(border)
                .shadow(vec![shadow])
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(
                    div()
                        .flex()
                        .gap(px(7.))
                        .child(cell(cpu_lbl, p.cpu, "18%", "52 °C"))
                        .child(cell(gpu_lbl, p.gpu, "24%", "48 °C"))
                        .child(cell(mem_lbl, p.memory, "46%", "14.8 GB")),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(7.))
                        .child(foot_cell(disk_lbl, p.io, "12 MB/s"))
                        .child(foot_cell(net_lbl, p.network, "↓ 2.4 MB/s")),
                )
                .into_any_element()
        } else {
            // Minimal Strip curated showcase
            let seg = |title: String, color: Hsla, val: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(dot(color))
                    .child(div().text_size(px(10.5)).text_color(p.muted).child(title))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(val),
                    )
            };
            let sep = || {
                div().w(px(1.)).h(px(13.)).bg(if dark {
                    hsla(0., 0., 1., 0.14)
                } else {
                    hsla(215. / 360., 0.20, 0.78, 0.85)
                })
            };
            div()
                .px(px(14.))
                .py(px(9.))
                .rounded(px(9.))
                .bg(card_bg)
                .border_1()
                .border_color(border)
                .shadow(vec![shadow])
                .flex()
                .items_center()
                .gap(px(10.))
                .child(seg(cpu_lbl, p.cpu, "18%"))
                .child(sep())
                .child(seg(gpu_lbl, p.gpu, "24%"))
                .child(sep())
                .child(seg(mem_lbl, p.memory, "46%"))
                .child(sep())
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.muted)
                        .child("14:32"),
                )
                .into_any_element()
        };

        div()
            .absolute()
            .inset_0()
            .child(monitor_editor::backdrop(
                self.stage_backdrop(),
                px(STAGE_CORNER),
                dark,
            ))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(
                        !(monitor.enabled
                            || crate::shell::alcor_runtime::is_game_auto_open_desk_active()),
                        |place| place.opacity(OFF),
                    )
                    .child(showcase),
            )
            .into_any_element()
    }

    /// Full-width realistic Windows 11 taskbar strip centered inside the inset Scheme D stage.
    fn bar_card_picture(&mut self, compact: bool, _window: &mut Window, _cx: &App) -> AnyElement {
        let p = self.nav.palette;
        let dark = p.dark;
        let tb = &self.held.settings.taskbar_monitor;
        let on = tb.enabled;
        let style = tb.style;
        let strip_bg = if dark {
            hsla(220. / 360., 0.16, 0.13, 0.95)
        } else {
            hsla(0., 0., 1., 0.95)
        };
        let border = if dark {
            hsla(0., 0., 1., 0.13)
        } else {
            hsla(215. / 360., 0.22, 0.78, 0.78)
        };
        let app_dot_bg = if dark {
            hsla(0., 0., 1., 0.14)
        } else {
            hsla(215. / 360., 0.24, 0.24, 0.14)
        };
        let shadow = BoxShadow {
            color: hsla(
                220. / 360.,
                0.38,
                if dark { 0.02 } else { 0.20 },
                if dark { 0.48 } else { 0.12 },
            ),
            offset: point(px(0.), px(7.)),
            blur_radius: px(18.),
            spread_radius: px(-3.),
            inset: false,
        };
        let cpu_lbl = label("components.metrics.group.cpu");
        let gpu_lbl = label("components.metrics.group.gpu");
        let mem_lbl = label("components.metrics.group.memory");

        let module: AnyElement = match style {
            TaskbarStyle::Labels => {
                let row = |k: String, c: Hsla, v: &'static str| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(div().text_size(px(10.)).text_color(c).child(k))
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_color(p.ink)
                                .child(v),
                        )
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(row(cpu_lbl, p.cpu, "18%"))
                            .child(row(mem_lbl, p.memory, "46%")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(p.network)
                                    .child("↓ 24 KB/s"),
                            )
                            .child(div().text_size(px(9.5)).text_color(p.io).child("↑ 6 KB/s")),
                    )
                    .into_any_element()
            }
            TaskbarStyle::Graphs => {
                let bar_row = |k: String, c: Hsla, pct: f32, v: &'static str| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(
                            div()
                                .w(px(24.))
                                .text_size(px(9.5))
                                .text_color(p.muted)
                                .child(k),
                        )
                        .child(
                            div()
                                .w(px(46.))
                                .h(px(4.))
                                .rounded_full()
                                .bg(if dark {
                                    hsla(0., 0., 1., 0.12)
                                } else {
                                    hsla(220. / 360., 0.18, 0.86, 0.9)
                                })
                                .child(div().w(relative(pct)).h_full().rounded_full().bg(c)),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_color(p.ink)
                                .child(v),
                        )
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(bar_row(cpu_lbl, p.cpu, 0.28, "18%"))
                    .child(bar_row(mem_lbl, p.memory, 0.56, "46%"))
                    .into_any_element()
            }
            TaskbarStyle::Curves => {
                let curve_box = |k: String, c: Hsla, v: &'static str, pts: &'static [f32]| {
                    div()
                        .w(px(56.))
                        .px(px(5.))
                        .pt(px(3.))
                        .pb(px(2.))
                        .rounded(px(5.))
                        .bg(c.opacity(if dark { 0.16 } else { 0.10 }))
                        .border_1()
                        .border_color(c.opacity(if dark { 0.30 } else { 0.24 }))
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_size(px(8.5)).text_color(c).child(k))
                                .child(
                                    div()
                                        .text_size(px(8.5))
                                        .font_weight(theme::LABEL_WEIGHT)
                                        .text_color(p.ink)
                                        .child(v),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(11.))
                                .child(mini_curve_canvas(pts, c, 0.16, 1.3)),
                        )
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(curve_box(
                        cpu_lbl,
                        p.cpu,
                        "18%",
                        &[0.18, 0.36, 0.28, 0.65, 0.52, 0.72],
                    ))
                    .child(curve_box(
                        gpu_lbl,
                        p.gpu,
                        "24%",
                        &[0.24, 0.18, 0.54, 0.44, 0.76, 0.62],
                    ))
                    .child(curve_box(
                        mem_lbl,
                        p.memory,
                        "46%",
                        &[0.50, 0.52, 0.58, 0.60, 0.64, 0.68],
                    ))
                    .into_any_element()
            }
            TaskbarStyle::Capsules => {
                let pill = |k: String, c: Hsla, v: &'static str| {
                    div()
                        .px(px(7.))
                        .py(px(3.))
                        .rounded_full()
                        .bg(c.opacity(if dark { 0.18 } else { 0.11 }))
                        .border_1()
                        .border_color(c.opacity(if dark { 0.34 } else { 0.24 }))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(div().size(px(5.)).rounded_full().bg(c))
                        .child(div().text_size(px(9.)).text_color(p.muted).child(k))
                        .child(
                            div()
                                .text_size(px(9.5))
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_color(p.ink)
                                .child(v),
                        )
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(pill(cpu_lbl, p.cpu, "18%"))
                    .child(pill(gpu_lbl, p.gpu, "24%"))
                    .child(pill(mem_lbl, p.memory, "46%"))
                    .into_any_element()
            }
            TaskbarStyle::Figures => {
                let fig = |c: Hsla, v: &'static str| {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_color(p.ink)
                                .child(v),
                        )
                        .child(div().w(px(18.)).h(px(2.5)).rounded_full().bg(c))
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(fig(p.cpu, "18%"))
                    .child(fig(p.gpu, "24%"))
                    .child(fig(p.memory, "46%"))
                    .into_any_element()
            }
        };

        // Windows 11 Start 4-quadrant emblem + 2 minimal app icon silhouettes
        let win_cell = || {
            div()
                .size(px(4.5))
                .rounded(px(0.8))
                .bg(p.accent.opacity(0.85))
        };
        let start_emblem = div()
            .size(px(18.))
            .rounded(px(4.))
            .bg(p.accent.opacity(if dark { 0.28 } else { 0.22 }))
            .p(px(3.5))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(win_cell())
                    .child(win_cell()),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(win_cell())
                    .child(win_cell()),
            );

        let left_apps = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .flex_shrink_0()
            .child(start_emblem)
            .when(!compact, |d| {
                d.child(div().size(px(16.)).rounded(px(4.)).bg(app_dot_bg))
                    .child(div().size(px(16.)).rounded(px(4.)).bg(app_dot_bg))
            });

        let tray_clock = div()
            .flex()
            .items_center()
            .pl(px(10.))
            .border_l_1()
            .border_color(if dark {
                hsla(0., 0., 1., 0.10)
            } else {
                hsla(215. / 360., 0.18, 0.84, 0.8)
            })
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .line_height(relative(1.15))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child("14:32"),
                    )
                    .child(div().text_size(px(8.5)).text_color(p.muted).child("12/31")),
            );

        let tb_on_left = crate::shell::taskbar_place(tb) == TaskbarPlace::Start;
        let base_bar = div()
            .w_full()
            .overflow_hidden()
            .h(px(46.))
            .px(px(if compact { 8. } else { 12. }))
            .rounded(px(9.))
            .bg(strip_bg)
            .border_1()
            .border_color(border)
            .shadow(vec![shadow])
            .flex()
            .items_center()
            .justify_between()
            .gap(px(if compact { 6. } else { 10. }));
        let simulated_bar = if tb_on_left {
            base_bar
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(if compact { 6. } else { 10. }))
                        .min_w_0()
                        .child(module)
                        .when(!compact, |d| d.child(left_apps)),
                )
                .when(!compact, |d| d.child(tray_clock))
        } else {
            base_bar.child(left_apps).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(if compact { 6. } else { 10. }))
                    .min_w_0()
                    .child(module)
                    .when(!compact, |d| d.child(tray_clock)),
            )
        };

        div()
            .absolute()
            .inset_0()
            .child(monitor_editor::backdrop(
                self.stage_backdrop(),
                px(STAGE_CORNER),
                dark,
            ))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!on, |place| place.opacity(OFF))
                    .child(simulated_bar),
            )
            .into_any_element()
    }
}

/// Draws a crisp GPUI polyline + translucent area fill for showcase sparkline cards.
fn mini_curve_canvas(
    pts: &'static [f32],
    color: Hsla,
    fill_alpha: f32,
    stroke_width: f32,
) -> impl IntoElement {
    let fill_color = color.opacity(fill_alpha);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 4. || h <= 4. || pts.len() < 2 {
                return;
            }
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let mut fp = PathBuilder::fill();
            fp.move_to(point(px(x0), px(y0 + h)));
            let mut sp = PathBuilder::stroke(px(stroke_width));
            let denom = (pts.len() - 1) as f32;
            for (i, &v) in pts.iter().enumerate() {
                let fx = i as f32 / denom;
                let pt = point(px(x0 + fx * w), px(y0 + h - v * (h - 3.0) - 1.5));
                fp.line_to(pt);
                if i == 0 {
                    sp.move_to(pt);
                } else {
                    sp.line_to(pt);
                }
            }
            fp.line_to(point(px(x0 + w), px(y0 + h)));
            fp.close();
            if let Ok(path) = fp.build() {
                window.paint_path(path, fill_color);
            }
            if let Ok(path) = sp.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
}

/// A monitor's `style` and the `names` of what it shows, `count` devices:
/// all of them, then without the last, down to the first alone. Those that
/// leave devices out, or name several at once, say how many there are.
fn summaries(style: &str, names: &[String], count: usize) -> Vec<String> {
    if names.is_empty() {
        let names = label("components.editor.nothing");
        return vec![tr!("components.editor.shows", style = style, names = names)];
    }
    (1..=names.len())
        .rev()
        .map(|listed| {
            let names = names[..listed].join(&label("common.listSeparator"));
            if listed == count {
                tr!("components.editor.shows", style = style, names = names)
            } else {
                theme::counted(
                    "components.editor.showsMore",
                    count as u64,
                    &[("style", &style), ("names", &names)],
                )
            }
        })
        .collect()
}

/// A line of the first of `texts`, each shorter than the one before it, that
/// has room in it; of the last, cut short, if none has.
fn first_fitting(texts: Vec<String>, size: Pixels) -> impl IntoElement {
    let line = canvas(
        move |bounds, window, cx| {
            let fits = |text: &&String| {
                theme::text_width(text, size, window, cx).ceil() <= bounds.size.width
            };
            let text = texts.iter().find(fits).or(texts.last());
            let mut line = div()
                .w(bounds.size.width)
                .truncate()
                .children(text.cloned())
                .into_any_element();
            line.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            line
        },
        |_, mut line, window, cx| line.paint(window, cx),
    );
    div()
        .relative()
        // As tall as a line of text.
        .child(div().invisible().child("0"))
        .child(line.absolute().inset_0())
}

#[cfg(test)]
mod tests {
    use super::{DESKTOP, TASKBAR, summaries};
    use crate::frontend::theme::label;

    /// A key that has no text would show as itself.
    #[test]
    fn a_search_shows_every_setting_of_the_editor_under_a_title() {
        crate::catalog::register();
        for setting in DESKTOP.iter().chain(&TASKBAR) {
            for key in std::iter::once(&setting.title).chain(setting.terms) {
                assert_ne!(label(key), *key);
            }
        }
    }

    #[test]
    fn a_summary_says_how_many_devices_it_does_not_name() {
        crate::catalog::register();
        let names = ["One", "Two", "Three"].map(str::to_owned);
        let whole = summaries("Style", &names, 3);
        assert_eq!(whole.len(), 3);
        assert!(names.iter().all(|name| whole[0].contains(name)));
        assert!(!whole[0].contains('3'));
        for (left_out, text) in whole.iter().enumerate().skip(1) {
            assert!(names[..3 - left_out].iter().all(|name| text.contains(name)));
            assert!(
                names[3 - left_out..]
                    .iter()
                    .all(|name| !text.contains(name))
            );
            assert!(text.contains('3'));
        }
        // Two of a kind go by one name.
        assert!(summaries("Style", &names, 4)[0].contains('4'));
        assert_eq!(summaries("Style", &[], 0).len(), 1);
    }
}
