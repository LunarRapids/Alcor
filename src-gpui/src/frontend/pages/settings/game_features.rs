//! Unified "Game Features" 3-state master card inside Settings → General & appearance.
//!
//! Three states:
//! - `Off` (`关闭`): disables all game-specific sampling/automation and hides all scattered UI entries.
//! - `HereOnly` (`仅此处显示`): keeps game features active at runtime while hiding all scattered UI
//!   entries (including process right-click "Game recognition rules") so everything is managed here.
//! - `All` (`全部显示`): keeps game features active and shows entries across all pages & menus.
//!
//! Even when `Off`, the user can still expand the card to inspect all options (shown grayed out).

use super::super::section_rail::SectionCard;
use super::*;
use crate::frontend::widgets::{ButtonExt, Tone};
use crate::settings::FpsIdleMode;

#[derive(Clone, Copy, PartialEq, Eq)]
enum GameFeaturesMode {
    Off,
    HereOnly,
    All,
}

impl Desktop {
    pub(super) fn game_features_card(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let p = self.nav.palette;
        let alcor = self.held.settings.alcor.clone();
        let mode = if !alcor.game_features_enabled {
            GameFeaturesMode::Off
        } else if alcor.game_features_hide_elsewhere {
            GameFeaturesMode::HereOnly
        } else {
            GameFeaturesMode::All
        };
        let active = mode != GameFeaturesMode::Off;
        let shown_elsewhere = mode == GameFeaturesMode::All;

        let title = label("settings.gameFeatures.title");
        let desc = label(match mode {
            GameFeaturesMode::Off => "settings.gameFeatures.descOff",
            GameFeaturesMode::HereOnly => "settings.gameFeatures.descHere",
            GameFeaturesMode::All => "settings.gameFeatures.descAll",
        });
        let terms = vec![
            title.clone(),
            label("settings.gameFeatures.desc"),
            desc.clone(),
            label("settings.gameFeatures.modeOff"),
            label("settings.gameFeatures.modeHere"),
            label("settings.gameFeatures.modeAll"),
            label("settings.gameRules.title"),
            label("components.alcor.presets.autoOpenTitle"),
            label("components.alcor.presets.autoSwitchTitle"),
            label("components.alcor.desk.fpsIdleTitle"),
            label("components.alcor.rtss.title"),
            label("components.alcor.replay.autoGameTitle"),
            label("settings.power.gamePlanTitle"),
            label("settings.power.fpsSleepTitle"),
            label("system.stutter.gameSubTitle"),
            "FPS".to_owned(),
            "RTSS".to_owned(),
        ];

        let found = self.section_search_finds("settings", &terms, cx);
        let open = self.overlay.game_features_expanded || found;

        let seg_items = [
            (
                GameFeaturesMode::Off,
                label("settings.gameFeatures.modeOff"),
            ),
            (
                GameFeaturesMode::HereOnly,
                label("settings.gameFeatures.modeHere"),
            ),
            (
                GameFeaturesMode::All,
                label("settings.gameFeatures.modeAll"),
            ),
        ];
        let mode_seg = div()
            .flex()
            .items_center()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(7.))
            .bg(p.layer_strong)
            .border_1()
            .border_color(p.stroke)
            .children(seg_items.into_iter().enumerate().map(|(i, (m, text))| {
                let selected = m == mode;
                let is_on_mode = m != GameFeaturesMode::Off;
                let sel_border = if selected {
                    if is_on_mode {
                        p.accent
                    } else {
                        p.stroke_strong
                    }
                } else {
                    hsla(0., 0., 0., 0.)
                };
                let sel_bg = if selected {
                    if is_on_mode {
                        p.accent.opacity(if p.dark { 0.24 } else { 0.14 })
                    } else if p.dark {
                        hsla(0., 0., 1., 0.14)
                    } else {
                        hsla(0., 0., 0., 0.08)
                    }
                } else {
                    hsla(0., 0., 0., 0.)
                };
                let sel_fg = if selected {
                    if is_on_mode { p.accent } else { p.ink }
                } else {
                    p.muted
                };
                div()
                    .id(SharedString::from(format!("settings-gf-mode-{i}")))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(sel_border)
                    .bg(sel_bg)
                    .text_size(theme::font(12.))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(sel_fg)
                    .cursor_pointer()
                    .hover(move |s| {
                        if selected {
                            s
                        } else {
                            s.bg(p.hover).text_color(p.ink)
                        }
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if m == mode {
                            return;
                        }
                        let (en, hide) = match m {
                            GameFeaturesMode::Off => (false, false),
                            GameFeaturesMode::HereOnly => (true, true),
                            GameFeaturesMode::All => (true, false),
                        };
                        this.send_alcor_update(
                            move |a| {
                                a.game_features_enabled = en;
                                a.game_features_hide_elsewhere = hide;
                            },
                            window,
                            cx,
                        );
                    }))
                    .child(text)
            }))
            .into_any_element();

        let mut header_controls = vec![mode_seg];
        if !found {
            let toggle_id = SharedString::from("settings-game-features-collapse");
            header_controls.push(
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
                    this.overlay.game_features_expanded = !this.overlay.game_features_expanded;
                    cx.notify();
                }))
                .into_any_element(),
            );
        }

        let folded = super::super::section_rail::folding_with(
            "settings-game-features-fold".into(),
            open,
            0,
            0.,
            |window, cx| {
                let dis = !active;
                let row = |top: bool,
                           dim: bool,
                           scope_tag: String,
                           r_title: String,
                           r_desc: String,
                           ctrl: AnyElement| {
                    div()
                        .w_full()
                        .py(px(8.))
                        .when(top, |d| d.border_t_1().border_color(p.stroke))
                        .when(dim, |d| d.opacity(0.5))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(200.))
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(theme::font(13.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if dim { p.muted } else { p.ink })
                                                .child(r_title),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(p.layer_strong)
                                                .border_1()
                                                .border_color(p.stroke)
                                                .text_size(theme::font(10.5))
                                                .text_color(p.muted)
                                                .child(scope_tag),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(12.))
                                        .text_color(p.muted)
                                        .child(r_desc),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.))
                                .child(ctrl),
                        )
                };

                // 1. Game recognition rules
                let rules_btn = self
                    .btn_small(
                        "gf-game-rules-btn",
                        label("settings.gameRules.editBtn"),
                        Some("FilterIcon"),
                        Tone::Plain,
                    )
                    .inert_dimmed(dis)
                    .when(dis, |b| b.cursor_default())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !dis {
                            this.open_dialog("gameRules", json!({}), window, cx);
                        }
                    }))
                    .into_any_element();

                // 2. Auto-open Desktop Monitor on game + Auto-switch Desktop Monitor preset (cross-mode)
                let auto_open_on = alcor.desktop_auto_open_with_game;
                let auto_open_toggle = self.toggle(
                    "gf-auto-open-desk",
                    label("components.alcor.presets.autoOpenTitle"),
                    auto_open_on,
                    dis,
                    move |this, v, window, cx| {
                        this.send_alcor_update(
                            move |a| {
                                a.desktop_auto_open_with_game = v;
                            },
                            window,
                            cx,
                        );
                    },
                    window,
                    cx,
                );

                let default_preset_lbl = label("components.alcor.presets.defaultName");
                let std_badge = label("components.alcor.minimal.badgeStandard");
                let grid_badge = label("components.alcor.minimal.badgeGrid");
                let strip_badge = label("components.alcor.minimal.badgeStrip");
                let mut preset_ids: Vec<String> = Vec::new();
                let mut preset_labels: Vec<String> = Vec::new();
                let std_list = if alcor.desktop_presets.is_empty() {
                    vec![crate::settings::DeskPreset::default()]
                } else {
                    alcor.desktop_presets.clone()
                };
                for pr in &std_list {
                    let base = if pr.name.trim().is_empty() {
                        default_preset_lbl.clone()
                    } else {
                        pr.name.clone()
                    };
                    preset_ids.push(crate::settings::AlcorSettings::encode_std_preset_ref(
                        &pr.id,
                    ));
                    preset_labels.push(format!("[{std_badge}] {base}"));
                }
                for pr in &alcor.desktop_minimal_presets {
                    let base = if pr.name.trim().is_empty() {
                        default_preset_lbl.clone()
                    } else {
                        pr.name.clone()
                    };
                    let form_tag = match pr.form {
                        crate::settings::MinimalLayoutForm::Grid => &grid_badge,
                        crate::settings::MinimalLayoutForm::Strip => &strip_badge,
                    };
                    preset_ids.push(crate::settings::AlcorSettings::encode_min_preset_ref(
                        &pr.id,
                    ));
                    preset_labels.push(format!("[{form_tag}] {base}"));
                }
                let auto_sw_on = alcor.desktop_auto_switch_preset;
                let auto_sw_toggle = self.toggle(
                    "gf-auto-switch-preset",
                    label("components.alcor.presets.autoSwitchTitle"),
                    auto_sw_on,
                    dis,
                    move |this, v, window, cx| {
                        this.send_alcor_update(
                            move |a| {
                                a.desktop_auto_switch_preset = v;
                                let cur = a.current_desk_preset_ref();
                                if v && a.desktop_game_preset_id.is_empty() {
                                    a.desktop_game_preset_id = cur.clone();
                                }
                                if v && a.desktop_idle_preset_id.is_empty() {
                                    a.desktop_idle_preset_id = cur;
                                }
                            },
                            window,
                            cx,
                        );
                    },
                    window,
                    cx,
                );
                let game_pid_cb = preset_ids.clone();
                let game_sel = preset_ids
                    .iter()
                    .position(|cand| {
                        alcor.matches_desk_preset_ref(&alcor.desktop_game_preset_id, cand)
                    })
                    .or(Some(0));
                let game_preset_sel = self.select(
                    "gf-game-preset-sel",
                    label("components.alcor.presets.gamePreset"),
                    preset_labels.clone(),
                    game_sel,
                    dis || !auto_sw_on,
                    move |this, idx, window, cx| {
                        if let Some(id) = game_pid_cb.get(idx).cloned() {
                            this.send_alcor_update(|a| a.desktop_game_preset_id = id, window, cx);
                        }
                    },
                    cx,
                );
                let idle_pid_cb = preset_ids.clone();
                let idle_sel = preset_ids
                    .iter()
                    .position(|cand| {
                        alcor.matches_desk_preset_ref(&alcor.desktop_idle_preset_id, cand)
                    })
                    .or(Some(0));
                let idle_preset_sel = self.select(
                    "gf-idle-preset-sel",
                    label("components.alcor.presets.idlePreset"),
                    preset_labels,
                    idle_sel,
                    dis || !auto_sw_on,
                    move |this, idx, window, cx| {
                        if let Some(id) = idle_pid_cb.get(idx).cloned() {
                            this.send_alcor_update(|a| a.desktop_idle_preset_id = id, window, cx);
                        }
                    },
                    cx,
                );

                // 3. Desktop monitor FPS idle mode
                let fps_idle_modes = [
                    FpsIdleMode::AlwaysShow,
                    FpsIdleMode::HideAndShrink,
                    FpsIdleMode::HideKeepSlot,
                ];
                let fps_idle_labels = vec![
                    label("components.alcor.desk.fpsIdleAlwaysShow"),
                    label("components.alcor.desk.fpsIdleHideShrink"),
                    label("components.alcor.desk.fpsIdleHideKeepSlot"),
                ];
                let fps_idle_sel = fps_idle_modes
                    .iter()
                    .position(|m| *m == alcor.desktop_fps_idle_mode)
                    .or(Some(0));
                let fps_idle_ctrl = self.select(
                    "gf-fps-idle-mode",
                    label("components.alcor.desk.fpsIdleTitle"),
                    fps_idle_labels,
                    fps_idle_sel,
                    dis,
                    move |this, idx, window, cx| {
                        let m = fps_idle_modes[idx];
                        this.send_alcor_update(|a| a.desktop_fps_idle_mode = m, window, cx);
                    },
                    cx,
                );

                // 4. RTSS high-precision FPS sampling (prerequisite: RTSS installed or running)
                let rtss_detected =
                    crate::shell::alcor_rtss::detect_rtss_exe_cached(&alcor.rtss.exe_path);
                let rtss_installed =
                    rtss_detected.is_some() || crate::shell::alcor_rtss::is_rtss_running();
                let rtss_status = crate::shell::alcor_rtss::status(&alcor.rtss);
                let rtss_live_pill = if active && !rtss_installed {
                    Some(self.state_pill(label("components.alcor.rtss.statusNotInstalled"), "warn"))
                } else if active && alcor.rtss.enabled {
                    let (txt, tone) = if rtss_status.is_connected() {
                        (label("components.alcor.rtss.statusConnected"), "ok")
                    } else {
                        (label("components.alcor.rtss.statusNotRunning"), "warn")
                    };
                    Some(self.state_pill(txt, tone))
                } else {
                    None
                };
                let rtss_toggle_disabled = dis || (!rtss_installed && !alcor.rtss.enabled);
                let rtss_toggle = self.toggle(
                    "gf-rtss-toggle",
                    label("components.alcor.rtss.title"),
                    rtss_installed && alcor.rtss.enabled,
                    rtss_toggle_disabled,
                    |this, v, window, cx| {
                        if v {
                            crate::shell::alcor_rtss::reset_uac_cancelled();
                        }
                        this.send_alcor_update(|a| a.rtss.enabled = v, window, cx);
                    },
                    window,
                    cx,
                );
                let rtss_goto = shown_elsewhere.then(|| {
                    self.btn_small(
                        "gf-rtss-goto",
                        label("settings.gameFeatures.detailBtn"),
                        Some("GoToIcon"),
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.locate_setting("privilege", "rtssSampling", window, cx);
                    }))
                    .into_any_element()
                });

                // 5. Auto start/stop Instant Replay with game (prerequisite: HW encoder supported; non-blocking probe)
                let replay_supported = if self.options.fixture.is_some() {
                    true
                } else {
                    let admission = crate::shell::alcor_runtime::try_cached_replay_admission();
                    if admission.is_none() && crate::shell::alcor_runtime::try_claim_replay_probe()
                    {
                        let bg = cx.background_executor().clone();
                        cx.spawn(async move |this, cx| {
                            let _ = bg
                                .spawn(async move {
                                    let res =
                                        crate::shell::alcor_runtime::probe_replay_admission_cached(
                                            false,
                                        );
                                    crate::shell::alcor_runtime::release_replay_probe();
                                    res
                                })
                                .await;
                            let _ = this.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                    }
                    !matches!(
                        admission,
                        Some(alcor_replay::capability::AdmissionResult::Unsupported { .. })
                    )
                };
                let replay_auto_disabled =
                    dis || (!replay_supported && !alcor.replay.auto_with_game);
                let replay_auto_toggle = self.toggle(
                    "gf-replay-auto-game",
                    label("components.alcor.replay.autoGameTitle"),
                    replay_supported && alcor.replay.auto_with_game,
                    replay_auto_disabled,
                    |this, v, window, cx| {
                        this.send_alcor_update(|a| a.replay.auto_with_game = v, window, cx);
                    },
                    window,
                    cx,
                );

                // 6. Auto switch Windows power plan on game (prerequisite: plans available; auto-fill default GUID)
                let (_, power_plans) =
                    super::power::cached_effective_power_modes(self.options.fixture.is_some());
                let default_plan_guid = power_plans
                    .iter()
                    .find(|pl| {
                        pl.guid
                            .eq_ignore_ascii_case("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c")
                            || pl
                                .guid
                                .eq_ignore_ascii_case("e9a42b02-d5df-448d-aa00-03f14749eb61")
                            || pl
                                .guid
                                .eq_ignore_ascii_case(alcor_core::power::OVERLAY_BEST_PERFORMANCE)
                    })
                    .or_else(|| power_plans.first())
                    .map(|pl| pl.guid.clone())
                    .unwrap_or_default();
                let gp_disabled =
                    dis || (power_plans.is_empty() && !alcor.power.game_power_plan_enabled);
                let gp_toggle = self.toggle(
                    "gf-game-power-plan",
                    label("settings.power.gamePlanTitle"),
                    alcor.power.game_power_plan_enabled,
                    gp_disabled,
                    move |this, v, window, cx| {
                        let fallback = default_plan_guid.clone();
                        this.send_alcor_update(
                            move |a| {
                                a.power.game_power_plan_enabled = v;
                                if v && a.power.game_power_plan_guid.trim().is_empty() {
                                    a.power.game_power_plan_guid = fallback.clone();
                                }
                            },
                            window,
                            cx,
                        );
                    },
                    window,
                    cx,
                );
                let gp_goto = shown_elsewhere.then(|| {
                    self.btn_small(
                        "gf-power-plan-goto",
                        label("settings.gameFeatures.detailBtn"),
                        Some("GoToIcon"),
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.locate_setting("power", "alcor-power-game-plan", window, cx);
                    }))
                    .into_any_element()
                });

                // 7. DC sleep FPS monitor
                let has_battery = alcor_core::qos::has_system_battery();
                let dc_fps_disabled = dis
                    || (!has_battery && alcor.power.mode == crate::settings::PowerPolicyMode::Auto);
                let dc_fps_toggle = self.toggle(
                    "gf-dc-sleep-fps",
                    label("settings.power.fpsSleepTitle"),
                    alcor.power.dc_sleep_fps_monitor,
                    dc_fps_disabled,
                    |this, v, window, cx| {
                        this.send_alcor_update(|a| a.power.dc_sleep_fps_monitor = v, window, cx);
                    },
                    window,
                    cx,
                );

                // 8. Game stutter trace sub-toggle (prerequisite: Stutter Trace master switch enabled)
                let stutter_master_on = alcor.stutter_trace.enabled;
                let game_stutter_disabled =
                    dis || (!stutter_master_on && !alcor.stutter_trace.game_stutter_enabled);
                let game_stutter_toggle = self.toggle(
                    "gf-game-stutter",
                    label("system.stutter.gameSubTitle"),
                    stutter_master_on && alcor.stutter_trace.game_stutter_enabled,
                    game_stutter_disabled,
                    |this, v, window, cx| {
                        this.send_alcor_update(
                            |a| a.stutter_trace.game_stutter_enabled = v,
                            window,
                            cx,
                        );
                    },
                    window,
                    cx,
                );
                let stutter_goto = active.then(|| {
                    self.btn_small(
                        "gf-stutter-goto",
                        label("settings.gameFeatures.detailBtn"),
                        Some("GoToIcon"),
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.overlay.system_section = "stutter".into();
                        this.act(FrontendAction::Page(Page::System), window, cx);
                    }))
                    .into_any_element()
                });

                div()
                    .pt(px(10.))
                    .pl(px(BODY_INDENT))
                    .when(dis, |d| d.opacity(0.48))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(row(
                        false,
                        false,
                        label("settings.sections.processRules"),
                        label("settings.gameRules.title"),
                        label("settings.gameRules.desc"),
                        rules_btn,
                    ))
                    .child(row(
                        true,
                        false,
                        label("components.sections.desktop"),
                        label("components.alcor.presets.autoOpenTitle"),
                        label("components.alcor.presets.autoOpenDesc"),
                        auto_open_toggle,
                    ))
                    .child(row(
                        true,
                        false,
                        label("components.sections.desktop"),
                        label("components.alcor.presets.autoSwitchTitle"),
                        label("components.alcor.presets.autoSwitchDesc"),
                        auto_sw_toggle,
                    ))
                    .when(auto_sw_on, |col| {
                        col.child(
                            div()
                                .pb(px(6.))
                                .pl(px(12.))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(theme::font(12.))
                                        .text_color(p.muted)
                                        .child(label("components.alcor.presets.gamePreset"))
                                        .child(game_preset_sel),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(theme::font(12.))
                                        .text_color(p.muted)
                                        .child(label("components.alcor.presets.idlePreset"))
                                        .child(idle_preset_sel),
                                ),
                        )
                    })
                    .child(row(
                        true,
                        false,
                        label("components.sections.desktop"),
                        label("components.alcor.desk.fpsIdleTitle"),
                        label("components.alcor.desk.fpsIdleDesc"),
                        fps_idle_ctrl,
                    ))
                    .child(row(
                        true,
                        false,
                        label("settings.sections.privilegeSystem"),
                        label("components.alcor.rtss.title"),
                        label("components.alcor.rtss.desc"),
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(rtss_live_pill)
                            .children(rtss_goto)
                            .child(rtss_toggle)
                            .into_any_element(),
                    ))
                    .child(row(
                        true,
                        false,
                        label("components.sections.replay"),
                        label("components.alcor.replay.autoGameTitle"),
                        label("components.alcor.replay.autoGameDesc"),
                        replay_auto_toggle,
                    ))
                    .child(row(
                        true,
                        false,
                        label("settings.sections.power"),
                        label("settings.power.gamePlanTitle"),
                        label("settings.power.gamePlanDesc"),
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(gp_goto)
                            .child(gp_toggle)
                            .into_any_element(),
                    ))
                    .child(row(
                        true,
                        !has_battery && alcor.power.mode == crate::settings::PowerPolicyMode::Auto,
                        label("settings.sections.power"),
                        label("settings.power.fpsSleepTitle"),
                        label("settings.power.fpsSleepDesc"),
                        dc_fps_toggle,
                    ))
                    .child(row(
                        true,
                        !stutter_master_on,
                        label("system.nav.stutter"),
                        label("system.stutter.gameSubTitle"),
                        if alcor.stutter_trace.enabled {
                            label("system.stutter.gameSubDesc")
                        } else {
                            label("settings.gameFeatures.stutterMasterOffHint")
                        },
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(stutter_goto)
                            .child(game_stutter_toggle)
                            .into_any_element(),
                    ))
                    .into_any_element()
            },
            window,
            cx,
        );
        let el = self.setting_frame(
            "gameFeatures",
            self.glyph("GaugeIcon"),
            title,
            Some(div().min_h(px(36.)).child(desc).into_any_element()),
            None,
            header_controls,
            folded,
        );
        SectionCard::new(el, terms)
    }
}
