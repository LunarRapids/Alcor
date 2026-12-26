//! Display-only process filtering. Collection and system totals remain complete.
//! The rules are in `alcor_view_logic::visibility` (no GPUI); their editor is here.
use super::dialogs::Modal;
use super::*;
use alcor_view_logic::visibility::normalize;
pub(super) use alcor_view_logic::visibility::{RULES, Rules, preference};
use gpui_kit::component::dialog::Dialog;
use widgets::{Field, Tone};

impl Desktop {
    pub(in crate::frontend) fn visibility_rules(&self, page: Page) -> Option<Rules> {
        (matches!(page, Page::Processes | Page::Network) && self.prefs.get(preference(page), false))
            .then(|| Rules::load(&self.prefs))
    }

    pub(in crate::frontend) fn visibility_controls(&self, cx: &Context<Self>) -> AnyElement {
        let active = self.prefs.get(preference(self.nav.page), false);
        let key = preference(self.nav.page);
        let p = self.nav.palette;
        let title = label("processes.visibility.toggle");
        let hint = label(if active {
            "processes.visibility.show"
        } else if self.nav.page == Page::Network {
            "processes.visibility.networkHint"
        } else {
            "processes.visibility.processHint"
        });
        let anchors = self.nav.anchors.clone();
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .child(
                div()
                    .relative()
                    .child(
                        self.tool_button(
                            "hide-system",
                            "",
                            Some("EyeOffIcon"),
                            FrontendAction::Preference(key.into(), json!(!active)),
                            active,
                            cx,
                        )
                        .selected(active)
                        .accessibility_label(if active {
                            label("processes.visibility.show")
                        } else {
                            title
                        })
                        .when(active, |b| {
                            b.bg(p.accent.opacity(0.14))
                                .border_color(p.accent.opacity(0.5))
                        })
                        .tooltip(move |window, cx| {
                            widgets::wrapping_tooltip(hint.clone().into(), px(320.), window, cx)
                        }),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                anchors.borrow_mut().insert("hide-system".into(), bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::frontend) fn visibility_editor_button(&self, cx: &Context<Self>) -> AnyElement {
        let anchors = self.nav.anchors.clone();
        div()
            .relative()
            .child(
                self.btn(
                    "visibility-edit",
                    label("processes.visibility.edit"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_dialog("visibility", json!({}), window, cx)
                })),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        anchors
                            .borrow_mut()
                            .insert("visibility-edit".into(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    pub(in crate::frontend) fn visibility_forms(
        &mut self,
        rules: &Rules,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (key, names) in [
            ("visibilityKeep", &rules.keep),
            ("visibilityHide", &rules.hide),
        ] {
            let value = names.iter().cloned().collect::<Vec<_>>().join(", ");
            if let Some(input) = self.overlay.forms.get(key).cloned() {
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            } else {
                self.form(key, &value, window, cx);
            }
        }
        if let Some(modal) = &mut self.overlay.modal {
            modal.error = None;
        }
    }

    pub(in crate::frontend) fn save_visibility(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read = |key| {
            self.overlay
                .forms
                .get(key)
                .map(|s| s.read(cx).value().to_string())
                .unwrap_or_default()
        };
        let (Ok(keep), Ok(hide)) = (
            normalize(&read("visibilityKeep")),
            normalize(&read("visibilityHide")),
        ) else {
            if let Some(modal) = &mut self.overlay.modal {
                modal.error = Some(label("processes.visibility.invalid"));
            }
            cx.notify();
            return;
        };
        self.prefs.set(RULES, Rules { keep, hide });
        self.rebuild_rows(false, cx);
        self.close_overlay(window, cx);
    }

    pub(in crate::frontend) fn visibility_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.nav.palette;
        let mut body = div()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(self.dialog_title(modal.title.clone()))
            .child(
                div()
                    .text_color(p.muted)
                    .child(label("processes.visibility.description")),
            );
        for (key, label_key, hint_key) in [
            (
                "visibilityKeep",
                "processes.visibility.keep",
                "processes.visibility.keepHint",
            ),
            (
                "visibilityHide",
                "processes.visibility.hide",
                "processes.visibility.hideHint",
            ),
        ] {
            if let Some(input) = self.overlay.forms.get(key) {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(label(label_key))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_1().min_w_0().child(self.text_field(
                                    input,
                                    widgets::input(input),
                                    Field::Boxed,
                                    label(label_key).into(),
                                    true,
                                    window,
                                    cx,
                                )))
                                .child(
                                    self.btn_small(
                                        SharedString::from(format!("{key}-pick-exe")),
                                        label("common.pickProgram"),
                                        Some("FolderIcon"),
                                        Tone::Plain,
                                    )
                                    .flex_shrink_0()
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.pick_exes_into_form(key, window, cx);
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .text_color(p.muted)
                                .text_size(theme::font(12.))
                                .child(label(hint_key)),
                        ),
                );
            }
        }
        body = body
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("processes.visibility.namesHint")),
            )
            .when_some(modal.error.clone(), |d, error| {
                d.child(div().text_color(p.danger).child(error))
            });
        dialog.child(self.dialog_body(modal.id).child(body)).footer(
            self.measure(modal.id, 1).child(
                self.dialog_footer()
                    .child(
                        self.btn(
                            "visibility-save",
                            label("common.marks.save"),
                            None,
                            Tone::Accent,
                        )
                        .track_focus(&self.primary_focus(modal.id, cx))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.save_visibility(window, cx)),
                        ),
                    )
                    .child(
                        self.btn(
                            "visibility-reset",
                            label("processes.visibility.reset"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.visibility_forms(&Rules::default(), window, cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        self.btn(
                            "visibility-cancel",
                            label("common.cancel"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                        ),
                    ),
            ),
        )
    }

    /// Opens native File Explorer (`.exe` multi-select) on a dedicated COM STA thread and
    /// appends the chosen executable basenames (case-insensitively deduplicated) to `form_key`.
    pub(in crate::frontend) fn pick_exes_into_form(
        &mut self,
        form_key: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use std::sync::atomic::{AtomicBool, Ordering};
        static PICK_EXE_ACTIVE: AtomicBool = AtomicBool::new(false);
        if PICK_EXE_ACTIVE.swap(true, Ordering::AcqRel) {
            return;
        }
        let title = label("common.pickProgramTitle");
        let filter_name = label("common.programFilter");
        let main = crate::shell::hwnd_of(window).0 as isize;
        let elevated = self.held.info.elevated;
        let (tx, rx) = smol::channel::bounded(1);
        let _ = std::thread::Builder::new()
            .name("alcor-pick-exe".into())
            .spawn(move || {
                let dialog = rfd::FileDialog::new()
                    .set_title(&title)
                    .add_filter(&filter_name, &["exe"]);
                let picked = crate::platform::file_picker::show_files(dialog, main, elevated);
                PICK_EXE_ACTIVE.store(false, Ordering::Release);
                let _ = tx.send_blocking(picked);
            });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(files)) = rx.recv().await else {
                return;
            };
            if files.is_empty() {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(input) = this.overlay.forms.get(form_key).cloned() {
                    let existing = input.read(cx).value().to_string();
                    let merged = alcor_core::game_detect::merge_exe_input(&existing, &files);
                    input.update(cx, |state, cx| state.set_value(merged, window, cx));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(in crate::frontend) fn game_rules_editor_button(&self, cx: &Context<Self>) -> AnyElement {
        self.btn(
            "game-rules-edit",
            label("settings.gameRules.editBtn"),
            None,
            Tone::Plain,
        )
        .on_click(cx.listener(|this, _, window, cx| {
            this.open_dialog("gameRules", json!({}), window, cx);
        }))
        .into_any_element()
    }

    pub(in crate::frontend) fn game_rules_forms(
        &mut self,
        rules: &alcor_core::game_detect::GameRules,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay.alcor_game_rules_mode = rules.mode;
        for (key, names) in [
            ("gameWhitelist", &rules.whitelist),
            ("gameBlacklist", &rules.blacklist),
        ] {
            let value = names.join(", ");
            if let Some(input) = self.overlay.forms.get(key).cloned() {
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            } else {
                self.form(key, &value, window, cx);
            }
        }
        if let Some(modal) = &mut self.overlay.modal {
            modal.error = None;
        }
    }

    pub(in crate::frontend) fn save_game_rules(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read = |key| {
            self.overlay
                .forms
                .get(key)
                .map(|s| s.read(cx).value().to_string())
                .unwrap_or_default()
        };
        let whitelist = alcor_core::game_detect::parse_exe_list_input(&read("gameWhitelist"));
        let blacklist = alcor_core::game_detect::parse_exe_list_input(&read("gameBlacklist"));
        let mode = self.overlay.alcor_game_rules_mode;
        self.send_alcor_update(
            move |a| {
                a.game_rules.mode = mode;
                a.game_rules.whitelist = whitelist;
                a.game_rules.blacklist = blacklist;
            },
            window,
            cx,
        );
        self.close_overlay(window, cx);
    }

    pub(in crate::frontend) fn game_rules_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        use alcor_core::game_detect::FpsDetectMode;
        let p = self.nav.palette;
        let mode = self.overlay.alcor_game_rules_mode;
        let mode_btn = |id: &'static str, lbl_key: &'static str, target: FpsDetectMode| {
            let active = mode == target;
            Button::new(SharedString::from(id))
                .h(px(28.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .border_color(if active { p.accent } else { p.stroke })
                .bg(if active { p.accent } else { p.control })
                .text_size(theme::font(12.5))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    hsla(0., 0., 1., 0.98)
                } else {
                    p.ink
                })
                .cursor_pointer()
                .child(label(lbl_key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.overlay.alcor_game_rules_mode = target;
                    cx.notify();
                }))
        };
        let mut body = div()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(self.dialog_title(modal.title.clone()))
            .child(
                div()
                    .text_color(p.muted)
                    .child(label("settings.gameRules.dialogDesc")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.stroke)
                    .bg(p.layer)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(theme::font(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.ink)
                                    .child(label("settings.gameRules.fpsModeTitle")),
                            )
                            .child(
                                div()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(label("settings.gameRules.fpsModeDesc")),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(mode_btn(
                                "game-mode-only",
                                "settings.gameRules.modeGamesOnly",
                                FpsDetectMode::GamesOnly,
                            ))
                            .child(mode_btn(
                                "game-mode-all3d",
                                "settings.gameRules.modeAll3d",
                                FpsDetectMode::All3d,
                            )),
                    ),
            );
        for (key, label_key, hint_key) in [
            (
                "gameWhitelist",
                "settings.gameRules.whitelistTitle",
                "settings.gameRules.whitelistHint",
            ),
            (
                "gameBlacklist",
                "settings.gameRules.blacklistTitle",
                "settings.gameRules.blacklistHint",
            ),
        ] {
            if let Some(input) = self.overlay.forms.get(key) {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(label(label_key))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_1().min_w_0().child(self.text_field(
                                    input,
                                    widgets::input(input),
                                    Field::Boxed,
                                    label("settings.gameRules.placeholder").into(),
                                    true,
                                    window,
                                    cx,
                                )))
                                .child(
                                    self.btn_small(
                                        SharedString::from(format!("{key}-pick-exe")),
                                        label("common.pickProgram"),
                                        Some("FolderIcon"),
                                        Tone::Plain,
                                    )
                                    .flex_shrink_0()
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.pick_exes_into_form(key, window, cx);
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .text_color(p.muted)
                                .text_size(theme::font(12.))
                                .child(label(hint_key)),
                        ),
                );
            }
        }
        body = body
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("processes.visibility.namesHint")),
            )
            .when_some(modal.error.clone(), |d, error| {
                d.child(div().text_color(p.danger).child(error))
            });
        dialog.child(self.dialog_body(modal.id).child(body)).footer(
            self.measure(modal.id, 1).child(
                self.dialog_footer()
                    .child(
                        self.btn(
                            "game-rules-save",
                            label("common.marks.save"),
                            None,
                            Tone::Accent,
                        )
                        .track_focus(&self.primary_focus(modal.id, cx))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.save_game_rules(window, cx)),
                        ),
                    )
                    .child(
                        self.btn(
                            "game-rules-reset",
                            label("processes.visibility.reset"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.game_rules_forms(
                                &alcor_core::game_detect::GameRules::default(),
                                window,
                                cx,
                            );
                            cx.notify();
                        })),
                    )
                    .child(
                        self.btn(
                            "game-rules-cancel",
                            label("common.cancel"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                        ),
                    ),
            ),
        )
    }
}
