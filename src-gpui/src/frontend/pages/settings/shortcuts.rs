//! The keyboard shortcuts sheet, opened from the hotkey section: the keys
//! and pointer gestures of the pages, tables and history.
use super::*;
use crate::frontend::recorder;
use crate::frontend::widgets::Tone;

impl Desktop {
    // ---- Keyboard shortcuts sheet ------------------------

    /// Keys as keycaps: chords split by " / ", keys by "+".
    /// A pointer gesture in words, in a quieter frame than a key's.
    fn shortcut_gesture(&self, gesture: &str) -> AnyElement {
        let p = self.nav.palette;
        div()
            .flex_shrink_0()
            .h(px(25.))
            .px(px(8.))
            .flex()
            .items_center()
            .border_1()
            .border_color(p.stroke)
            .rounded(px(5.))
            .text_size(theme::font(11.))
            .text_color(p.ink)
            .whitespace_nowrap()
            .child(gesture.to_owned())
            .into_any_element()
    }

    pub(in crate::frontend) fn shortcut_keys(&self, value: &str) -> AnyElement {
        let p = self.nav.palette;
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
        for (index, chord) in value.split(" / ").enumerate() {
            if index > 0 {
                row = row.child(
                    div()
                        .text_size(theme::font(10.))
                        .text_color(p.faint)
                        .child("/"),
                );
            }
            let mut keys = div().flex().items_center().gap(px(4.)).whitespace_nowrap();
            // The plus key alone is a key, not a chord of two empty ones.
            let parts = if chord == "+" {
                vec![chord]
            } else {
                chord.split('+').collect::<Vec<_>>()
            };
            for (part, key) in parts.into_iter().enumerate() {
                if part > 0 {
                    keys = keys.child(
                        div()
                            .text_size(theme::font(10.))
                            .text_color(p.faint)
                            .child("+"),
                    );
                }
                keys = keys.child(
                    div()
                        .min_w(px(24.))
                        .h(px(25.))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_b_2()
                        .border_color(p.stroke_strong)
                        .rounded(px(5.))
                        .bg(p.face)
                        .text_size(theme::font(11.))
                        .text_color(p.ink)
                        .child(recorder::key_label(key)),
                );
            }
            row = row.child(keys);
        }
        row.into_any_element()
    }

    pub(in crate::frontend) fn shortcuts_dialog(
        &self,
        dialog: gpui_kit::component::dialog::Dialog,
        id: u64,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::dialog::Dialog {
        let p = self.nav.palette;
        let settings = &self.held.settings;
        let alcor = &settings.alcor;
        let open = self
            .overlay
            .modal
            .as_ref()
            .filter(|m| m.id == id)
            .map(|m| m.args["open"].clone())
            .unwrap_or_default();

        let section_head = |title: String, right: Option<AnyElement>| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .mb(px(10.))
                .child(
                    div()
                        .text_size(theme::font(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .child(title),
                )
                .children(right)
        };

        let unbound_badge = || {
            div()
                .h(px(23.))
                .px(px(8.))
                .rounded(px(4.))
                .border_1()
                .border_dashed()
                .border_color(p.stroke_strong)
                .flex()
                .items_center()
                .text_size(theme::font(11.))
                .text_color(p.faint)
                .child(label("settings.shortcuts.disabled"))
                .into_any_element()
        };

        let chord_or_unbound = |raw: &str, enabled: bool| -> AnyElement {
            let trimmed = raw.trim();
            if !enabled || trimmed.is_empty() {
                unbound_badge()
            } else {
                let parts = recorder::shortcut_keys(trimmed);
                if parts.is_empty() {
                    self.shortcut_keys(trimmed)
                } else {
                    self.shortcut_keys(&parts.join("+"))
                }
            }
        };

        // ---- Section 1 (Top): Main window everyday actions + 3x3 page grid ----
        let action_card = |glyph: &str, title: String, keys: &str, desc: String| {
            div()
                .flex_1()
                .min_w_0()
                .px(px(14.))
                .py(px(11.))
                .border_1()
                .border_color(p.stroke)
                .rounded(px(8.))
                .bg(p.layer)
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .min_w_0()
                                .child(icon(glyph, p.accent).size(px(15.)).flex_shrink_0())
                                .child(
                                    div()
                                        .font_weight(theme::LABEL_WEIGHT)
                                        .text_size(theme::font(13.))
                                        .truncate()
                                        .child(title),
                                ),
                        )
                        .child(self.shortcut_keys(keys)),
                )
                .child(
                    div()
                        .text_size(theme::font(11.5))
                        .line_height(relative(1.45))
                        .text_color(p.muted)
                        .child(desc),
                )
        };

        let main_cards = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(action_card(
                        "SearchIcon",
                        label("settings.shortcuts.searchTitle"),
                        "Ctrl+F",
                        label("settings.shortcuts.search"),
                    ))
                    .child(action_card(
                        "RunTaskIcon",
                        label("tasks.title"),
                        "Ctrl+N",
                        label("settings.shortcuts.runTask"),
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(action_card(
                        "PauseIcon",
                        label("settings.shortcuts.pauseTitle"),
                        "Ctrl",
                        label("settings.shortcuts.pause"),
                    ))
                    .child(action_card(
                        "EndIcon",
                        label("common.endProcess"),
                        "Alt+E",
                        label("settings.shortcuts.end"),
                    )),
            );

        // 3x3 grid for 9 pages (Ctrl+1..9)
        let mut pages_grid = div().flex().flex_col().gap(px(6.));
        for chunk in PAGES.chunks(3).enumerate() {
            let (row_idx, slice) = chunk;
            let mut row = div().flex().gap(px(8.));
            for (col_idx, (page, glyph)) in slice.iter().enumerate() {
                let idx = row_idx * 3 + col_idx;
                row = row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.layer)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .min_w_0()
                                .child(icon(glyph, p.muted).size(px(14.)).flex_shrink_0())
                                .child(
                                    div()
                                        .text_size(theme::font(12.5))
                                        .truncate()
                                        .child(label(&format!("shell.page.{page}"))),
                                ),
                        )
                        .child(self.shortcut_keys(&format!("Ctrl+{}", idx + 1))),
                );
            }
            pages_grid = pages_grid.child(row);
        }

        // ---- Section 2 (Middle): Collapsible List & Table operations ----
        let table_expanded = boolean(&open, "table");
        let table_items: [(&str, &str); 15] = [
            ("↑ / ↓", "settings.shortcuts.select"),
            ("PageUp / PageDown", "settings.shortcuts.page"),
            ("Home / End", "settings.shortcuts.ends"),
            ("Shift+↑ / Shift+↓", "settings.shortcuts.selectRange"),
            ("Ctrl+A", "settings.shortcuts.selectAll"),
            (
                "settings.shortcuts.mouse.ctrlClick",
                "settings.shortcuts.pickRow",
            ),
            (
                "settings.shortcuts.mouse.shiftClick",
                "settings.shortcuts.pickRange",
            ),
            ("← / →", "settings.shortcuts.expand"),
            ("Enter", "settings.shortcuts.details"),
            ("Ctrl+C", "settings.shortcuts.copyName"),
            ("Ctrl+Shift+C", "settings.shortcuts.copyDetails"),
            ("Delete", "settings.shortcuts.endTable"),
            ("Shift+Delete", "settings.shortcuts.endDirect"),
            ("Esc", "settings.shortcuts.clear"),
            (
                "settings.shortcuts.mouse.shiftWheel",
                "settings.shortcuts.scrollSideways",
            ),
        ];
        let table_section = div()
            .border_1()
            .border_color(p.stroke)
            .rounded(px(8.))
            .bg(p.layer)
            .child(
                gpui_kit::base::Button::new("shortcut-group-table")
                    .w_full()
                    .line_height(theme::line_height())
                    .h(px(40.))
                    .px(px(14.))
                    .gap(px(8.))
                    .justify_start()
                    .rounded(px(8.))
                    .hover(move |s| s.bg(p.hover))
                    .child(icon("ProcessesIcon", p.accent).size(px(15.)))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(theme::LABEL_WEIGHT)
                            .child(label("settings.shortcuts.sectionTable")),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.5))
                            .text_color(p.muted)
                            .child(label(if table_expanded {
                                "settings.shortcuts.tableToggleHide"
                            } else {
                                "settings.shortcuts.tableToggleShow"
                            })),
                    )
                    .child(
                        icon(
                            if table_expanded {
                                "ChevronUp"
                            } else {
                                "ChevronDown"
                            },
                            p.muted,
                        )
                        .size(px(14.)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(modal) = &mut this.overlay.modal
                            && modal.id == id
                        {
                            let now = !boolean(&modal.args["open"], "table");
                            if !modal.args["open"].is_object() {
                                modal.args["open"] = json!({});
                            }
                            modal.args["open"]["table"] = json!(now);
                        }
                        window.refresh();
                        cx.notify();
                    })),
            )
            .when(table_expanded, |d| {
                d.child(
                    div()
                        .px(px(14.))
                        .pb(px(12.))
                        .pt(px(4.))
                        .border_t_1()
                        .border_color(p.stroke)
                        .flex()
                        .flex_col()
                        .gap(px(7.))
                        .children(table_items.iter().map(|(keys, text_key)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(16.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(theme::font(12.))
                                        .text_color(p.muted)
                                        .child(label(text_key)),
                                )
                                .child(if keys.starts_with("settings.") {
                                    self.shortcut_gesture(&label(keys))
                                } else {
                                    self.shortcut_keys(keys)
                                })
                        })),
                )
            });

        // ---- Section 3 (Bottom): Live-synced Global Hotkeys ----
        let tm_replaced = self
            .held
            .taskmgr
            .get()
            .is_some_and(|st| st.state == alcor_service::taskmgr::TaskmgrState::Enabled);
        let main_global_on = settings.hotkey_enabled && !settings.hotkey.trim().is_empty();
        let main_conflict = settings
            .hotkey_error
            .as_ref()
            .map(recorder::hotkey_error_text)
            .or_else(|| self.main_hotkey_alcor_conflict());
        let desk_toggle_title =
            if alcor.desktop_hotkey_mode == crate::settings::DesktopHotkeyMode::Hold {
                label("settings.shortcuts.globalDeskHold")
            } else {
                label("settings.shortcuts.globalDeskToggle")
            };
        use crate::frontend::state::AlcorHotkeySlot;
        let mut global_rows: Vec<(&str, String, AnyElement, Option<String>, Option<String>)> = vec![
            (
                "KeyboardIcon",
                label("settings.hotkey.title"),
                chord_or_unbound(&settings.hotkey, main_global_on),
                None,
                main_conflict,
            ),
            (
                "ShieldIcon",
                "Ctrl+Shift+Esc".to_owned(),
                self.shortcut_keys("Ctrl+Shift+Esc"),
                Some(label(if tm_replaced {
                    "settings.shortcuts.taskManagerActive"
                } else {
                    "settings.shortcuts.taskManagerInactive"
                })),
                None,
            ),
            (
                "ComputerIcon",
                desk_toggle_title,
                chord_or_unbound(&alcor.gamebar_hotkey, true),
                None,
                self.alcor_hotkey_conflict(AlcorHotkeySlot::DesktopToggle, &alcor.gamebar_hotkey),
            ),
            (
                "DashboardIcon",
                label("settings.shortcuts.globalDeskPreset"),
                chord_or_unbound(&alcor.desktop_preset_hotkey, true),
                None,
                self.alcor_hotkey_conflict(
                    AlcorHotkeySlot::DeskPresetCycle,
                    &alcor.desktop_preset_hotkey,
                ),
            ),
            (
                "DashboardIcon",
                label("settings.shortcuts.globalDeskStyle"),
                chord_or_unbound(&alcor.desktop_style_cycle_hotkey, true),
                None,
                self.alcor_hotkey_conflict(
                    AlcorHotkeySlot::DeskStyleCycle,
                    &alcor.desktop_style_cycle_hotkey,
                ),
            ),
            (
                "ChartLineIcon",
                label("settings.shortcuts.globalRecordToggle"),
                chord_or_unbound(&alcor.replay.record_hotkey_toggle, true),
                None,
                self.alcor_hotkey_conflict(
                    AlcorHotkeySlot::RecordToggle,
                    &alcor.replay.record_hotkey_toggle,
                ),
            ),
            (
                "PauseIcon",
                label("settings.shortcuts.globalRecordPause"),
                chord_or_unbound(&alcor.replay.record_hotkey_pause, true),
                None,
                self.alcor_hotkey_conflict(
                    AlcorHotkeySlot::RecordPause,
                    &alcor.replay.record_hotkey_pause,
                ),
            ),
            (
                "PlayIcon",
                label("settings.shortcuts.globalReplayToggle"),
                chord_or_unbound(&alcor.replay.hotkey_toggle, true),
                None,
                self.alcor_hotkey_conflict(
                    AlcorHotkeySlot::ReplayToggle,
                    &alcor.replay.hotkey_toggle,
                ),
            ),
            (
                "SaveIcon",
                label("settings.shortcuts.globalReplaySave"),
                chord_or_unbound(&alcor.replay.hotkey_save, true),
                None,
                self.alcor_hotkey_conflict(AlcorHotkeySlot::ReplaySave, &alcor.replay.hotkey_save),
            ),
            (
                "VolumeXIcon",
                label("components.alcor.audio.micMuteHk"),
                chord_or_unbound(&alcor.replay.mic_mute_hotkey, true),
                None,
                self.alcor_hotkey_conflict(AlcorHotkeySlot::MicMute, &alcor.replay.mic_mute_hotkey),
            ),
            (
                "SquareDashedIcon",
                label("settings.shortcuts.globalScreenshot"),
                chord_or_unbound(&alcor.screenshot.hotkey, alcor.screenshot.enabled),
                None,
                if alcor.screenshot.enabled {
                    self.alcor_hotkey_conflict(
                        AlcorHotkeySlot::Screenshot,
                        &alcor.screenshot.hotkey,
                    )
                } else {
                    None
                },
            ),
            (
                "PulseIcon",
                label("system.stutter.hkMarkTitle"),
                chord_or_unbound(
                    &alcor.stutter_trace.mark_stutter_hotkey,
                    alcor.stutter_trace.enabled,
                ),
                None,
                if alcor.stutter_trace.enabled {
                    self.alcor_hotkey_conflict(
                        AlcorHotkeySlot::StutterMark,
                        &alcor.stutter_trace.mark_stutter_hotkey,
                    )
                } else {
                    None
                },
            ),
        ];
        if alcor.game_features_shown_elsewhere() {
            let ge_on = alcor.stutter_trace.enabled && alcor.stutter_trace.game_stutter_enabled;
            global_rows.push((
                "TimerIcon",
                label("system.stutter.hkEnterTitle"),
                chord_or_unbound(&alcor.stutter_trace.mark_game_start_hotkey, ge_on),
                None,
                if ge_on {
                    self.alcor_hotkey_conflict(
                        AlcorHotkeySlot::GameEntered,
                        &alcor.stutter_trace.mark_game_start_hotkey,
                    )
                } else {
                    None
                },
            ));
        }

        let amber = hsla(36. / 360., 0.85, 0.45, 1.0);
        let global_list = div()
            .border_1()
            .border_color(p.stroke)
            .rounded(px(8.))
            .bg(p.layer)
            .flex()
            .flex_col()
            .children(global_rows.into_iter().enumerate().map(
                |(i, (glyph, title, keys_el, sub, conflict))| {
                    div()
                        .px(px(14.))
                        .py(px(9.))
                        .when(i > 0, |d| d.border_t_1().border_color(p.stroke))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(9.))
                                        .min_w_0()
                                        .flex_1()
                                        .child(icon(glyph, p.muted).size(px(14.)).flex_shrink_0())
                                        .child(
                                            div()
                                                .text_size(theme::font(12.5))
                                                .text_color(p.ink)
                                                .truncate()
                                                .child(if let Some(s) = sub { s } else { title }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .when(conflict.is_some(), |d| {
                                            d.child(
                                                div()
                                                    .px(px(6.))
                                                    .py(px(2.))
                                                    .rounded(px(4.))
                                                    .bg(amber.opacity(0.14))
                                                    .text_size(theme::font(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(amber)
                                                    .child(label(
                                                        "settings.shortcuts.conflictBadge",
                                                    )),
                                            )
                                        })
                                        .child(keys_el),
                                ),
                        )
                        .when_some(conflict, |d, msg| {
                            d.child(
                                div()
                                    .pl(px(23.))
                                    .text_size(theme::font(11.))
                                    .text_color(amber)
                                    .child(msg),
                            )
                        })
                },
            ));

        let body = div()
            .flex()
            .flex_col()
            .pt(px(18.))
            .px(px(24.))
            .pb(px(18.))
            // 1. Main window actions + 3x3 pages
            .child(section_head(label("settings.shortcuts.sectionMain"), None))
            .child(main_cards)
            .child(
                div()
                    .mt(px(14.))
                    .mb(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.muted)
                            .child(label("settings.shortcuts.navigation")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(theme::font(11.5))
                            .text_color(p.muted)
                            .child(self.shortcut_keys("Ctrl+Tab / Ctrl+Shift+Tab"))
                            .child(label("settings.shortcuts.cyclePages")),
                    ),
            )
            .child(pages_grid)
            // 2. Collapsible table actions
            .child(div().mt(px(16.)).child(table_section))
            // 3. Global hotkeys (live synced)
            .child(
                div().mt(px(18.)).child(section_head(
                    label("settings.shortcuts.sectionGlobal"),
                    Some(
                        div()
                            .text_size(theme::font(11.5))
                            .text_color(p.faint)
                            .child(label("settings.shortcuts.globalSyncedHint"))
                            .into_any_element(),
                    ),
                )),
            )
            .child(global_list)
            .child(
                div()
                    .mt(px(12.))
                    .text_size(theme::font(11.5))
                    .text_color(p.faint)
                    .child(label("settings.shortcuts.inputHint")),
            );
        let header = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .pt(px(20.))
            .px(px(24.))
            .pb(px(16.))
            .border_b_1()
            .border_color(p.stroke)
            .child(
                div()
                    .size(px(40.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(p.accent.opacity(0.24))
                    .rounded(px(10.))
                    .bg(p.accent.opacity(0.1))
                    .child(icon("KeyboardIcon", p.accent).size(px(22.))),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(self.dialog_title(label("settings.shortcuts.title")))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("settings.shortcuts.scope")),
                    ),
            )
            .child(
                self.btn(
                    format!("modal-{id}-x"),
                    "",
                    Some("DismissIcon"),
                    Tone::Plain,
                )
                .accessibility_label(label("common.close"))
                .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
            );
        dialog
            .child(
                self.dialog_body(id)
                    .child(div().flex().flex_col().child(header).child(body)),
            )
            .footer(
                self.measure(id, 1).child(
                    self.dialog_footer()
                        .py(px(12.))
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(self.shortcut_keys("Esc"))
                                .child(label("settings.shortcuts.close")),
                        )
                        .child(
                            self.btn(
                                format!("modal-{id}-close"),
                                label("common.close"),
                                None,
                                Tone::Accent,
                            )
                            .min_w(px(96.))
                            .track_focus(&self.focus_for(&format!("modal-{id}-primary"), cx))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                            ),
                        ),
                ),
            )
    }
}
