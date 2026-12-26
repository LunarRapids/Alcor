//! Alcor MCP (AI Assistant Access) compact card inside Settings → Permissions & system.
//! Uses unified `state_pill` status indicator, zero overhead when off, and Alcor-native
//! configuration copy actions (`alcor --mcp`).
use super::super::section_rail::SectionCard;
use super::*;
use crate::frontend::layout::anchor_probe;
use crate::frontend::widgets::ButtonExt;

impl Desktop {
    fn ai_button(&self, id: &'static str, button: impl IntoElement) -> AnyElement {
        div()
            .relative()
            .child(button)
            .child(anchor_probe(id, self.nav.anchors.clone()))
            .into_any_element()
    }

    fn ai_copy_small(
        &self,
        id: &'static str,
        key: &str,
        what: &'static str,
        text: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ai_button(
            id,
            self.btn_small(id, label(key), Some("CopyIcon"), Tone::Plain)
                .inert(text.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.copy_text(text.clone(), label(what), cx);
                    cx.notify();
                })),
        )
    }

    /// Single compact MCP access card rendered inside `Settings → Permissions & system`.
    pub(super) fn ai_access_card(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let p = self.nav.palette;
        let on = self.held.settings.ai_access;
        let status = self.held.ai_access.get();
        let failure = status.and_then(|s| s.failure).filter(|_| on);
        let listening = status.is_some_and(|s| s.listening);

        let (state_key, tone) = if !self.held.ai_access.came() && on {
            ("settings.ai.state.checking", "busy")
        } else if !on {
            ("settings.ai.state.off", "off")
        } else if listening {
            ("settings.ai.state.on", "ok")
        } else if failure.is_some() {
            ("settings.ai.state.failed", "bad")
        } else {
            ("settings.ai.state.checking", "busy")
        };

        let switch = self.setting_toggle(
            "aiAccess",
            "settings.ai.title",
            on,
            |enabled| crate::app_command::AppCommand::SetAiAccess { enabled },
            window,
            cx,
        );

        let alcor = &self.held.settings.alcor;
        let allow_comp = alcor.mcp_allow_components;
        let allow_proc = alcor.mcp_allow_processes;

        let tier_row = |id: &'static str,
                        title_key: &'static str,
                        desc_key: &'static str,
                        checked: bool,
                        apply: fn(&mut crate::settings::AlcorSettings, bool),
                        cx: &mut Context<Self>| {
            let p = self.nav.palette;
            div()
                .id(id)
                .flex()
                .items_start()
                .gap(px(8.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(if checked {
                    p.accent.opacity(0.4)
                } else {
                    p.stroke
                })
                .bg(if checked {
                    p.accent.opacity(0.06)
                } else {
                    p.layer
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.send_alcor_update(move |a| apply(a, !checked), window, cx);
                }))
                .child(
                    div()
                        .mt(px(2.))
                        .size(px(14.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(if checked {
                            p.accent
                        } else {
                            p.stroke_strong
                        })
                        .bg(if checked {
                            p.accent
                        } else {
                            p.control_face
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |d| d.child(icon("CheckIcon", p.on_accent).size(px(10.)))),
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
                                .text_color(p.ink)
                                .child(label(title_key)),
                        )
                        .child(
                            div()
                                .text_size(theme::font(11.5))
                                .text_color(p.muted)
                                .child(label(desc_key)),
                        ),
                )
        };

        let body = if on {
            let valid = status.filter(|s| !s.program.is_empty());
            let command = valid.map(|s| s.command_line()).unwrap_or_default();
            let config = valid.map(|s| s.client_config()).unwrap_or_default();
            let prompt = valid
                .map(|s| {
                    tr!(
                        "settings.ai.prompt.text",
                        program = s.program.clone(),
                        args = s.args.join(" ")
                    )
                })
                .unwrap_or_default();

            let last_line = match status.and_then(|s| s.last.as_ref()) {
                Some(last) => tr!(
                    "settings.ai.status.last",
                    client = last
                        .client
                        .clone()
                        .unwrap_or_else(|| label("settings.ai.status.unknownClient")),
                    time = short_time(last.at)
                ),
                None => label("settings.ai.status.waiting"),
            };

            let copy_prompt = self.ai_copy_small(
                "ai-copy-prompt",
                "settings.ai.prompt.copy",
                "settings.ai.prompt.what",
                prompt,
                cx,
            );
            let copy_config = self.ai_copy_small(
                "ai-copy-config",
                "settings.ai.client.copyConfig",
                "settings.ai.client.config",
                config,
                cx,
            );
            let copy_command = self.ai_copy_small(
                "ai-copy-command",
                "settings.ai.client.copyCommand",
                "settings.ai.client.command",
                command.clone(),
                cx,
            );

            let cb_comp = tier_row(
                "ai-tier-components",
                "settings.ai.tier.components.title",
                "settings.ai.tier.components.desc",
                allow_comp,
                |a, v| a.mcp_allow_components = v,
                cx,
            );
            let cb_proc = tier_row(
                "ai-tier-processes",
                "settings.ai.tier.processes.title",
                "settings.ai.tier.processes.desc",
                allow_proc,
                |a, v| a.mcp_allow_processes = v,
                cx,
            );

            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(last_line),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(cb_comp)
                            .child(cb_proc),
                    )
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(7.))
                            .border_1()
                            .border_color(p.stroke)
                            .rounded(px(6.))
                            .bg(p.layer_strong)
                            .text_size(theme::font(12.))
                            .font_family(theme::mono_font())
                            .text_color(p.ink)
                            .child(if command.is_empty() {
                                label("format.missing")
                            } else {
                                command
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(copy_prompt)
                            .child(copy_config)
                            .child(copy_command),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let title = label("settings.ai.title");
        let desc = label("settings.ai.desc");
        let state_text = label(state_key);

        SectionCard::new(
            self.setting_card(
                "aiAccess",
                self.glyph("BotIcon"),
                title.clone(),
                Some(desc.clone().into_any_element()),
                failure.map(|code| tr!("settings.ai.status.failed", code = code.to_string())),
                vec![self.state_pill(state_text.clone(), tone), switch],
                body,
            ),
            [title, desc, state_text, "MCP".to_owned(), "AI".to_owned()],
        )
    }
}
