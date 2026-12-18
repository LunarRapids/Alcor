//! Settings → Power & Battery (`设置 → 电源与续航`) section.
//!
//! Controls AC/DC automatic policy switching (`Auto` / `AlwaysAc` / `AlwaysDc`)
//! and the 4 explicit DC-mode battery-saving strategies. When `AlwaysAc` is
//! selected, all 4 DC sub-options are greyed out and non-interactive while
//! keeping wheel scrolling smooth over the disabled cards.

use super::section_rail::SectionCard;
use super::*;
use crate::settings::{DrainAlertSensitivity, PowerPolicyMode, ReplayBatteryPolicy};
use alcor_core::qos;

impl Desktop {
    pub(super) fn power_section_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let power = self.held.settings.alcor.power.clone();
        let has_battery = qos::has_system_battery();
        let physical_ac = qos::is_physical_ac_power();
        let effective_ac = qos::is_on_ac_power();

        let (pill_text, pill_tone) = if !has_battery {
            (label("settings.power.statusNoBattery"), "neutral")
        } else if physical_ac {
            (label("settings.power.statusAc"), "ok")
        } else {
            (label("settings.power.statusDc"), "warn")
        };

        let effective_note = match power.mode {
            PowerPolicyMode::Auto => {
                if !has_battery {
                    label("settings.power.modeAutoDescDesktop")
                } else if effective_ac {
                    label("settings.power.modeAutoDescAc")
                } else {
                    label("settings.power.modeAutoDescDc")
                }
            }
            PowerPolicyMode::AlwaysAc => label("settings.power.modeAlwaysAcDesc"),
            PowerPolicyMode::AlwaysDc => label("settings.power.modeAlwaysDcDesc"),
        };

        let mode_opts = [
            PowerPolicyMode::Auto,
            PowerPolicyMode::AlwaysAc,
            PowerPolicyMode::AlwaysDc,
        ];
        let mode_labels = vec![
            label("settings.power.modeAuto"),
            label("settings.power.modeAlwaysAc"),
            label("settings.power.modeAlwaysDc"),
        ];
        let mode_sel = mode_opts.iter().position(|m| *m == power.mode).or(Some(0));
        let mode_title = label("settings.power.modeTitle");
        let mode_ctrl = self.select(
            "alcor-power-mode-select",
            mode_title.clone(),
            mode_labels.clone(),
            mode_sel,
            false,
            move |this, idx, window, cx| {
                let next_mode = mode_opts[idx];
                this.send_alcor_update(|a| a.power.mode = next_mode, window, cx);
            },
            cx,
        );

        let mut mode_terms = vec![
            mode_title.clone(),
            effective_note.clone(),
            pill_text.clone(),
        ];
        mode_terms.extend(mode_labels);
        let mode_card = SectionCard::new(
            self.setting(
                "alcor-power-mode",
                self.glyph("BatteryIcon"),
                mode_title,
                Some(effective_note.into_any_element()),
                None,
                vec![self.state_pill(pill_text, pill_tone), mode_ctrl],
            ),
            mode_terms,
        );

        // Rule 1:
        // - AlwaysAc disables all 4 DC sub-options.
        // - Desktop without battery in Auto mode also disables all 4 DC sub-options
        //   (can never trigger battery mode unless explicitly set to AlwaysDc).
        // - Laptop with battery in Auto + AC keeps them editable for pre-configuration.
        let dc_disabled = power.mode == PowerPolicyMode::AlwaysAc
            || (!has_battery && power.mode == PowerPolicyMode::Auto);

        // 1. Instant Replay battery policy (defaults to KeepAndRemind)
        let replay_opts = [
            ReplayBatteryPolicy::KeepAndRemind,
            ReplayBatteryPolicy::PauseAndRelease,
            ReplayBatteryPolicy::KeepSilent,
        ];
        let replay_labels = vec![
            label("settings.power.replayKeepRemind"),
            label("settings.power.replayPauseRelease"),
            label("settings.power.replayKeepSilent"),
        ];
        let replay_sel = replay_opts
            .iter()
            .position(|m| *m == power.replay_battery_policy)
            .or(Some(0));
        let replay_title = label("settings.power.replayTitle");
        let replay_desc = label("settings.power.replayDesc");
        let replay_ctrl = self.select(
            "alcor-power-replay-policy",
            replay_title.clone(),
            replay_labels.clone(),
            replay_sel,
            dc_disabled,
            move |this, idx, window, cx| {
                let next_policy = replay_opts[idx];
                this.send_alcor_update(|a| a.power.replay_battery_policy = next_policy, window, cx);
            },
            cx,
        );
        let mut replay_terms = vec![replay_title.clone(), replay_desc.clone()];
        replay_terms.extend(replay_labels);
        let replay_card = SectionCard::new(
            self.setting(
                "alcor-power-replay",
                self.glyph("ChartLineIcon"),
                replay_title,
                Some(replay_desc.into_any_element()),
                None,
                vec![replay_ctrl],
            ),
            replay_terms,
        )
        .disabled(dc_disabled);

        // 2. Hardware & background polling power save on DC
        let hw_title = label("settings.power.hwSaveTitle");
        let hw_desc = label("settings.power.hwSaveDesc");
        let hw_toggle = self.toggle(
            "alcor-power-hw-save",
            hw_title.clone(),
            power.dc_hardware_power_save,
            dc_disabled,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.power.dc_hardware_power_save = v, window, cx);
            },
            window,
            cx,
        );
        let hw_card = SectionCard::new(
            self.setting(
                "alcor-power-hw",
                self.glyph("LeafIcon"),
                hw_title.clone(),
                Some(hw_desc.clone().into_any_element()),
                None,
                vec![hw_toggle],
            ),
            [hw_title, hw_desc],
        )
        .disabled(dc_disabled);

        // 3. Sleep FPS ETW & managed RTSS on DC
        let fps_title = label("settings.power.fpsSleepTitle");
        let fps_desc = label("settings.power.fpsSleepDesc");
        let fps_toggle = self.toggle(
            "alcor-power-fps-sleep",
            fps_title.clone(),
            power.dc_sleep_fps_monitor,
            dc_disabled,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.power.dc_sleep_fps_monitor = v, window, cx);
            },
            window,
            cx,
        );
        let fps_card = SectionCard::new(
            self.setting(
                "alcor-power-fps",
                self.glyph("GaugeIcon"),
                fps_title.clone(),
                Some(fps_desc.clone().into_any_element()),
                None,
                vec![fps_toggle],
            ),
            [fps_title, fps_desc],
        )
        .disabled(dc_disabled);

        // 4. Balanced animation refresh rate on DC
        let anim_title = label("settings.power.animBalancedTitle");
        let anim_desc = label("settings.power.animBalancedDesc");
        let anim_toggle = self.toggle(
            "alcor-power-anim-balanced",
            anim_title.clone(),
            power.dc_balanced_animations,
            dc_disabled,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.power.dc_balanced_animations = v, window, cx);
            },
            window,
            cx,
        );
        let anim_card = SectionCard::new(
            self.setting(
                "alcor-power-anim",
                self.glyph("SparkleIcon"),
                anim_title.clone(),
                Some(anim_desc.clone().into_any_element()),
                None,
                vec![anim_toggle],
            ),
            [anim_title, anim_desc],
        )
        .disabled(dc_disabled);

        // 5. Optional DC high-drain background process alert (default OFF)
        let drain_title = label("settings.power.drainAlertTitle");
        let drain_desc = label("settings.power.drainAlertDesc");
        let drain_on = power.drain_alert_enabled;
        let drain_sub_disabled = dc_disabled || !drain_on;
        let drain_toggle = self.toggle(
            "alcor-power-drain-alert",
            drain_title.clone(),
            drain_on,
            dc_disabled,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.power.drain_alert_enabled = v, window, cx);
            },
            window,
            cx,
        );
        let sens_opts = [
            DrainAlertSensitivity::Gentle,
            DrainAlertSensitivity::Standard,
            DrainAlertSensitivity::Sensitive,
        ];
        let sens_labels = vec![
            label("settings.power.drainSensGentle"),
            label("settings.power.drainSensStandard"),
            label("settings.power.drainSensSensitive"),
        ];
        let sens_sel = sens_opts
            .iter()
            .position(|s| *s == power.drain_alert_sensitivity)
            .or(Some(1));
        let sens_select = self.select(
            "alcor-power-drain-sens",
            label("settings.power.drainSensLabel"),
            sens_labels,
            sens_sel,
            drain_sub_disabled,
            move |this, idx, window, cx| {
                let s = sens_opts[idx];
                this.send_alcor_update(|a| a.power.drain_alert_sensitivity = s, window, cx);
            },
            cx,
        );
        let pos_select = self.popup_position_select(
            "alcor-power-drain-pos",
            power.drain_alert_position,
            drain_sub_disabled,
            |a, p| a.power.drain_alert_position = p,
            cx,
        );
        let dur_select = self.popup_duration_select(
            "alcor-power-drain-dur",
            power.drain_alert_duration_ms,
            drain_sub_disabled,
            |a, ms| a.power.drain_alert_duration_ms = ms,
            cx,
        );
        let p = self.nav.palette;
        let drain_body = div()
            .pt(px(8.))
            .border_t_1()
            .border_color(p.stroke)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(14.))
            .when(drain_sub_disabled, |d| d.opacity(0.55))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("settings.power.drainSensLabel")),
                    )
                    .child(sens_select),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("components.alcor.popup.posLabel")),
                    )
                    .child(pos_select),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("components.alcor.lockkeys.duration")),
                    )
                    .child(dur_select),
            )
            .into_any_element();
        let drain_card = SectionCard::new(
            self.setting_card(
                "alcor-power-drain",
                self.glyph("WarningIcon"),
                drain_title.clone(),
                Some(drain_desc.clone().into_any_element()),
                None,
                vec![drain_toggle],
                Some(drain_body),
            ),
            [drain_title, drain_desc, label("settings.power.drainSensLabel")],
        )
        .disabled(dc_disabled);

        vec![mode_card, replay_card, hw_card, fps_card, anim_card, drain_card]
    }
}
