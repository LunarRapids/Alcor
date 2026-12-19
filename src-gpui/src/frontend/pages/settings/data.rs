//! Data and history: the sampling interval and the background intervals
//! (the tray's is on the Components page), freeing memory while the window
//! is hidden, the byte and network units and clearing the history. The
//! history's own cards are in `history::settings`.
use super::super::section_rail::SectionCard;
use super::*;
use crate::frontend::units::{ByteUnit, ByteUnitExt, MEGA};
use crate::settings::Settings;

/// The background interval the settings hold for `away` ("minimized" or
/// "tray"), ms.
fn background_interval(settings: &Settings, away: &str) -> u64 {
    if away == "minimized" || away == "both" {
        settings.minimized_interval
    } else {
        settings.tray_interval
    }
}

impl Desktop {
    // ---- Data -------------------------------------------------------------------

    pub(super) fn data_cards(
        &mut self,
        cards: &mut Vec<SectionCard>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let intervals = [500u64, 1000, 2000, 5000];
        let current = self.interval;
        let interval = self.select(
            "sample-interval",
            label("shell.interval.label"),
            intervals
                .iter()
                .map(|ms| {
                    tr!(
                        "shell.interval.option",
                        seconds = crate::regional::seconds(*ms)
                    )
                })
                .collect(),
            intervals.iter().position(|ms| *ms == current),
            false,
            move |this, index, window, cx| {
                this.act(FrontendAction::Interval(intervals[index]), window, cx)
            },
            cx,
        );
        let interval_capped =
            alcor_core::qos::dc_hardware_power_save_active() && self.interval < 2500;
        let interval_desc: AnyElement = if interval_capped {
            let p = self.nav.palette;
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(label("settings.data.intervalDesc"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_color(p.accent)
                        .child(icon("InfoIcon", p.accent).size(px(13.)))
                        .child(label("settings.data.intervalDcCappedNote")),
                )
                .into_any_element()
        } else {
            label("settings.data.intervalDesc").into_any_element()
        };
        let interval_title = label("shell.interval.label");
        cards.push(SectionCard::new(
            self.setting(
                "interval",
                self.glyph("TimerIcon"),
                interval_title.clone(),
                Some(interval_desc),
                None,
                vec![interval],
            ),
            [interval_title, label("settings.data.intervalDesc")],
        ));
        let minutes = self.release_hidden_minutes();
        let release = self.select(
            "settings-release-hidden",
            label("settings.data.releaseHidden.title"),
            RELEASE_HIDDEN_MINUTES
                .iter()
                .map(|m| match m {
                    0 => label("settings.data.releaseHidden.never"),
                    _ => tr!("settings.data.releaseHidden.option", minutes = *m),
                })
                .collect(),
            RELEASE_HIDDEN_MINUTES.iter().position(|m| *m == minutes),
            false,
            move |this, index, window, cx| {
                this.preference(
                    "memory.releaseHidden",
                    json!(RELEASE_HIDDEN_MINUTES[index]),
                    window,
                    cx,
                );
            },
            cx,
        );
        cards.push(self.setting_text(
            "releaseHidden",
            "MemoryIcon",
            "settings.data.releaseHidden.title",
            "settings.data.releaseHidden.desc",
            vec![release],
        ));
    }

    pub(super) fn config_backup_card(&mut self, cx: &mut Context<Self>) -> SectionCard {
        let export_btn = self
            .btn_small(
                "settings-backup-export",
                label("settings.data.backup.export"),
                Some("DumpIcon"),
                crate::frontend::widgets::Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    crate::app_command::AppCommand::AlcorExportFullConfig,
                    None,
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();
        let import_btn = self
            .btn_small(
                "settings-backup-import",
                label("settings.data.backup.import"),
                Some("FolderIcon"),
                crate::frontend::widgets::Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.ask(
                    label("settings.data.backup.confirmTitle"),
                    label("settings.data.backup.confirmBody"),
                    label("settings.data.backup.import"),
                    false,
                    |this, window, cx| {
                        this.request(
                            crate::app_command::AppCommand::AlcorImportFullConfig,
                            Some(Answer::Settings),
                            crate::app_command::RequestMeta::default(),
                            window,
                            cx,
                        );
                    },
                    window,
                    cx,
                );
            }))
            .into_any_element();
        self.setting_text(
            "configBackup",
            "FolderIcon",
            "settings.data.backup.title",
            "settings.data.backup.desc",
            vec![export_btn, import_btn],
        )
    }

    pub(super) fn net_unit_card(&self, cx: &mut Context<Self>) -> SectionCard {
        let byte_unit = ByteUnit::load(&self.prefs);
        let unit = self.prefs.get::<String>("netUnit", "bytes".into());
        let units = self.segments(
            "setting-netUnit",
            vec![
                (
                    byte_unit.rate_symbol(MEGA).into(),
                    None,
                    FrontendAction::Preference("netUnit".into(), json!("bytes")),
                    unit != "bits",
                ),
                (
                    "Mbps".into(),
                    None,
                    FrontendAction::Preference("netUnit".into(), json!("bits")),
                    unit == "bits",
                ),
            ],
            cx,
        );
        self.setting_text(
            "netUnit",
            "TransferIcon",
            "settings.data.netUnit.title",
            "settings.data.netUnit.desc",
            vec![units],
        )
    }

    pub(in crate::frontend) fn clear_history(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = theme::bytes(
            self.held
                .history_usage
                .get()
                .map_or(0., |usage| usage.usage.bytes as f64),
            false,
        );
        self.ask(
            label("settings.data.history.confirm.title"),
            tr!("settings.data.history.confirm.body", size = size),
            label("settings.data.history.clear"),
            true,
            |this, window, cx| {
                if this.options.fixture.is_some() {
                    return;
                }
                this.overlay.busy.insert("clearHistory".into());
                this.request(
                    crate::app_command::AppCommand::ClearHistory,
                    None,
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
    }

    /// How often to sample while minimized or in the tray; under 5 s only
    /// after a warning. `superseded` while a monitor keeps sampling at the
    /// refresh interval (`background_superseded`): faded, yet it still takes
    /// a choice for when the interval applies again.
    pub(in crate::frontend) fn background_select(
        &self,
        place: &str,
        away: &'static str,
        superseded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = background_interval(&self.held.settings, away);
        let choices = crate::settings::BACKGROUND_INTERVALS;
        let label_key = if away == "both" { "tray" } else { away };
        self.select_superseded(
            format!("{place}-background-{away}"),
            if away == "both" {
                label("settings.data.background.title")
            } else {
                label(&format!("settings.data.{away}.title"))
            },
            choices
                .iter()
                .map(|ms| {
                    tr!(
                        "shell.interval.option",
                        seconds = crate::regional::seconds(*ms)
                    )
                })
                .collect(),
            choices.iter().position(|ms| *ms == current),
            superseded,
            move |this, index, window, cx| {
                let ms = choices[index];
                let save =
                    move |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                        this.edit_settings(
                            crate::frontend::backend::settings_edit::background_intervals(away, ms),
                            window,
                            cx,
                        );
                    };
                if ms >= 5000 {
                    save(this, window, cx);
                } else {
                    let seconds = crate::regional::seconds(ms);
                    this.ask(
                        label(&format!("shell.background.confirm.{label_key}.title")),
                        alcor_core::i18n::format(
                            &format!("shell.background.confirm.{label_key}.body"),
                            &[("seconds", &seconds)],
                        ),
                        tr!("shell.background.confirm.accept", seconds = seconds),
                        false,
                        save,
                        window,
                        cx,
                    );
                }
            },
            cx,
        )
    }

    /// A background interval's card. While the interval does not apply (the
    /// desktop or taskbar monitor keeps sampling at the refresh interval,
    /// `shell::sampling_state`), its drop-down is faded and a note under the
    /// description says which monitor and how often it samples instead.
    pub(in crate::frontend) fn background_card(
        &self,
        place: &str,
        id: &str,
        glyph: &str,
        away: &'static str,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let superseded = self.background_superseded(away);
        let select = self.background_select(place, away, superseded.is_some(), cx);
        let title = if away == "both" {
            label("settings.data.background.title")
        } else {
            label(&format!("settings.data.{away}.title"))
        };
        let desc_text = if away == "both" {
            label("settings.data.background.desc")
        } else {
            label(&format!("settings.data.{away}.desc"))
        };
        let desc = div()
            .child(desc_text.clone())
            .children(superseded.map(|monitors| self.background_pace_note(monitors)));
        SectionCard::new(
            self.setting(
                id,
                self.glyph(glyph),
                title.clone(),
                Some(desc.into_any_element()),
                None,
                vec![select],
            ),
            [title, desc_text],
        )
    }

    /// Whether the desktop and the taskbar monitor are on, when either is
    /// and so keeps sampling at the refresh interval instead of `away`'s;
    /// none while that is the refresh interval anyway.
    fn background_superseded(&self, away: &str) -> Option<(bool, bool)> {
        let settings = &self.held.settings;
        if background_interval(settings, away) == self.interval {
            return None;
        }
        // As `sync_monitors` and `shell::apply_taskbar_monitor` decide.
        let desktop =
            settings.desktop_monitor.enabled && !settings.desktop_monitor.metrics.is_empty();
        let taskbar = settings.taskbar_monitor.enabled;
        (desktop || taskbar).then_some((desktop, taskbar))
    }

    /// Which monitors keep the refresh interval, and how often that samples.
    fn background_pace_note(&self, (desktop, taskbar): (bool, bool)) -> AnyElement {
        let seconds = crate::regional::seconds(self.interval);
        let text = match (desktop, taskbar) {
            (true, true) => tr!("settings.data.monitorPace.both", seconds = seconds),
            (true, false) => tr!("settings.data.monitorPace.desktop", seconds = seconds),
            _ => tr!("settings.data.monitorPace.taskbar", seconds = seconds),
        };
        let p = self.nav.palette;
        div()
            .mt(px(6.))
            .flex()
            .gap(px(6.))
            .text_color(p.ink)
            .child(
                div()
                    .flex_shrink_0()
                    .mt(px(1.))
                    .child(icon("InfoIcon", p.accent)),
            )
            .child(div().flex_1().min_w_0().child(text))
            .into_any_element()
    }
}
