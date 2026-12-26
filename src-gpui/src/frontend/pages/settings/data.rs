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
            .btn(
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
            .btn(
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

    pub(super) fn trigger_data_storage_scan(&mut self, cx: &mut Context<Self>) {
        if self.overlay.data_storage_scanning {
            return;
        }
        self.overlay.data_storage_scanning = true;
        let temp_dir = self.held.settings.alcor.replay.temp_dir.clone();
        let log_dir = self.host.path().app_log_dir().ok();
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move {
                    alcor_app::data_storage::scan_local_data(&temp_dir, log_dir.as_deref())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.overlay.data_storage_scanning = false;
                this.overlay.data_storage_report = Some(report);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn data_storage_card(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        use super::super::section_rail::folding;

        let p = self.nav.palette;
        let expanded = self.overlay.data_storage_expanded;
        let scanning = self.overlay.data_storage_scanning;
        let toggle_id = SharedString::from("settings-data-storage-toggle");
        let expand_btn = self
            .btn_small(
                toggle_id.clone(),
                label(if expanded {
                    "settings.data.storage.collapse"
                } else {
                    "settings.data.storage.expand"
                }),
                None,
                crate::frontend::widgets::Tone::Ghost,
            )
            .aria_expanded(expanded)
            .child(self.moving_icon(
                &toggle_id,
                if expanded { "ChevronUp" } else { "ChevronDown" },
                Some(p.ink),
                Some(px(12.)),
            ))
            .child(self.icon_probe(&toggle_id))
            .on_click(cx.listener(|this, _, _, cx| {
                let next = !this.overlay.data_storage_expanded;
                this.overlay.data_storage_expanded = next;
                if next {
                    this.trigger_data_storage_scan(cx);
                }
                cx.notify();
            }))
            .into_any_element();

        let mut header_controls: Vec<AnyElement> = Vec::new();
        if let Some(ref report) = self.overlay.data_storage_report {
            let total_str = theme::bytes(report.total_bytes as f64, false);
            header_controls.push(
                div()
                    .text_size(theme::font(12.))
                    .font_features(theme::tabular())
                    .text_color(p.muted)
                    .child(tr!("settings.data.storage.total", size = total_str))
                    .into_any_element(),
            );
        }
        header_controls.push(expand_btn);

        let busy_capture = crate::shell::alcor_runtime::is_replay_active()
            || crate::shell::alcor_runtime::is_recording()
            || crate::shell::alcor_runtime::is_saving_replay()
            || crate::shell::alcor_runtime::is_saving_record();

        let inner_body: AnyElement = {
            let mut col = div()
                .pt(px(10.))
                .pl(px(cards::BODY_INDENT))
                .flex()
                .flex_col()
                .gap(px(10.));

            if scanning && self.overlay.data_storage_report.is_none() {
                col = col.child(
                    div()
                        .py(px(8.))
                        .text_size(theme::font(12.5))
                        .text_color(p.muted)
                        .child(label("settings.data.storage.scanning")),
                );
            } else if let Some(report) = self.overlay.data_storage_report.clone() {
                let total_str = theme::bytes(report.total_bytes as f64, false);
                let root_str = report.root_dir.to_string_lossy().to_string();
                let cleanable_bytes: u64 = report
                    .items
                    .iter()
                    .filter(|it| it.cleanable && !(it.key == "replayCache" && busy_capture))
                    .map(|it| it.bytes)
                    .sum();

                let bucket_meta = |key: &str| -> (&'static str, Hsla) {
                    match key {
                        "replayCache" => ("PlayIcon", p.gpu),
                        "faultTrace" => ("ShieldAlertIcon", p.io),
                        "stutterTrace" => ("PulseIcon", p.cpu),
                        "signatures" => ("ShieldCheckIcon", p.memory),
                        "logs" => ("DocumentIcon", p.network),
                        _ => ("SettingsIcon", p.muted),
                    }
                };

                // Visual proportional stacked bar
                let mut bar = div()
                    .w_full()
                    .h(px(8.))
                    .rounded(px(999.))
                    .overflow_hidden()
                    .bg(if p.dark {
                        p.hover
                    } else {
                        theme::mix(p.layer, p.ink, 0.06)
                    })
                    .flex()
                    .items_stretch();
                if report.total_bytes > 0 {
                    for it in &report.items {
                        if it.bytes == 0 {
                            continue;
                        }
                        let (_, color) = bucket_meta(it.key);
                        let frac = (it.bytes as f64 / report.total_bytes as f64).clamp(0.015, 1.0)
                            as f32;
                        bar = bar.child(
                            div()
                                .h_full()
                                .w(relative(frac))
                                .min_w(px(3.))
                                .bg(color),
                        );
                    }
                }

                let open_btn = self
                    .btn_small(
                        "settings-data-storage-open",
                        label("settings.data.storage.openDir"),
                        Some("FolderIcon"),
                        crate::frontend::widgets::Tone::Plain,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.request(
                            crate::app_command::AppCommand::AlcorOpenDir {
                                path: root_str.clone(),
                            },
                            None,
                            crate::app_command::RequestMeta::default(),
                            window,
                            cx,
                        );
                    }));
                let rescan_btn = self
                    .btn_small(
                        "settings-data-storage-rescan",
                        label("settings.data.storage.rescan"),
                        Some("RefreshIcon"),
                        crate::frontend::widgets::Tone::Plain,
                    )
                    .disabled(scanning)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.trigger_data_storage_scan(cx);
                    }));
                let clean_all_btn = self
                    .btn_small(
                        "settings-data-storage-clean-all",
                        label("settings.data.storage.cleanAll"),
                        Some("TrashIcon"),
                        crate::frontend::widgets::Tone::Plain,
                    )
                    .disabled(cleanable_bytes == 0 || scanning)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let temp_dir = this.held.settings.alcor.replay.temp_dir.clone();
                        let log_dir = this.host.path().app_log_dir().ok();
                        let busy = crate::shell::alcor_runtime::is_replay_active()
                            || crate::shell::alcor_runtime::is_recording()
                            || crate::shell::alcor_runtime::is_saving_replay()
                            || crate::shell::alcor_runtime::is_saving_record();
                        this.overlay.data_storage_scanning = true;
                        cx.notify();
                        cx.spawn(async move |this, cx| {
                            let ((_, skipped_busy), report) = cx
                                .background_executor()
                                .spawn(async move {
                                    let r = alcor_app::data_storage::clean_all_cleanable(
                                        &temp_dir,
                                        log_dir.as_deref(),
                                        busy,
                                    );
                                    let rep = alcor_app::data_storage::scan_local_data(
                                        &temp_dir,
                                        log_dir.as_deref(),
                                    );
                                    (r, rep)
                                })
                                .await;
                            let _ = this.update(cx, |this, cx| {
                                this.overlay.data_storage_scanning = false;
                                this.overlay.data_storage_report = Some(report);
                                this.notify_toast(
                                    if skipped_busy {
                                        widgets::ToastKind::Info
                                    } else {
                                        widgets::ToastKind::Success
                                    },
                                    label(if skipped_busy {
                                        "settings.data.storage.cleanedSkipBusy"
                                    } else {
                                        "settings.data.storage.cleaned"
                                    }),
                                );
                                cx.notify();
                            });
                        })
                        .detach();
                    }));

                col = col
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(theme::font(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.ink)
                                            .font_features(theme::tabular())
                                            .child(tr!(
                                                "settings.data.storage.total",
                                                size = total_str
                                            )),
                                    )
                                    .when(cleanable_bytes > 0, |d| {
                                        d.child(
                                            div()
                                                .text_size(theme::font(11.5))
                                                .text_color(p.muted)
                                                .font_features(theme::tabular())
                                                .child(tr!(
                                                    "settings.data.storage.cleanableHint",
                                                    size = theme::bytes(
                                                        cleanable_bytes as f64,
                                                        false
                                                    )
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(clean_all_btn)
                                    .child(open_btn)
                                    .child(rescan_btn),
                            ),
                    )
                    .child(bar);

                let mut rows = div()
                    .flex()
                    .flex_col()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(p.stroke.opacity(0.8))
                    .bg(p.background.opacity(if p.dark { 0.45 } else { 0.65 }))
                    .overflow_hidden();

                for (idx, item) in report.items.into_iter().enumerate() {
                    let key = item.key;
                    let (glyph, dot_col) = bucket_meta(key);
                    let size_str = if item.bytes == 0 {
                        "0 B".to_string()
                    } else {
                        theme::bytes(item.bytes as f64, false)
                    };
                    let is_replay_busy = key == "replayCache" && busy_capture;
                    let is_empty = item.bytes == 0;

                    let right_el: AnyElement = if !item.cleanable {
                        div()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(999.))
                            .bg(p.muted.opacity(0.12))
                            .text_size(theme::font(11.5))
                            .text_color(p.muted)
                            .child(label("settings.data.storage.protected"))
                            .into_any_element()
                    } else if is_replay_busy {
                        div()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(999.))
                            .bg(p.io.opacity(0.14))
                            .text_size(theme::font(11.5))
                            .text_color(p.io)
                            .child(label("settings.data.storage.busyCapture"))
                            .into_any_element()
                    } else {
                        self.btn_small(
                            format!("settings-data-clean-{key}"),
                            label("settings.data.storage.clean"),
                            None,
                            crate::frontend::widgets::Tone::Plain,
                        )
                        .disabled(is_empty || scanning)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let temp_dir = this.held.settings.alcor.replay.temp_dir.clone();
                            let log_dir = this.host.path().app_log_dir().ok();
                            let busy = crate::shell::alcor_runtime::is_replay_active()
                                || crate::shell::alcor_runtime::is_recording()
                                || crate::shell::alcor_runtime::is_saving_replay()
                                || crate::shell::alcor_runtime::is_saving_record();
                            this.overlay.data_storage_scanning = true;
                            cx.notify();
                            cx.spawn(async move |this, cx| {
                                let (res, report) = cx
                                    .background_executor()
                                    .spawn(async move {
                                        let r = alcor_app::data_storage::clean_category(
                                            key,
                                            &temp_dir,
                                            log_dir.as_deref(),
                                            busy,
                                        );
                                        let rep = alcor_app::data_storage::scan_local_data(
                                            &temp_dir,
                                            log_dir.as_deref(),
                                        );
                                        (r, rep)
                                    })
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    this.overlay.data_storage_scanning = false;
                                    this.overlay.data_storage_report = Some(report);
                                    match res {
                                        Ok(()) => this.notify_toast(
                                            widgets::ToastKind::Success,
                                            label("settings.data.storage.cleaned"),
                                        ),
                                        Err("replay_busy") => this.notify_toast(
                                            widgets::ToastKind::Info,
                                            label("settings.data.storage.busyCapture"),
                                        ),
                                        Err("locked") => this.notify_toast(
                                            widgets::ToastKind::Info,
                                            label("settings.data.storage.lockedNotice"),
                                        ),
                                        Err(_) => {}
                                    }
                                    cx.notify();
                                });
                            })
                            .detach();
                        }))
                        .into_any_element()
                    };

                    rows = rows.child(
                        div()
                            .min_h(px(46.))
                            .px(px(12.))
                            .py(px(8.))
                            .when(idx > 0, |d| {
                                d.border_t_1().border_color(p.stroke.opacity(0.6))
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .size(px(26.))
                                            .rounded(px(6.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .bg(dot_col.opacity(if p.dark { 0.18 } else { 0.12 }))
                                            .child(icon(glyph, dot_col).size(px(13.))),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.))
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if is_empty { p.muted } else { p.ink })
                                                    .child(label(&format!(
                                                        "settings.data.storage.item.{key}"
                                                    ))),
                                            )
                                            .child(
                                                div()
                                                    .text_size(theme::font(11.5))
                                                    .text_color(p.muted)
                                                    .child(label(&format!(
                                                        "settings.data.storage.itemDesc.{key}"
                                                    ))),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .min_w(px(66.))
                                            .flex()
                                            .justify_end()
                                            .text_size(theme::font(12.5))
                                            .font_weight(if is_empty {
                                                FontWeight::NORMAL
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if is_empty { p.faint } else { p.ink })
                                            .font_features(theme::tabular())
                                            .child(size_str),
                                    )
                                    .child(right_el),
                            ),
                    );
                }

                col = col.child(rows);
            }

            col.into_any_element()
        };

        let folded = folding(
            "dataStorage-fold".into(),
            expanded,
            0,
            0.,
            inner_body,
            window,
            cx,
        );

        let title = label("settings.data.storage.title");
        let desc = label("settings.data.storage.desc");
        SectionCard::new(
            self.setting_frame(
                "dataStorage",
                self.glyph("DiskIcon"),
                title.clone(),
                Some(desc.clone().into_any_element()),
                None,
                header_controls,
                folded,
            ),
            [title, desc],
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
