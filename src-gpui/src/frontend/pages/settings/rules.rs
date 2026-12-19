//! Rules: the priority and efficiency mode given to processes by name, and
//! how often each rule was applied, denied or failed.
use alcor_core::actions::Priority;
use alcor_core::rules::{
    CpuAffinityRule, CpuAffinityTopology, ProcessRule, RuleStats, host_affinity_topology,
};

use super::super::section_rail::SectionCard;
use super::*;
use crate::frontend::backend::settings_edit;
use crate::frontend::widgets::{ButtonExt, Field, Tone};

/// The priorities a rule can give, highest first, each with the text that
/// names it.
const RULE_PRIORITIES: [(Priority, &str); 6] = [
    (Priority::Realtime, "processes.priority.realtime"),
    (Priority::High, "processes.priority.high"),
    (Priority::AboveNormal, "processes.priority.aboveNormal"),
    (Priority::Normal, "processes.priority.normal"),
    (Priority::BelowNormal, "processes.priority.belowNormal"),
    (Priority::Idle, "processes.priority.idle"),
];

impl Desktop {
    // ---- Rules ------------------------------------------------------------------

    fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.overlay.inputs.get("ruleDraft").cloned() else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let in_flight = self.awaits(&Answer::Settings);
        if settings_edit::rule_shown_now(&self.held.settings.rules, &name, in_flight).is_some() {
            self.overlay.errors.insert(
                "ruleDraft".into(),
                tr!("settings.rules.exists", name = name),
            );
            cx.notify();
            return;
        }
        let id = format!(
            "native-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let rule = ProcessRule {
            id: id.clone(),
            name,
            enabled: true,
            priority: None,
            efficiency: Some(true),
            affinity: None,
            affinity_apply_running: false,
        };
        // Shown once saved; a rule the program has already is shown instead.
        self.nav.focus_rule = Some((id, Instant::now()));
        self.edit_settings(settings_edit::add_rule(rule), window, cx);
        input.update(cx, |state, cx| state.set_value("", window, cx));
        self.overlay.errors.remove("ruleDraft");
        cx.notify();
    }

    /// Saves the rules with `change` made to the rule `id`.
    fn update_rule(
        &mut self,
        id: &str,
        change: impl Fn(&mut ProcessRule) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_owned();
        let edit = settings_edit::rules(move |rules| {
            for rule in rules.iter_mut().filter(|rule| rule.id == id) {
                change(rule);
            }
        });
        self.edit_settings(edit, window, cx);
    }

    pub(super) fn rule_cards(
        &mut self,
        cards: &mut Vec<SectionCard>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = self.nav.palette;
        let input = self.inline_input(
            "ruleDraft",
            "",
            |this, window, cx| this.add_rule(window, cx),
            window,
            cx,
        );
        let draft = input.read(cx).value().trim().to_owned();
        let add = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().w(px(220.)).child(self.text_field(
                &input,
                widgets::input(&input),
                Field::Boxed,
                label("settings.rules.placeholder").into(),
                true,
                window,
                cx,
            )))
            .child(
                self.btn("rule-add", label("settings.rules.add"), None, Tone::Plain)
                    .inert(draft.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.add_rule(window, cx))),
            )
            .into_any_element();
        cards.push(SectionCard::new(
            self.setting(
                "rules",
                self.glyph("BoltIcon"),
                label("settings.rules.title"),
                Some(label("settings.rules.desc").into_any_element()),
                self.overlay.errors.get("ruleDraft").cloned(),
                vec![add],
            ),
            [
                label("settings.rules.title"),
                label("settings.rules.desc"),
                label("settings.rules.placeholder"),
            ],
        ));
        let stats = self.held.rule_stats.get();
        let topo: CpuAffinityTopology = self
            .snapshot
            .as_ref()
            .map(|s| CpuAffinityTopology::from_cpu_info(&s.hardware.cpu))
            .filter(|t| t.logical_count > 0)
            .unwrap_or_else(host_affinity_topology);
        // Build dynamic CPU affinity choices tailored to this CPU's actual topology (including LP-E).
        let mut affinity_choices: Vec<(Option<CpuAffinityRule>, String)> =
            vec![(None, label("settings.rules.affinity.keep"))];
        if topo.is_hybrid() {
            if topo.p_mask != 0 {
                affinity_choices.push((
                    Some(CpuAffinityRule::Performance),
                    label("settings.rules.affinity.pCore"),
                ));
            }
            if topo.e_mask != 0 {
                affinity_choices.push((
                    Some(CpuAffinityRule::Efficiency),
                    label("settings.rules.affinity.eCore"),
                ));
            }
            if topo.has_lpe() {
                affinity_choices.push((
                    Some(CpuAffinityRule::LowPower),
                    label("settings.rules.affinity.lpeCore"),
                ));
                if topo.p_mask != 0 && topo.e_mask != 0 {
                    affinity_choices.push((
                        Some(CpuAffinityRule::NoLowPower),
                        label("settings.rules.affinity.noLpe"),
                    ));
                }
                if topo.e_mask != 0 {
                    affinity_choices.push((
                        Some(CpuAffinityRule::NoPerformance),
                        label("settings.rules.affinity.noP"),
                    ));
                }
            }
        }
        if topo.logical_count > 1 {
            affinity_choices.push((
                Some(CpuAffinityRule::Custom {
                    mask: topo.all_mask,
                }),
                label("settings.rules.affinity.custom"),
            ));
        }

        for rule in &self.held.settings.rules {
            let id = rule.id.clone();
            let name = rule.name.as_str();
            let enabled = rule.enabled;
            let process = self.snapshot.as_ref().and_then(|s| {
                s.processes
                    .iter()
                    .find(|q| model::same_executable_name(&q.name, name))
            });
            let summary =
                if rule.priority.is_none() && rule.efficiency.is_none() && rule.affinity.is_none() {
                    label("settings.rules.summary.noAction")
                } else if !enabled {
                    label("settings.rules.summary.disabled")
                } else {
                let RuleStats {
                    applied,
                    denied,
                    failed,
                } = stats
                    .and_then(|stats| stats.get(&rule.id))
                    .copied()
                    .unwrap_or_default();
                if applied == 0 && denied == 0 && failed == 0 {
                    label("settings.rules.summary.notSeen")
                } else {
                    let mut parts = vec![];
                    if applied > 0 {
                        parts.push(tr!("settings.rules.summary.applied", count = applied));
                    }
                    if denied > 0 {
                        parts.push(tr!("settings.rules.summary.denied", count = denied));
                    }
                    if failed > 0 {
                        parts.push(tr!("settings.rules.summary.failed", count = failed));
                    }
                    tr!(
                        "settings.rules.summary.sentence",
                        parts = parts.join(&label("settings.rules.summary.separator"))
                    )
                }
            };
            // Keeping the priority comes first, then the priorities.
            let priority = {
                let id = id.clone();
                let options = std::iter::once(label("settings.rules.priority.keep"))
                    .chain(RULE_PRIORITIES.iter().map(|(_, key)| {
                        tr!("settings.rules.priority.option", priority = label(key))
                    }))
                    .collect();
                let current = match rule.priority {
                    None => Some(0),
                    Some(priority) => RULE_PRIORITIES
                        .iter()
                        .position(|(known, _)| *known == priority)
                        .map(|index| index + 1),
                };
                self.select(
                    format!("rule-priority-{id}"),
                    tr!("settings.rules.priority.label", name = name),
                    options,
                    current,
                    false,
                    move |this, index, window, cx| {
                        let priority = index.checked_sub(1).map(|index| RULE_PRIORITIES[index].0);
                        this.update_rule(&id, move |rule| rule.priority = priority, window, cx);
                    },
                    cx,
                )
            };
            let efficiency = {
                let id = id.clone();
                let current = match rule.efficiency {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                self.select(
                    format!("rule-efficiency-{id}"),
                    tr!("settings.rules.efficiency.label", name = name),
                    vec![
                        label("settings.rules.efficiency.keep"),
                        label("settings.rules.efficiency.on"),
                        label("settings.rules.efficiency.off"),
                    ],
                    Some(current),
                    false,
                    move |this, index, window, cx| {
                        let efficiency = match index {
                            1 => Some(true),
                            2 => Some(false),
                            _ => None,
                        };
                        this.update_rule(&id, move |rule| rule.efficiency = efficiency, window, cx);
                    },
                    cx,
                )
            };
            let affinity = {
                let id = id.clone();
                let choices = affinity_choices.clone();
                let labels: Vec<String> = choices.iter().map(|(_, l)| l.clone()).collect();
                let current = match rule.affinity {
                    None => Some(0),
                    Some(CpuAffinityRule::Custom { .. }) => choices
                        .iter()
                        .position(|(opt, _)| matches!(opt, Some(CpuAffinityRule::Custom { .. }))),
                    Some(mode) => choices.iter().position(|(opt, _)| *opt == Some(mode)),
                };
                let default_custom_mask = topo.all_mask.max(1);
                self.select(
                    format!("rule-affinity-{id}"),
                    tr!("settings.rules.affinity.label", name = name),
                    labels,
                    current,
                    false,
                    move |this, index, window, cx| {
                        let next = choices.get(index).and_then(|(opt, _)| *opt);
                        this.update_rule(
                            &id,
                            move |rule| {
                                rule.affinity = match next {
                                    Some(CpuAffinityRule::Custom { .. }) => match rule.affinity {
                                        Some(CpuAffinityRule::Custom { mask }) if mask != 0 => {
                                            Some(CpuAffinityRule::Custom { mask })
                                        }
                                        _ => Some(CpuAffinityRule::Custom {
                                            mask: default_custom_mask,
                                        }),
                                    },
                                    other => other,
                                };
                                if rule.affinity.is_none() {
                                    rule.affinity_apply_running = false;
                                }
                            },
                            window,
                            cx,
                        );
                    },
                    cx,
                )
            };
            let affinity_body: Option<AnyElement> = rule.affinity.map(|aff| {
                let resolved_mask = topo.resolve(aff).unwrap_or(0);
                let core_count = resolved_mask.count_ones();
                let apply_now = rule.affinity_apply_running;
                let id_running = id.clone();
                let apply_running_btn = Button::new(SharedString::from(format!(
                    "rule-aff-running-{id}"
                )))
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(6.))
                .py(px(3.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.update_rule(
                        &id_running,
                        move |r| r.affinity_apply_running = !apply_now,
                        window,
                        cx,
                    );
                }))
                .child(self.check_box(apply_now, false))
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.ink)
                        .child(label("settings.rules.affinity.applyRunning")),
                );

                let count_badge = div()
                    .text_size(theme::font(11.5))
                    .text_color(if core_count <= 2 { p.heat } else { p.muted })
                    .child(if core_count == 0 {
                        label("settings.rules.affinity.noMatchingCores")
                    } else if core_count <= 2 {
                        tr!("settings.rules.affinity.fewCoresWarn", count = core_count)
                    } else {
                        tr!("settings.rules.affinity.coreCount", count = core_count)
                    });

                let custom_grid: Option<AnyElement> =
                    if let CpuAffinityRule::Custom { mask } = aff {
                        let threads = self
                            .snapshot
                            .as_ref()
                            .map(|s| s.hardware.cpu.threads.as_slice())
                            .unwrap_or(&[]);
                        let count = topo.logical_count.min(64);
                        let pills: Vec<AnyElement> = (0..count)
                            .map(|cpu_idx| {
                                let bit = 1u64 << cpu_idx;
                                let on = (mask & bit) != 0;
                                let is_last_on = on && (mask & !bit) == 0;
                                let kind_tag = threads
                                    .iter()
                                    .find(|t| t.group == 0 && u32::from(t.processor) == cpu_idx)
                                    .map(|t| {
                                        if !topo.is_hybrid() {
                                            ""
                                        } else if t.low_power {
                                            " L"
                                        } else if t.efficient {
                                            " E"
                                        } else {
                                            " P"
                                        }
                                    })
                                    .unwrap_or("");
                                let id_bit = id.clone();
                                Button::new(SharedString::from(format!(
                                    "rule-aff-bit-{id}-{cpu_idx}"
                                )))
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(if on { p.accent } else { p.stroke })
                                .bg(if on { p.accent.opacity(0.14) } else { p.layer })
                                .text_size(theme::font(11.))
                                .text_color(if on { p.ink } else { p.muted })
                                .when(is_last_on, |b| b.cursor_default())
                                .when(!is_last_on, |b| {
                                    b.cursor_pointer().on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.update_rule(
                                                &id_bit,
                                                move |r| {
                                                    if let Some(CpuAffinityRule::Custom {
                                                        mask: cur,
                                                    }) = r.affinity
                                                    {
                                                        let next_mask = cur ^ bit;
                                                        if next_mask != 0 {
                                                            r.affinity =
                                                                Some(CpuAffinityRule::Custom {
                                                                    mask: next_mask,
                                                                });
                                                        }
                                                    }
                                                },
                                                window,
                                                cx,
                                            );
                                        },
                                    ))
                                })
                                .child(format!("{cpu_idx}{kind_tag}"))
                                .into_any_element()
                            })
                            .collect();
                        Some(
                            div()
                                .pt(px(6.))
                                .flex()
                                .flex_wrap()
                                .gap(px(4.))
                                .children(pills)
                                .into_any_element(),
                        )
                    } else {
                        None
                    };

                div()
                    .w_full()
                    .pt(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(apply_running_btn)
                            .child(count_badge),
                    )
                    .children(custom_grid)
                    .into_any_element()
            });
            let toggle = {
                let id = id.clone();
                self.toggle(
                    format!("rule-toggle-{id}"),
                    tr!("settings.rules.toggle", name = name),
                    enabled,
                    false,
                    move |this, on, window, cx| {
                        this.update_rule(&id, move |rule| rule.enabled = on, window, cx)
                    },
                    window,
                    cx,
                )
            };
            let delete = {
                let id = id.clone();
                self.btn_small(
                    format!("rule-delete-{id}"),
                    "",
                    Some("DismissIcon"),
                    Tone::Ghost,
                )
                .accessibility_label(tr!("settings.rules.deleteLabel", name = name))
                .tooltip(|window, cx| widgets::tooltip(label("settings.rules.delete"), window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let id = id.clone();
                    let edit =
                        settings_edit::rules(move |rules| rules.retain(|rule| rule.id != id));
                    this.edit_settings(edit, window, cx);
                }))
                .into_any_element()
            };
            let focused = self
                .nav
                .focus_rule
                .as_ref()
                .is_some_and(|(rule, _)| *rule == id);
            let card = self.setting_card(
                &format!("rule-{id}"),
                self.process_icon(process, 20., cx),
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(name.to_owned()),
                Some(summary.clone().into_any_element()),
                None,
                vec![priority, efficiency, affinity, toggle, delete],
                affinity_body,
            );
            let element = if focused {
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.accent)
                    .child(card)
                    .into_any_element()
            } else {
                card
            };
            cards.push(SectionCard::new(element, [name.to_owned(), summary]));
        }
    }
}
