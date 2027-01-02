//! Alcor MCP (AI Client Access) card inside Settings → Permissions & system.
//! Aligned copy and privacy scope, expandable even when disabled (grayed out),
//! and no redundant on/off status pill next to the master toggle.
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
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ai_button(
            id,
            self.btn_small(id, label(key), Some("CopyIcon"), Tone::Plain)
                .inert(disabled || text.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !disabled {
                        this.copy_text(text.clone(), label(what), cx);
                        cx.notify();
                    }
                })),
        )
    }

    /// MCP access card rendered inside `Settings → Permissions & system`.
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

        let title = label("settings.ai.title");
        let desc = label("settings.ai.desc");
        let scope = label("settings.ai.scope");
        let terms = vec![
            title.clone(),
            desc.clone(),
            scope.clone(),
            label("settings.ai.status.title"),
            label("settings.ai.prompt.title"),
            label("settings.ai.client.title"),
            label("settings.ai.tier.components.title"),
            label("settings.ai.tier.processes.title"),
            "MCP".to_owned(),
            "AI".to_owned(),
        ];
        let found = self.section_search_finds("settings", &terms, cx);
        let open = self.overlay.ai_access_expanded || found;

        let switch = self.toggle(
            "aiAccess",
            title.clone(),
            on,
            false,
            |this, enabled, window, cx| {
                if enabled {
                    this.overlay.ai_access_expanded = true;
                }
                this.request(
                    crate::app_command::AppCommand::SetAiAccess { enabled },
                    Some(Answer::Settings),
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            },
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
                .px(px(10.))
                .py(px(7.))
                .rounded(px(6.))
                .border_1()
                .border_color(if checked && on {
                    p.accent.opacity(0.4)
                } else {
                    p.stroke
                })
                .bg(if checked && on {
                    p.accent.opacity(0.06)
                } else {
                    p.layer
                })
                .when(on, |d| {
                    d.cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.send_alcor_update(move |a| apply(a, !checked), window, cx);
                        }))
                })
                .child(
                    div()
                        .mt(px(2.))
                        .size(px(14.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(if checked { p.accent } else { p.stroke_strong })
                        .bg(if checked { p.accent } else { p.control_face })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |d| {
                            d.child(icon("CheckIcon", p.on_accent).size(px(10.)))
                        }),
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

        let folded_body = super::super::section_rail::folding_with(
            "aiAccess-fold".into(),
            open,
            0,
            0.,
            |_window, cx| {
                let valid = status.filter(|s| !s.program.is_empty());
                let fallback_exe = std::env::current_exe()
                    .ok()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "alcor.exe".into());
                let command = valid
                    .map(|s| s.command_line())
                    .unwrap_or_else(|| format!("{fallback_exe} --mcp"));
                let config = valid.map(|s| s.client_config()).unwrap_or_default();
                let prompt = valid
                    .map(|s| {
                        tr!(
                            "settings.ai.prompt.text",
                            program = s.program.clone(),
                            args = s.args.join(" ")
                        )
                    })
                    .unwrap_or_else(|| {
                        tr!(
                            "settings.ai.prompt.text",
                            program = fallback_exe,
                            args = "--mcp"
                        )
                    });

                let status_line = if !on {
                    label("settings.ai.status.off")
                } else if let Some(code) = failure {
                    tr!("settings.ai.status.failed", code = code.to_string())
                } else if let Some(last) = status.and_then(|s| s.last.as_ref()) {
                    tr!(
                        "settings.ai.status.last",
                        client = last
                            .client
                            .clone()
                            .unwrap_or_else(|| label("settings.ai.status.unknownClient")),
                        time = short_time(last.at)
                    )
                } else {
                    label("settings.ai.status.waiting")
                };

                let copy_prompt = self.ai_copy_small(
                    "ai-copy-prompt",
                    "settings.ai.prompt.copy",
                    "settings.ai.prompt.what",
                    prompt.clone(),
                    !on,
                    cx,
                );
                let copy_config = self.ai_copy_small(
                    "ai-copy-config",
                    "settings.ai.client.copyConfig",
                    "settings.ai.client.config",
                    config,
                    !on,
                    cx,
                );
                let copy_command = self.ai_copy_small(
                    "ai-copy-command",
                    "settings.ai.client.copyCommand",
                    "settings.ai.client.command",
                    command.clone(),
                    !on,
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

                div()
                    .pt(px(10.))
                    .pl(px(BODY_INDENT))
                    .when(!on, |d| d.opacity(0.48))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    // 1. Access status row
                    .child(
                        div()
                            .pt(px(4.))
                            .pb(px(6.))
                            .border_t_1()
                            .border_color(p.stroke)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(theme::font(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.ink)
                                            .child(label("settings.ai.status.title")),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::font(12.))
                                            .text_color(p.muted)
                                            .child(status_line),
                                    ),
                            ),
                    )
                    // 2. Optional write-permission checkboxes
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(cb_comp)
                            .child(cb_proc),
                    )
                    // 3. Let the AI client set it up (prompt text box + Copy button)
                    .child(
                        div()
                            .pt(px(8.))
                            .border_t_1()
                            .border_color(p.stroke)
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(200.))
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.ink)
                                                    .child(label("settings.ai.prompt.title")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.))
                                                    .text_color(p.muted)
                                                    .child(label("settings.ai.prompt.desc")),
                                            ),
                                    )
                                    .child(copy_prompt),
                            )
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .border_1()
                                    .border_color(p.stroke)
                                    .rounded(px(6.))
                                    .bg(p.layer_strong)
                                    .text_size(theme::font(12.))
                                    .line_height(px(18.))
                                    .text_color(p.ink)
                                    .child(prompt),
                            ),
                    )
                    // 4. Client setup (command line + Copy config / Copy command)
                    .child(
                        div()
                            .pt(px(8.))
                            .border_t_1()
                            .border_color(p.stroke)
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(200.))
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.ink)
                                                    .child(label("settings.ai.client.title")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.))
                                                    .text_color(p.muted)
                                                    .child(label("settings.ai.client.desc")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(copy_config)
                                            .child(copy_command),
                                    ),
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
                                    .child(command),
                            ),
                    )
                    .into_any_element()
            },
            window,
            cx,
        );

        let mut controls = Vec::new();
        // Only surface a status pill on actual failure (never repeat the on/off switch state).
        if on && failure.is_some() && !listening {
            controls.push(self.state_pill(label("settings.ai.state.failed"), "bad"));
        }
        controls.push(switch);
        if !found {
            let toggle_id = SharedString::from("aiAccess-collapse-toggle");
            controls.push(
                self.btn_small(
                    toggle_id.clone(),
                    label(if open {
                        "common.collapse"
                    } else {
                        "common.expand"
                    }),
                    None,
                    Tone::Ghost,
                )
                .aria_expanded(open)
                .child(self.moving_icon(
                    &toggle_id,
                    if open { "ChevronUp" } else { "ChevronDown" },
                    Some(p.ink),
                    Some(px(12.)),
                ))
                .child(self.icon_probe(&toggle_id))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.overlay.ai_access_expanded = !this.overlay.ai_access_expanded;
                    cx.notify();
                }))
                .into_any_element(),
            );
        }

        let desc_block = div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(div().text_color(p.muted).child(desc))
            .child(
                div()
                    .text_size(theme::font(11.5))
                    .text_color(p.muted.opacity(0.85))
                    .child(scope),
            )
            .into_any_element();

        SectionCard::new(
            self.setting_frame(
                "aiAccess",
                self.glyph("BotIcon"),
                title,
                Some(desc_block),
                failure.map(|code| tr!("settings.ai.status.failed", code = code.to_string())),
                controls,
                folded_body,
            ),
            terms,
        )
    }
}
