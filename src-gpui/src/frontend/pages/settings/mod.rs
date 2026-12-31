//! Settings: cards grouped into sections, with a list of the sections on the
//! left that follows the scroll (`section_rail`).
//!
//! This module lays out the page and lists each section's cards; a card that
//! needs more than a switch or a choice (its controls, state and commands) is
//! in a submodule named for its section. `cards` holds the card frames and
//! controls the sections share (other pages build their cards with them
//! too), and `results` what the host's answers to settings commands change.
use super::section_rail::{RailEntry, RailSection, SectionCard};
use super::*;
use crate::frontend::widgets::Tone;

mod ai;
mod animation;
mod cards;
mod data;
mod fonts;
mod game_features;
mod hotkey;
mod language;
mod name_marks;
mod power;
mod privilege;
mod results;
mod rules;
mod shortcuts;
mod startup;
mod update;

pub(in crate::frontend) use animation::AdapterListing;
pub(in crate::frontend) use cards::BODY_INDENT;
pub(in crate::frontend) use fonts::{FontPick, FontRow, FontTarget, monitor_family};

pub(in crate::frontend) const SECTIONS: [&str; 5] =
    ["general", "privilege", "data", "power", "rules"];
fn section_icon(section: &str) -> &'static str {
    match section {
        "general" => "ThemeIcon",
        "privilege" => "ShieldIcon",
        "data" => "TimerIcon",
        "power" => "BatteryIcon",
        "rules" => "BoltIcon",
        _ => "InfoIcon",
    }
}
fn section_title(section: &str) -> String {
    match section {
        "general" => label("settings.sections.general"),
        "privilege" => label("settings.sections.privilegeSystem"),
        "data" => label("settings.sections.performance"),
        "power" => label("settings.sections.power"),
        "rules" => label("settings.sections.processRules"),
        _ => label(&format!("settings.sections.{section}")),
    }
}

/// A short local time for "last checked" (month-day hour:minute).
pub(super) fn short_time(ms: i64) -> String {
    let Ok(value) = time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)) else {
        return label("format.missing");
    };
    let offset = time::UtcOffset::local_offset_at(value).unwrap_or(time::UtcOffset::UTC);
    let value = value.to_offset(offset);
    format!(
        "{:02}-{:02} {:02}:{:02}",
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute()
    )
}

impl Desktop {
    /// Settings polls once on arrival; only the rule statistics and the
    /// state of AI access follow.
    pub(in crate::frontend) fn poll_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.nav.settings_epoch != Some(self.nav.page_epoch) {
            use crate::app_command::{AppCommand, RequestMeta};
            self.nav.settings_epoch = Some(self.nav.page_epoch);
            self.request(
                AppCommand::TaskManagerStatus,
                Some(Answer::Taskmgr),
                RequestMeta::default(),
                window,
                cx,
            );
            self.request(
                AppCommand::PrivilegedServiceStatus,
                Some(Answer::Privilege),
                RequestMeta::default(),
                window,
                cx,
            );
            self.request(
                AppCommand::AdministratorStatus,
                Some(Answer::Administrator),
                RequestMeta::default(),
                window,
                cx,
            );
            self.read_graphics_adapters(cx);
        }
        self.request(
            crate::app_command::AppCommand::RuleStats,
            Some(Answer::RuleStats),
            crate::app_command::RequestMeta::default(),
            window,
            cx,
        );
        self.request(
            crate::app_command::AppCommand::AiAccessStatus,
            Some(Answer::AiAccess),
            crate::app_command::RequestMeta::default(),
            window,
            cx,
        );
    }

    /// Opens Settings at a card, pointing it out.
    pub(in crate::frontend) fn locate_setting(
        &mut self,
        section: &str,
        item: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Leading to another page leads away from the file lock dialog too.
        if self
            .overlay
            .modal
            .as_ref()
            .is_some_and(|m| m.kind == dialogs::ModalKind::FileLock)
        {
            self.close_overlay(window, cx);
        }
        // The tray's settings are on the Components page, in its first section.
        if section == "components" {
            self.open_components("tray", window, cx);
        } else {
            self.set_settings_section(section, window, cx);
        }
        self.nav.located = Some(super::section_rail::Located::new(item));
    }

    pub(in crate::frontend) fn tick_settings(&mut self) -> bool {
        let mut changed = false;
        if self
            .nav
            .located
            .as_ref()
            .is_some_and(|located| located.at.elapsed() > Duration::from_millis(2000))
        {
            self.nav.located = None;
            changed = true;
        }
        if self
            .nav
            .focus_rule
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_millis(1600))
        {
            self.nav.focus_rule = None;
            changed = true;
        }
        changed
    }

    pub(in crate::frontend) fn settings_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.nav.located.is_some() || self.nav.focus_rule.is_some() {
            window.request_animation_frame();
        }
        let sections = SECTIONS
            .into_iter()
            .map(|section| RailSection {
                entry: RailEntry {
                    key: section,
                    name: section_title(section),
                    icon: section_icon(section),
                    dot: None,
                },
                headed: true,
                cards: self.settings_section_cards(section, window, cx),
                overlays: Vec::new(),
            })
            .collect();
        self.section_page(
            "settings",
            |this| &mut this.nav.settings_rail,
            sections,
            window,
            cx,
        )
    }

    fn settings_section_cards(
        &mut self,
        section: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let mut cards: Vec<SectionCard> = vec![];
        match section {
            "general" => {
                let autostart = self.setting_toggle(
                    "autostart",
                    "settings.startup.autostart.title",
                    self.held.settings.autostart,
                    |enabled| crate::app_command::AppCommand::SetAutostart { enabled },
                    window,
                    cx,
                );
                cards.push(self.setting_text(
                    "autostart",
                    "PowerIcon",
                    "settings.startup.autostart.title",
                    "settings.startup.autostart.desc",
                    vec![autostart],
                ));
                let default_page_keys: &[&str] = &[
                    DEFAULT_PAGE_LAST,
                    "processes",
                    "performance",
                    "services",
                    "startup",
                    "network",
                    "components",
                    "settings",
                    "system",
                    #[cfg(not(feature = "offline"))]
                    "about",
                ];
                let dp_last_label = label("settings.defaultPage.last");
                let default_page_labels = vec![
                    dp_last_label.clone(),
                    label("shell.page.processes"),
                    label("shell.page.performance"),
                    label("shell.page.services"),
                    label("shell.page.startup"),
                    label("shell.page.network"),
                    label("shell.page.components"),
                    label("shell.page.settings"),
                    label("shell.page.system"),
                    #[cfg(not(feature = "offline"))]
                    label("shell.page.about"),
                ];
                let cur_dp = self.held.settings.alcor.default_page.trim();
                let dp_sel = default_page_keys
                    .iter()
                    .position(|k| *k == cur_dp)
                    .or_else(|| default_page_keys.iter().position(|k| *k == "processes"));
                let dp_title = label("settings.defaultPage.title");
                let dp_desc = label("settings.defaultPage.desc");
                let dp_select = self.select(
                    "settings-default-page",
                    dp_title.clone(),
                    default_page_labels,
                    dp_sel,
                    false,
                    move |this, idx, window, cx| {
                        let key = default_page_keys[idx].to_string();
                        if key == DEFAULT_PAGE_LAST {
                            if this.prefs.get::<String>("page", String::new())
                                != this.nav.page.as_str()
                            {
                                this.prefs.set("page", this.nav.page);
                            }
                            if let Some(sec) = this.nav.settings_rail.current_section()
                                && this.prefs.get::<String>("settingsSection", String::new()) != sec
                            {
                                this.prefs.set("settingsSection", sec);
                            }
                        }
                        this.send_alcor_update(|a| a.default_page = key, window, cx);
                    },
                    cx,
                );
                cards.push(SectionCard::new(
                    self.setting(
                        "defaultPage",
                        self.glyph("DashboardIcon"),
                        dp_title.clone(),
                        Some(dp_desc.clone().into_any_element()),
                        None,
                        vec![dp_select],
                    ),
                    [dp_title, dp_desc, dp_last_label],
                ));
                cards.push(self.hotkey_card(window, cx));
                let themes = ["system", "light", "dark"]
                    .map(|value| (value, label(&format!("settings.theme.{value}"))));
                let theme = String::from(self.held.settings.theme);
                let theme_title = label("settings.theme.title");
                let mut theme_terms = vec![theme_title.clone()];
                theme_terms.extend(themes.iter().map(|(_, text)| text.clone()));
                cards.push(SectionCard::new(
                    self.setting(
                        "theme",
                        self.glyph("ThemeIcon"),
                        theme_title,
                        None,
                        None,
                        vec![self.setting_choices(
                            "theme",
                            &theme,
                            &themes,
                            Some(|theme| crate::app_command::UiCommand::SetTheme {
                                theme: serde_json::from_value(json!(theme)).unwrap_or_default(),
                            }),
                            cx,
                        )],
                    ),
                    theme_terms,
                ));
                let positions = [("side", "NavSideIcon"), ("top", "NavTopIcon")];
                cards.push(self.setting_text(
                    "navigation",
                    if self.nav.nav_top {
                        "NavTopIcon"
                    } else {
                        "NavSideIcon"
                    },
                    "settings.navigation.title",
                    "settings.navigation.desc",
                    vec![self.segments(
                        "setting-navPosition",
                        positions
                            .into_iter()
                            .map(|(value, glyph)| {
                                (
                                    label(&format!("settings.navigation.{value}")),
                                    Some(glyph),
                                    FrontendAction::Preference("navPosition".into(), json!(value)),
                                    (value == "top") == self.nav.nav_top,
                                )
                            })
                            .collect(),
                        cx,
                    )],
                ));
                cards.push(self.appearance_setting(
                    &appearance::SCALE,
                    "ui-scale",
                    "InterfaceScaleIcon",
                    "settings.appearance.scaleTitle",
                    "settings.appearance.scaleDesc",
                    "%",
                    window,
                    cx,
                ));
                // Unified animation switch controlling both UI transitions and window show/hide motion.
                let motion_on = !cx.reduce_motion() && crate::window_motion::enabled();
                let motion = self.toggle(
                    "ui-motion",
                    label("settings.motion.combined.search"),
                    motion_on,
                    false,
                    |this, on, window, cx| {
                        let mode = if on { "on" } else { "off" };
                        this.preference("uiMotion", json!(mode), window, cx);
                        this.preference("windowMotion", json!(mode), window, cx);
                    },
                    window,
                    cx,
                );
                let motion_title = label("settings.motion.combined.title");
                let motion_desc = label("settings.motion.combined.desc");
                cards.push(SectionCard::new(
                    self.setting(
                        "uiMotion",
                        self.glyph("SparkleIcon"),
                        motion_title.clone(),
                        Some(motion_desc.clone().into_any_element()),
                        None,
                        vec![motion],
                    ),
                    [motion_title, motion_desc],
                ));
                let lang_title = label("settings.language.title");
                cards.push(SectionCard::new(
                    self.setting(
                        "language",
                        self.glyph("GlobeIcon"),
                        lang_title.clone(),
                        None,
                        None,
                        vec![self.language_select("settings-language", cx)],
                    ),
                    [lang_title],
                ));
                cards.push(self.game_features_card(window, cx));
                cards.push(self.config_backup_card(cx));
                cards.push(self.data_storage_card(window, cx));
            }
            "privilege" => {
                cards.push(self.administrator_card(false, window, cx));
                cards.push(self.service_card(cx));
                cards.push(self.task_manager_card(cx));
                if self.kernel_sensors_supported() {
                    cards.push(self.sensors_card(window, cx));
                }
                if self.held.settings.alcor.game_features_shown_elsewhere() {
                    cards.push(self.rtss_card(window, cx));
                }
                cards.push(self.telemetry_shm_card(window, cx));
                cards.push(self.ai_access_card(window, cx));
            }
            "data" => {
                self.data_cards(&mut cards, window, cx);
                cards.push(self.net_unit_card(cx));
                let chart = self.chart_select("chart-mode", window, cx);
                let chart_capped = alcor_core::qos::dc_balanced_animations_active()
                    && self.charts.clock.borrow().mode == crate::frontend::motion::Mode::Fluid;
                let chart_desc: AnyElement = if chart_capped {
                    let p = self.nav.palette;
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(label("settings.motion.chart.desc"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .text_color(p.accent)
                                .child(icon("InfoIcon", p.accent).size(px(13.)))
                                .child(label("settings.motion.chart.dcCappedNote")),
                        )
                        .into_any_element()
                } else {
                    label("settings.motion.chart.desc").into_any_element()
                };
                let chart_title = label("settings.motion.chart.title");
                cards.push(SectionCard::new(
                    self.setting(
                        "chartMode",
                        self.glyph("PulseIcon"),
                        chart_title.clone(),
                        Some(chart_desc),
                        None,
                        vec![chart],
                    ),
                    [chart_title, label("settings.motion.chart.desc")],
                ));
                let gpu = self.gpu_select(!self.held.settings.hardware_acceleration, cx);
                cards.push(
                    self.setting_text(
                        "graphicsAdapter",
                        "GpuIcon",
                        "settings.motion.gpu.title",
                        "settings.motion.gpu.desc",
                        vec![gpu],
                    )
                    .disabled(!self.held.settings.hardware_acceleration),
                );
            }
            "power" => {
                cards.extend(self.power_section_cards(window, cx));
            }
            "rules" => {
                cards.push(self.setting_text(
                    "vitalsMode",
                    "GaugeIcon",
                    "settings.vitals.title",
                    "settings.vitals.desc",
                    vec![self.vitals_mode_setting(cx)],
                ));
                let hold = self.toggle(
                    "holdOrder",
                    label("settings.holdOrder.title"),
                    self.hover_holds_order(),
                    false,
                    |this, on, window, cx| {
                        this.preference(tables::HOLD_ORDER, json!(on), window, cx);
                    },
                    window,
                    cx,
                );
                cards.push(self.setting_text(
                    "holdOrder",
                    "OrderIcon",
                    "settings.holdOrder.title",
                    "settings.holdOrder.desc",
                    vec![hold],
                ));
                cards.push(self.name_marks_setting(window, cx));
                cards.push(self.setting_text(
                    "processVisibility",
                    "EyeOffIcon",
                    "settings.visibility.title",
                    "settings.visibility.desc",
                    vec![self.visibility_editor_button(cx)],
                ));
                if self.held.settings.alcor.game_features_shown_elsewhere() {
                    cards.push(self.setting_text(
                        "gameRules",
                        "FilterIcon",
                        "settings.gameRules.title",
                        "settings.gameRules.desc",
                        vec![self.game_rules_editor_button(cx)],
                    ));
                }
                cards.push(self.setting_text(
                    "typeGrouping",
                    "AppsIcon",
                    "settings.typeGroups.title",
                    "settings.typeGroups.desc",
                    vec![self.type_grouping_setting(cx)],
                ));
                cards.push(self.rules_setting(cx));
            }
            _ => {}
        }
        cards
    }
}

#[cfg(test)]
mod tests {
    use super::short_time;

    #[test]
    fn short_time_uses_each_dates_local_offset() {
        // January and July exercise both offsets in DST zones.
        for seconds in [1_768_478_400, 1_784_116_800] {
            let value = time::OffsetDateTime::from_unix_timestamp(seconds).unwrap();
            let expected = value
                .to_offset(time::UtcOffset::local_offset_at(value).unwrap_or(time::UtcOffset::UTC));
            assert_eq!(
                short_time(seconds * 1000),
                format!(
                    "{:02}-{:02} {:02}:{:02}",
                    u8::from(expected.month()),
                    expected.day(),
                    expected.hour(),
                    expected.minute()
                )
            );
        }
    }
}
