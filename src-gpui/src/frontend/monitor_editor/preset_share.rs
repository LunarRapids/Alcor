//! Single-preset JSON export & import modal inside Desktop / Taskbar Monitor Editors.
use super::*;
use crate::app_command::RequestMeta;
use alcor_app::preset_share::{self, PresetSummary, PresetTarget, SharedPreset};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};

/// Active state of the in-editor Import Preset modal (with custom name editing).
pub(super) struct PresetImportModal {
    pub monitor: Monitor,
    pub raw_json: String,
    pub parsed: SharedPreset,
    pub summary: PresetSummary,
    pub name_input: Entity<InputState>,
    pub apply_now: bool,
    pub error: Option<String>,
}

impl Desktop {
    /// Exports the active single Desktop or Taskbar Monitor preset to a JSON file.
    pub(super) fn export_monitor_preset(
        &mut self,
        monitor: Monitor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if monitor == Monitor::Desktop
            && self
                .monitors
                .desk_designer
                .as_ref()
                .is_some_and(|ds| ds.is_dirty())
        {
            self.commit_desk_designer_ex(true, window, cx);
        }
        let default_name = match monitor {
            Monitor::Desktop => label("components.alcor.presets.defaultName"),
            Monitor::Taskbar => label("components.taskbar.title"),
        };
        self.request(
            AppCommand::AlcorExportMonitorPreset {
                desktop: monitor == Monitor::Desktop,
                default_name,
            },
            None,
            RequestMeta::default(),
            window,
            cx,
        );
    }

    /// Opens the native JSON file picker to import a single preset into `monitor`.
    pub(super) fn pick_monitor_preset_to_import(
        &mut self,
        monitor: Monitor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.preset_pick_target = Some(monitor);
        self.request(
            AppCommand::AlcorPickMonitorPresetFile,
            None,
            RequestMeta::default(),
            window,
            cx,
        );
    }

    /// Validates the picked JSON file and opens the custom-name confirmation modal.
    pub(in crate::frontend) fn handle_picked_preset_file(
        &mut self,
        monitor: Monitor,
        raw: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // If the user closed the editor window while the native file dialog was
        // open, do not bind a ghost modal/InputState onto the fallback main window.
        let Some(ed_win) = self.editor.window_for(monitor) else {
            return;
        };
        let ed_any: gpui_kit::gpui::AnyWindowHandle = ed_win.into();
        if window.window_handle() != ed_any {
            return;
        }
        let parsed = match preset_share::parse_preset_json(&raw) {
            Ok(p) => p,
            Err(_) => {
                crate::shell::alcor_runtime::show_status_toast(
                    &self.host,
                    crate::shell::alcor_popups::StatusTone::Warn,
                    &label("components.editor.presetShare.modalTitle"),
                    &label("components.editor.presetShare.errInvalid"),
                );
                return;
            }
        };
        let expected = match monitor {
            Monitor::Desktop => PresetTarget::Desktop,
            Monitor::Taskbar => PresetTarget::Taskbar,
        };
        if parsed.target() != expected {
            let msg_key = match monitor {
                Monitor::Desktop => "components.editor.presetShare.errWrongMonitorDesktop",
                Monitor::Taskbar => "components.editor.presetShare.errWrongMonitorTaskbar",
            };
            crate::shell::alcor_runtime::show_status_toast(
                &self.host,
                crate::shell::alcor_popups::StatusTone::Warn,
                &label("components.editor.presetShare.modalTitle"),
                &label(msg_key),
            );
            return;
        }
        let default_name = match monitor {
            Monitor::Desktop => label("components.alcor.presets.defaultName"),
            Monitor::Taskbar => label("components.taskbar.title"),
        };
        let initial_name =
            preset_share::suggest_import_name(&self.held.settings.settings, &parsed, &default_name);
        let summary = parsed.summary();
        let placeholder = label("components.editor.presetShare.namePlaceholder");
        let input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder(placeholder);
            st.set_value(initial_name, window, cx);
            st
        });
        cx.subscribe_in(
            &input,
            window,
            move |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.commit_preset_import(window, cx);
                } else if matches!(ev, InputEvent::Change)
                    && let Some(modal) = this.editor.preset_import.as_mut()
                {
                    modal.error = None;
                    this.notify_editor(cx);
                }
            },
        )
        .detach();
        input.update(cx, |st, cx| st.focus(window, cx));
        self.editor.preset_import = Some(PresetImportModal {
            monitor,
            raw_json: raw,
            parsed,
            summary,
            name_input: input,
            apply_now: true,
            error: None,
        });
        self.notify_editor(cx);
    }

    pub(super) fn dismiss_preset_import_modal(&mut self, cx: &mut Context<Self>) -> bool {
        if self.editor.preset_import.take().is_some() {
            self.notify_editor(cx);
            true
        } else {
            false
        }
    }

    /// Validates the user's custom preset name and persists the imported preset.
    pub(super) fn commit_preset_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((monitor, raw_json, parsed, custom_name, apply_now)) =
            self.editor.preset_import.as_ref().map(|m| {
                (
                    m.monitor,
                    m.raw_json.clone(),
                    m.parsed.clone(),
                    m.name_input.read(cx).value().trim().to_string(),
                    m.apply_now,
                )
            })
        else {
            return;
        };
        let default_name = match monitor {
            Monitor::Desktop => label("components.alcor.presets.defaultName"),
            Monitor::Taskbar => label("components.taskbar.title"),
        };
        // Validate against a scratch copy so empty/duplicate/limit errors display inline.
        let mut check = self.held.settings.settings.clone();
        if let Err(code) = preset_share::apply_imported_preset(
            &mut check,
            &parsed,
            &custom_name,
            apply_now,
            &default_name,
        ) {
            let err_key = match code {
                "empty" => "components.editor.presetShare.errEmpty",
                "duplicate" => "components.editor.presetShare.errDuplicate",
                "limit" => "components.editor.presetShare.errLimit",
                _ => "components.editor.presetShare.errInvalid",
            };
            if let Some(modal) = self.editor.preset_import.as_mut() {
                modal.error = Some(label(err_key));
            }
            self.notify_editor(cx);
            return;
        }
        self.editor.preset_import = None;
        self.editor.preset_pick_target = Some(monitor);
        self.request(
            AppCommand::AlcorApplyImportedPreset {
                json: raw_json,
                custom_name,
                apply_now,
                default_name,
            },
            Some(Answer::Settings),
            RequestMeta::default(),
            window,
            cx,
        );
        self.notify_editor(cx);
    }

    /// Re-syncs the embedded Desktop Designer and editor baseline after an import completes.
    pub(in crate::frontend) fn preset_import_succeeded(&mut self, cx: &mut Context<Self>) {
        if let Some(monitor) = self.editor.preset_pick_target.take() {
            if monitor == Monitor::Desktop {
                let is_dirty = self
                    .monitors
                    .desk_designer
                    .as_ref()
                    .is_some_and(|ds| ds.is_dirty());
                if !is_dirty {
                    self.monitors.desk_designer = None;
                    self.ensure_desk_designer_open(cx);
                }
            }
            self.mark_editor_saved(monitor);
            self.sync_monitors(None, cx);
            self.notify_editor(cx);
        }
    }

    /// Renders the Import Preset modal overlay (with editable custom name) inside `monitor`'s editor.
    pub(super) fn preset_import_modal(
        &self,
        monitor: Monitor,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let modal = self
            .editor
            .preset_import
            .as_ref()
            .filter(|m| m.monitor == monitor)?;
        let p = self.nav.palette;
        let scrim = hsla(0., 0., 0., if p.dark { 0.56 } else { 0.42 });
        let shadow = BoxShadow {
            color: hsla(0., 0., 0., if p.dark { 0.55 } else { 0.18 }),
            offset: point(px(0.), px(12.)),
            blur_radius: px(28.),
            spread_radius: px(-4.),
            inset: false,
        };
        let kind_label = label(&format!(
            "components.editor.presetShare.kind.{}",
            modal.summary.kind_key
        ));
        let summary_text = tr!(
            "components.editor.presetShare.summary",
            kind = kind_label,
            count = modal.summary.item_count
        );
        let apply_now = modal.apply_now;
        Some(
            div()
                .id("editor-preset-import-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(scrim)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .w(px(420.))
                        .max_w(relative(0.92))
                        .p(px(20.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(p.stroke_strong)
                        .bg(widgets::solid(p.background))
                        .shadow(vec![shadow])
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_size(theme::font(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.ink)
                                        .child(label("components.editor.presetShare.modalTitle")),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(12.5))
                                        .text_color(p.muted)
                                        .child(summary_text),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(theme::font(12.5))
                                        .font_weight(theme::LABEL_WEIGHT)
                                        .text_color(p.ink)
                                        .child(label("components.editor.presetShare.nameLabel")),
                                )
                                .child(Input::new(&modal.name_input))
                                .when_some(modal.error.clone(), |col, err| {
                                    col.child(
                                        div()
                                            .text_size(theme::font(12.))
                                            .text_color(p.danger)
                                            .child(err),
                                    )
                                }),
                        )
                        .child(
                            Checkbox::new("preset-import-apply-now")
                                .checked(apply_now)
                                .label(label("components.editor.presetShare.applyNow"))
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(m) = this.editor.preset_import.as_mut() {
                                        m.apply_now = *checked;
                                        this.notify_editor(cx);
                                    }
                                })),
                        )
                        .child(
                            div()
                                .pt(px(4.))
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    self.btn_small(
                                        "preset-import-cancel",
                                        label("components.editor.presetShare.cancel"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.dismiss_preset_import_modal(cx);
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        "preset-import-confirm",
                                        label("components.editor.presetShare.confirm"),
                                        None,
                                        Tone::Accent,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.commit_preset_import(window, cx);
                                        },
                                    )),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
