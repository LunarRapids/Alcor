//! Alcor enhanced component settings cards rendered natively with GPUI Kit inside
//! the Components page:
//! - Desktop Monitor extras (theme/background style, separate FPS & 1% Low toggles, featured curve, hotkey)
//! - FluentFlyout Taskbar Media Player & Above-Taskbar Media Flyout customization
//! - Lock Keys Acrylic Flyout
//! - Three-vendor Hardware Instant Replay (NVENC / AMD AMF / Intel QSV admission + resolution/fps/bitrate/custom duration/smart buffer)

use super::*;
use crate::app_command::{AppCommand, RequestMeta};
use crate::frontend::state::AlcorHotkeySlot;
use crate::frontend::widgets::Field;
use crate::frontend::widgets::ButtonExt;
use crate::settings::{AlcorSettings, PopupPosition, ToastClickMode};
use crate::shell::{alcor_runtime, alcor_screenshot};
use alcor_replay::capability::AdmissionResult;
use alcor_replay::ring_buffer::{estimate_buffer_mb, resolve_effective_buffer_mode};
use alcor_replay::{
    BufferMode, HdrMode, ReplayResolution, primary_monitor_height, recommended_bitrate_mbps,
    resolve_effective_bitrate_mbps,
};

fn format_alcor_hotkey_key_down(event: &KeyDownEvent) -> Result<String, Option<String>> {
    let mut ctrl = event.keystroke.modifiers.control;
    let mut alt = event.keystroke.modifiers.alt;
    let mut shift = event.keystroke.modifiers.shift;
    let mut win = event.keystroke.modifiers.platform;
    let mut key_str = event.keystroke.key.clone();

    if let Some((code, [c, a, s, w])) = crate::hotkey::recording_key(true) {
        key_str = code.to_owned();
        ctrl = c;
        alt = a;
        shift = s;
        win = w;
    }

    let mut mods: Vec<&'static str> = Vec::new();
    if ctrl {
        mods.push("Ctrl");
    }
    if alt {
        mods.push("Alt");
    }
    if shift {
        mods.push("Shift");
    }
    if win {
        mods.push("Win");
    }

    let lower = key_str.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "control" | "ctrl" | "alt" | "shift" | "platform" | "meta" | "super" | "win"
    ) {
        let preview = (!mods.is_empty()).then(|| format!("{}+...", mods.join("+")));
        return Err(preview);
    }

    let clean_key = key_str
        .strip_prefix("Key")
        .or_else(|| key_str.strip_prefix("Digit"))
        .unwrap_or(&key_str);

    let mut parts: Vec<String> = mods.into_iter().map(String::from).collect();
    parts.push(clean_key.to_string());
    let candidate = parts.join("+");
    let Ok(acc) = crate::hotkey::parse(&candidate) else {
        return Err(None);
    };
    let canon = acc.canonical();
    let allowed = match crate::hotkey::check(&acc) {
        Ok(()) => true,
        Err(crate::hotkey::Issue::NeedsModifier) => {
            canon.starts_with('F')
                && canon[1..]
                    .parse::<u8>()
                    .is_ok_and(|n| (1..=24).contains(&n))
        }
        Err(_) => false,
    };
    if allowed { Ok(canon) } else { Err(None) }
}

impl Desktop {
    /// Checks whether a given Alcor global hotkey conflicts with another bound
    /// shortcut inside Alcor or failed Windows `RegisterHotKey` registration.
    pub(in crate::frontend) fn alcor_hotkey_conflict(
        &self,
        slot: AlcorHotkeySlot,
        chord: &str,
    ) -> Option<String> {
        let trimmed = chord.trim();
        if trimmed.is_empty() {
            return None;
        }
        let norm = |s: &str| s.trim().to_ascii_lowercase();
        let target = norm(trimmed);
        let a = &self.held.settings.alcor;
        let peers: [(Option<AlcorHotkeySlot>, &str, String); 11] = [
            (
                Some(AlcorHotkeySlot::DesktopToggle),
                &a.gamebar_hotkey,
                label("components.alcor.desk.toggleHotkey"),
            ),
            (
                Some(AlcorHotkeySlot::DeskPresetCycle),
                &a.desktop_preset_hotkey,
                label("components.alcor.presets.cycleHotkeyTitle"),
            ),
            (
                Some(AlcorHotkeySlot::DeskStyleCycle),
                &a.desktop_style_cycle_hotkey,
                label("components.alcor.minimal.styleCycleTitle"),
            ),
            (
                Some(AlcorHotkeySlot::RecordToggle),
                &a.replay.record_hotkey_toggle,
                label("components.alcor.record.hkToggle"),
            ),
            (
                Some(AlcorHotkeySlot::RecordPause),
                &a.replay.record_hotkey_pause,
                label("components.alcor.record.hkPause"),
            ),
            (
                Some(AlcorHotkeySlot::ReplayToggle),
                &a.replay.hotkey_toggle,
                label("components.alcor.replay.hkToggle"),
            ),
            (
                Some(AlcorHotkeySlot::ReplaySave),
                &a.replay.hotkey_save,
                label("components.alcor.replay.hkSave"),
            ),
            (
                Some(AlcorHotkeySlot::Screenshot),
                if a.screenshot.enabled {
                    &a.screenshot.hotkey
                } else {
                    ""
                },
                label("components.alcor.screenshot.hotkeyTitle"),
            ),
            (
                Some(AlcorHotkeySlot::StutterMark),
                if a.stutter_trace.enabled {
                    &a.stutter_trace.mark_stutter_hotkey
                } else {
                    ""
                },
                label("system.stutter.markHotkey"),
            ),
            (
                Some(AlcorHotkeySlot::GameEntered),
                if a.stutter_trace.enabled {
                    &a.stutter_trace.mark_game_start_hotkey
                } else {
                    ""
                },
                label("system.stutter.enteredHotkey"),
            ),
            (
                None,
                &self.held.settings.hotkey,
                label("settings.hotkey.title"),
            ),
        ];
        for (peer_slot, peer_chord, peer_name) in peers {
            if peer_slot == Some(slot) || peer_chord.trim().is_empty() {
                continue;
            }
            if norm(peer_chord) == target {
                return Some(tr!(
                    "components.alcor.hotkey.conflictDuplicate",
                    other = peer_name
                ));
            }
        }
        let sys_id = match slot {
            AlcorHotkeySlot::ReplayToggle => 0x4101,
            AlcorHotkeySlot::ReplaySave => 0x4102,
            AlcorHotkeySlot::DesktopToggle => 0x4103,
            AlcorHotkeySlot::Screenshot => 0x4104,
            AlcorHotkeySlot::DeskPresetCycle => 0x4105,
            AlcorHotkeySlot::DeskStyleCycle => 0x410A,
            AlcorHotkeySlot::RecordToggle => 0x4106,
            AlcorHotkeySlot::RecordPause => 0x4107,
            AlcorHotkeySlot::StutterMark => 0x4108,
            AlcorHotkeySlot::GameEntered => 0x4109,
        };
        if alcor_runtime::is_hotkey_system_busy(sys_id) {
            return Some(tr!(
                "components.alcor.hotkey.conflictSystem",
                key = trimmed
            ));
        }
        None
    }

    fn apply_alcor_hotkey(
        &mut self,
        slot: AlcorHotkeySlot,
        chord: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_alcor_update(
            |a| match slot {
                AlcorHotkeySlot::DesktopToggle => a.gamebar_hotkey = chord,
                AlcorHotkeySlot::DeskPresetCycle => a.desktop_preset_hotkey = chord,
                AlcorHotkeySlot::DeskStyleCycle => a.desktop_style_cycle_hotkey = chord,
                AlcorHotkeySlot::RecordToggle => a.replay.record_hotkey_toggle = chord,
                AlcorHotkeySlot::RecordPause => a.replay.record_hotkey_pause = chord,
                AlcorHotkeySlot::ReplayToggle => a.replay.hotkey_toggle = chord,
                AlcorHotkeySlot::ReplaySave => a.replay.hotkey_save = chord,
                AlcorHotkeySlot::Screenshot => a.screenshot.hotkey = chord,
                AlcorHotkeySlot::StutterMark => a.stutter_trace.mark_stutter_hotkey = chord,
                AlcorHotkeySlot::GameEntered => a.stutter_trace.mark_game_start_hotkey = chord,
            },
            window,
            cx,
        );
    }

    pub(in crate::frontend) fn alcor_hotkey_controls(
        &self,
        id_prefix: &'static str,
        slot: AlcorHotkeySlot,
        current: &str,
        disabled: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let p = self.nav.palette;
        let is_rec = !disabled && self.overlay.alcor_hotkey_recording == Some(slot);
        let fh = self.focus_for(id_prefix, cx);
        let focused = is_rec && fh.is_focused(window);
        let text = if focused {
            if self.overlay.alcor_hotkey_hint.is_empty() {
                label("components.alcor.hotkey.listening")
            } else {
                self.overlay.alcor_hotkey_hint.clone()
            }
        } else if current.trim().is_empty() {
            label("components.alcor.hotkey.unbound")
        } else {
            current.to_string()
        };

        let capture_pill = div()
            .id(SharedString::from(format!("{id_prefix}-rec")))
            .when(!disabled, |d| {
                d.track_focus(&fh).focusable().cursor_pointer()
            })
            .h(px(30.))
            .min_w(px(148.))
            .px(px(12.))
            .rounded(px(5.))
            .border_1()
            .border_color(if focused { p.accent } else { p.stroke_strong })
            .bg(if focused {
                p.accent.opacity(0.14)
            } else {
                p.control
            })
            .when(!disabled, |d| d.hover(|d| d.bg(p.hover)))
            .flex()
            .items_center()
            .justify_center()
            .text_size(theme::font(12.5))
            .font_weight(if focused || !current.is_empty() {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if disabled || current.is_empty() {
                p.muted
            } else if focused {
                p.accent
            } else {
                p.ink
            })
            .child(text)
            .when(!disabled, |d| {
                d.on_click(cx.listener(move |this, _, window, cx| {
                    if this.overlay.alcor_hotkey_recording == Some(slot) {
                        this.overlay.alcor_hotkey_recording = None;
                        this.overlay.alcor_hotkey_hint.clear();
                    } else {
                        this.overlay.alcor_hotkey_recording = Some(slot);
                        this.overlay.alcor_hotkey_hint.clear();
                        fh.focus(window, cx);
                    }
                    cx.notify();
                }))
            })
            .when(focused, |d| {
                d.capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    cx.stop_propagation();
                    let key = event.keystroke.key.as_str();
                    if key.eq_ignore_ascii_case("escape") {
                        this.overlay.alcor_hotkey_recording = None;
                        this.overlay.alcor_hotkey_hint.clear();
                        cx.notify();
                        return;
                    }
                    match format_alcor_hotkey_key_down(event) {
                        Ok(canon) => {
                            this.overlay.alcor_hotkey_recording = None;
                            this.overlay.alcor_hotkey_hint.clear();
                            this.apply_alcor_hotkey(slot, canon, window, cx);
                        }
                        Err(Some(preview)) => {
                            this.overlay.alcor_hotkey_hint = preview;
                            cx.notify();
                        }
                        Err(None) => {
                            this.overlay.alcor_hotkey_hint =
                                label("components.alcor.hotkey.invalid");
                            cx.notify();
                        }
                    }
                }))
                .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                    let m = event.modifiers;
                    let mut mods = Vec::new();
                    if m.control {
                        mods.push("Ctrl");
                    }
                    if m.alt {
                        mods.push("Alt");
                    }
                    if m.shift {
                        mods.push("Shift");
                    }
                    if m.platform {
                        mods.push("Win");
                    }
                    this.overlay.alcor_hotkey_hint = if mods.is_empty() {
                        String::new()
                    } else {
                        format!("{}+...", mods.join("+"))
                    };
                    cx.notify();
                }))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    if this.overlay.alcor_hotkey_recording.is_some() {
                        this.overlay.alcor_hotkey_recording = None;
                        this.overlay.alcor_hotkey_hint.clear();
                        cx.notify();
                    }
                }))
            })
            .into_any_element();

        let mut ctrls = vec![capture_pill];
        if !current.trim().is_empty() {
            ctrls.push(
                self.btn_small(
                    SharedString::from(format!("{id_prefix}-clear")),
                    label("components.alcor.hotkey.clear"),
                    None,
                    Tone::Plain,
                )
                .inert_dimmed(disabled)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.overlay.alcor_hotkey_recording = None;
                    this.overlay.alcor_hotkey_hint.clear();
                    this.apply_alcor_hotkey(slot, String::new(), window, cx);
                }))
                .into_any_element(),
            );
        }
        ctrls
    }

    fn commit_alcor_duration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.overlay.inputs.get("alcor-replay-duration").cloned() else {
            return;
        };
        let raw = input.read(cx).value().trim().to_string();
        let Ok(parsed) = raw.parse::<u32>() else {
            let cur = self.held.settings.alcor.replay.duration_secs;
            input.update(cx, |s, cx| s.set_value(cur.to_string(), window, cx));
            cx.notify();
            return;
        };
        let clamped = parsed.clamp(10, 1800);
        if clamped != parsed {
            input.update(cx, |s, cx| s.set_value(clamped.to_string(), window, cx));
        }
        self.send_alcor_update(|a| a.replay.duration_secs = clamped, window, cx);
    }

    fn commit_alcor_desk_gap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.overlay.inputs.get("alcor-desk-gap-custom").cloned() else {
            return;
        };
        let raw = input.read(cx).value().trim().to_string();
        let Ok(parsed) = raw.parse::<u8>() else {
            let cur = self.held.settings.alcor.desktop_section_gap.min(24);
            input.update(cx, |s, cx| s.set_value(cur.to_string(), window, cx));
            cx.notify();
            return;
        };
        let clamped = parsed.min(24);
        if clamped != parsed {
            input.update(cx, |s, cx| s.set_value(clamped.to_string(), window, cx));
        }
        self.overlay.alcor_custom_desk_gap = true;
        self.send_alcor_update(|a| a.desktop_section_gap = clamped, window, cx);
    }

    fn commit_alcor_font_scale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.overlay.inputs.get("alcor-desk-scale-custom").cloned() else {
            return;
        };
        let raw = input.read(cx).value().trim().to_string();
        let Ok(parsed) = raw.parse::<u16>() else {
            let cur = self.held.settings.alcor.desktop_font_scale_pct.clamp(65, 180);
            input.update(cx, |s, cx| s.set_value(cur.to_string(), window, cx));
            cx.notify();
            return;
        };
        let clamped = parsed.clamp(65, 180) as u8;
        if u16::from(clamped) != parsed {
            input.update(cx, |s, cx| s.set_value(clamped.to_string(), window, cx));
        }
        self.overlay.alcor_custom_font_scale = true;
        self.send_alcor_update(|a| a.desktop_font_scale_pct = clamped, window, cx);
    }

    fn commit_desk_preset_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.overlay.inputs.get("alcor-preset-rename").cloned() else {
            return;
        };
        let raw = input.read(cx).value().trim().to_string();
        let default_name = label("components.alcor.presets.defaultName");
        let is_minimal = self.held.settings.alcor.desktop_minimal_mode;
        let mut test_settings = self.held.settings.settings.clone();
        let res = if is_minimal {
            let active_id = test_settings.alcor.desktop_minimal_active_preset_id.clone();
            test_settings.ensure_minimal_desktop_presets();
            test_settings.rename_minimal_preset(&active_id, &raw, &default_name)
        } else {
            let active_id = test_settings.alcor.desktop_active_preset_id.clone();
            test_settings.ensure_desktop_presets();
            test_settings.rename_desktop_preset(&active_id, &raw, &default_name)
        };
        match res {
            Ok(()) => {
                self.overlay.alcor_preset_renaming = false;
                self.overlay.alcor_preset_rename_err = None;
                let next_alcor = test_settings.alcor;
                self.send_alcor_update(move |a| *a = next_alcor, window, cx);
            }
            Err("empty") => {
                self.overlay.alcor_preset_rename_err =
                    Some(label("components.alcor.presets.errEmpty"));
                cx.notify();
            }
            Err(_) => {
                self.overlay.alcor_preset_rename_err =
                    Some(label("components.alcor.presets.errDuplicate"));
                cx.notify();
            }
        }
    }

    pub(in crate::frontend) fn send_alcor_update(
        &mut self,
        mutate: impl FnOnce(&mut AlcorSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut next = self.held.settings.alcor.clone();
        mutate(&mut next);
        self.held.settings.settings.alcor = next.clone();
        if alcor_app::settings::same_taskbar_display(
            &self.held.settings.taskbar_monitor.display,
            &next.media.display,
        ) && next.media.place == self.held.settings.taskbar_monitor.place
        {
            self.held.settings.settings.taskbar_monitor.place =
                alcor_app::settings::opposite_taskbar_place(next.media.place);
        }
        self.request(
            AppCommand::SetAlcorSettings(next),
            Some(Answer::Settings),
            RequestMeta::default(),
            window,
            cx,
        );
        self.sync_monitors(Some(window), cx);
        cx.notify();
    }

    fn alcor_toggle_card(
        &self,
        id: &'static str,
        glyph: &'static str,
        title: impl Into<String>,
        desc: Option<String>,
        value: bool,
        disabled: bool,
        apply: fn(&mut AlcorSettings, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let title = title.into();
        let ctrl = self.toggle(
            id,
            title.clone(),
            value,
            disabled,
            move |this, v, window, cx| {
                this.send_alcor_update(|a| apply(a, v), window, cx);
            },
            window,
            cx,
        );
        let el = self.setting(
            id,
            self.glyph(glyph),
            title.clone(),
            desc.clone().map(|d| d.into_any_element()),
            None,
            vec![ctrl],
        );
        let mut terms = vec![title];
        if let Some(d) = desc {
            terms.push(d);
        }
        SectionCard::new(el, terms)
    }

    pub(in crate::frontend) fn alcor_check_item(
        &self,
        id: &'static str,
        title: impl Into<String>,
        value: bool,
        disabled: bool,
        apply: fn(&mut AlcorSettings, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = title.into();
        let p = self.nav.palette;
        Button::new(SharedString::from(id))
            .h(px(OPTION))
            .px(px(8.))
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_start()
            .gap(px(8.))
            .text_size(theme::font(13.))
            .text_color(if disabled { p.muted } else { p.ink })
            .role(Role::CheckBox)
            .aria_toggled(if value { Toggled::True } else { Toggled::False })
            .when(!disabled, |b| {
                b.hover(move |s| s.bg(p.hover))
                    .active(move |s| s.bg(p.press))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.send_alcor_update(|a| apply(a, !value), window, cx);
                    }))
            })
            .child(self.check_box(value, disabled))
            .child(title)
            .into_any_element()
    }

    pub(super) fn alcor_checkbox_card(
        &self,
        id: &'static str,
        glyph: &'static str,
        title: impl Into<String>,
        desc: Option<String>,
        controls: Vec<AnyElement>,
        items: Vec<AnyElement>,
    ) -> SectionCard {
        let title = title.into();
        let body = div()
            .flex()
            .flex_wrap()
            .gap_x(px(12.))
            .gap_y(px(4.))
            .children(items)
            .into_any_element();
        let mut terms = vec![title.clone()];
        if let Some(d) = desc.clone() {
            terms.push(d);
        }
        SectionCard::new(
            self.setting_card(
                id,
                self.glyph(glyph),
                title,
                desc.map(|d| d.into_any_element()),
                None,
                controls,
                Some(body),
            ),
            terms,
        )
    }

    /// Streamlined Desktop Monitor cards:
    /// 1. Monitor Presets & Auto-Switch
    /// 2. Freeform Bento Layout Designer (opens anytime; temporarily pauses floating monitor while open)
    /// 3. Appearance & transparency
    /// 4. Toggle notification popup (6 positions + 0.5–5.0 s)
    /// 5. Hotkeys (toggle monitor + cycle presets)
    pub(super) fn alcor_desktop_extra_cards(
        &mut self,
        opacity_ctrl: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let desk_on = self.held.settings.desktop_monitor.enabled;
        let desk_off = !desk_on;
        let alcor = self.held.settings.alcor.clone();
        let p = self.nav.palette;

        let labeled_row = |top_divider: bool,
                           row_disabled: bool,
                           title: String,
                           desc: String,
                           right: AnyElement|
         -> AnyElement {
            div()
                .w_full()
                .py(px(8.))
                .when(top_divider, |d| d.border_t_1().border_color(p.stroke))
                .when(row_disabled, |d| d.opacity(0.48))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(14.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(theme::font(13.))
                                .line_height(px(18.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if row_disabled { p.muted } else { p.ink })
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .line_height(px(17.))
                                .text_color(p.muted)
                                .child(desc),
                        ),
                )
                .child(div().flex_shrink_0().child(right))
                .into_any_element()
        };

        let is_minimal = alcor.desktop_minimal_mode;
        let min_form = alcor.desktop_minimal_form;
        // Flat 3-style dropdown: Standard / Minimal Grid / Minimal Strip
        // (independent positions, opacity & presets preserved; strip separator lives inside Bento Designer)
        let style_idx = if !is_minimal {
            0
        } else if min_form == crate::settings::MinimalLayoutForm::Grid {
            1
        } else {
            2
        };
        let style_labels = vec![
            label("components.alcor.minimal.styleStandard"),
            label("components.alcor.minimal.styleGrid"),
            label("components.alcor.minimal.styleStrip"),
        ];
        let style_select = self.select(
            "alcor-desk-style-select",
            label("components.alcor.minimal.styleTitle"),
            style_labels.clone(),
            Some(style_idx),
            desk_off,
            |this, idx, window, cx| {
                this.send_alcor_update(
                    move |a| match idx {
                        0 => a.desktop_minimal_mode = false,
                        1 => {
                            a.desktop_minimal_mode = true;
                            a.desktop_minimal_form = crate::settings::MinimalLayoutForm::Grid;
                        }
                        _ => {
                            a.desktop_minimal_mode = true;
                            a.desktop_minimal_form = crate::settings::MinimalLayoutForm::Strip;
                        }
                    },
                    window,
                    cx,
                );
            },
            cx,
        );
        let mode_title = label("components.alcor.minimal.styleTitle");
        let mode_desc = label("components.alcor.minimal.styleDesc");
        let mode_card = SectionCard::new(
            self.setting_card(
                "alcor-desk-mode-card",
                self.glyph("DashboardIcon"),
                mode_title.clone(),
                Some(mode_desc.clone().into_any_element()),
                None,
                vec![style_select],
                None,
            ),
            [
                mode_title,
                mode_desc,
                label("components.alcor.minimal.styleStandard"),
                label("components.alcor.minimal.styleGrid"),
                label("components.alcor.minimal.styleStrip"),
            ],
        )
        .disabled(desk_off);

        // 0. Standalone Desktop Monitor Presets Card (mode-aware with uniform 2-char [标准]/[网格]/[横条] prefixes)
        let default_preset_lbl = label("components.alcor.presets.defaultName");
        let std_badge = label("components.alcor.minimal.badgeStandard");
        let grid_badge = label("components.alcor.minimal.badgeGrid");
        let strip_badge = label("components.alcor.minimal.badgeStrip");
        let (preset_ids, preset_labels, active_preset_idx, active_preset_id, active_preset_name, can_delete_preset) =
            if is_minimal {
                let min_presets = if alcor.desktop_minimal_presets.is_empty() {
                    vec![crate::settings::MinimalDeskPreset::default()]
                } else {
                    alcor.desktop_minimal_presets.clone()
                };
                let ids: Vec<String> = min_presets.iter().map(|p| p.id.clone()).collect();
                let labels_vec: Vec<String> = min_presets
                    .iter()
                    .map(|p| {
                        let base = if p.name.trim().is_empty() {
                            default_preset_lbl.clone()
                        } else {
                            p.name.clone()
                        };
                        let form_tag = match p.form {
                            crate::settings::MinimalLayoutForm::Grid => &grid_badge,
                            crate::settings::MinimalLayoutForm::Strip => &strip_badge,
                        };
                        format!("[{form_tag}] {base}")
                    })
                    .collect();
                let idx = ids
                    .iter()
                    .position(|id| *id == alcor.desktop_minimal_active_preset_id)
                    .or(Some(0));
                let act_id = idx
                    .and_then(|i| ids.get(i).cloned())
                    .unwrap_or_else(|| crate::settings::DEFAULT_DESK_PRESET_ID.into());
                let act_name = idx
                    .and_then(|i| min_presets.get(i))
                    .map(|p| {
                        if p.name.trim().is_empty() {
                            default_preset_lbl.clone()
                        } else {
                            p.name.clone()
                        }
                    })
                    .unwrap_or_else(|| default_preset_lbl.clone());
                let can_del = min_presets.len() > 1;
                (ids, labels_vec, idx, act_id, act_name, can_del)
            } else {
                let presets = if alcor.desktop_presets.is_empty() {
                    vec![crate::settings::DeskPreset::default()]
                } else {
                    alcor.desktop_presets.clone()
                };
                let ids: Vec<String> = presets.iter().map(|p| p.id.clone()).collect();
                let labels_vec: Vec<String> = presets
                    .iter()
                    .map(|p| {
                        let base = if p.name.trim().is_empty() {
                            default_preset_lbl.clone()
                        } else {
                            p.name.clone()
                        };
                        format!("[{std_badge}] {base}")
                    })
                    .collect();
                let idx = ids
                    .iter()
                    .position(|id| *id == alcor.desktop_active_preset_id)
                    .or(Some(0));
                let act_id = idx
                    .and_then(|i| ids.get(i).cloned())
                    .unwrap_or_else(|| crate::settings::DEFAULT_DESK_PRESET_ID.into());
                let act_name = idx
                    .and_then(|i| presets.get(i))
                    .map(|p| {
                        if p.name.trim().is_empty() {
                            default_preset_lbl.clone()
                        } else {
                            p.name.clone()
                        }
                    })
                    .unwrap_or_else(|| default_preset_lbl.clone());
                let can_del = presets.len() > 1;
                (ids, labels_vec, idx, act_id, act_name, can_del)
            };

        let preset_ids_sw = preset_ids.clone();
        let preset_select = self.select(
            "alcor-desk-preset-select",
            label("components.alcor.presets.title"),
            preset_labels.clone(),
            active_preset_idx,
            false,
            move |this, idx, window, cx| {
                if let Some(id) = preset_ids_sw.get(idx).cloned() {
                    this.overlay.alcor_preset_renaming = false;
                    this.overlay.alcor_preset_rename_err = None;
                    if is_minimal {
                        let mut next_settings = this.held.settings.settings.clone();
                        next_settings.ensure_minimal_desktop_presets();
                        if next_settings.apply_minimal_desktop_preset(&id) {
                            let next_alcor = next_settings.alcor;
                            this.send_alcor_update(move |a| *a = next_alcor, window, cx);
                        }
                    } else {
                        this.request(
                            AppCommand::AlcorApplyDeskPreset { id },
                            Some(Answer::Settings),
                            RequestMeta::default(),
                            window,
                            cx,
                        );
                    }
                }
            },
            cx,
        );

        let active_name_for_rename = active_preset_name.clone();
        let rename_btn = self
            .btn_small(
                "alcor-preset-rename-btn",
                label("components.alcor.presets.rename"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.overlay.alcor_preset_renaming = !this.overlay.alcor_preset_renaming;
                this.overlay.alcor_preset_rename_err = None;
                if this.overlay.alcor_preset_renaming {
                    let seed = active_name_for_rename.clone();
                    let inp = this.inline_input(
                        "alcor-preset-rename",
                        &seed,
                        Self::commit_desk_preset_rename,
                        window,
                        cx,
                    );
                    inp.update(cx, |s, cx| {
                        s.set_value(seed, window, cx);
                        s.focus(window, cx);
                    });
                }
                cx.notify();
            }))
            .into_any_element();

        let active_id_dup = active_preset_id.clone();
        let def_lbl_dup = default_preset_lbl.clone();
        let dup_btn = self
            .btn_small(
                "alcor-preset-dup-btn",
                label("components.alcor.presets.duplicate"),
                Some("CopyIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                let copy_suffix = label("components.alcor.presets.copySuffix");
                let mut next_settings = this.held.settings.settings.clone();
                let dup_ok = if is_minimal {
                    next_settings.ensure_minimal_desktop_presets();
                    next_settings
                        .duplicate_minimal_preset(&active_id_dup, &def_lbl_dup, &copy_suffix)
                        .is_some()
                } else {
                    next_settings.ensure_desktop_presets();
                    next_settings
                        .duplicate_desktop_preset(&active_id_dup, &def_lbl_dup, &copy_suffix)
                        .is_some()
                };
                if dup_ok {
                    let next_alcor = next_settings.alcor;
                    this.send_alcor_update(move |a| *a = next_alcor, window, cx);
                }
            }))
            .into_any_element();

        let active_id_del = active_preset_id.clone();
        let active_name_del = active_preset_name.clone();
        let del_btn = self
            .btn_small(
                "alcor-preset-del-btn",
                label("components.alcor.presets.delete"),
                Some("TrashIcon"),
                Tone::Plain,
            )
            .inert_dimmed(!can_delete_preset)
            .on_click(cx.listener(move |this, _, window, cx| {
                if !can_delete_preset {
                    return;
                }
                let del_id = active_id_del.clone();
                this.ask(
                    label("components.alcor.presets.deleteTitle"),
                    tr!("components.alcor.presets.deleteDesc", name = active_name_del.clone()),
                    label("common.delete"),
                    true,
                    move |this, window, cx| {
                        let mut next_settings = this.held.settings.settings.clone();
                        let ok = if is_minimal {
                            next_settings.ensure_minimal_desktop_presets();
                            next_settings.delete_minimal_preset(&del_id)
                        } else {
                            next_settings.ensure_desktop_presets();
                            next_settings.delete_desktop_preset(&del_id)
                        };
                        if ok {
                            let next_alcor = next_settings.alcor;
                            this.send_alcor_update(move |a| *a = next_alcor, window, cx);
                        }
                    },
                    window,
                    cx,
                );
            }))
            .into_any_element();

        let active_id_exp = active_preset_id.clone();
        let def_lbl_exp = default_preset_lbl.clone();
        let export_preset_btn = self
            .btn_small(
                "alcor-preset-export-btn",
                label("components.alcor.presets.export"),
                Some("DumpIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.request(
                    AppCommand::AlcorExportDeskPreset {
                        id: active_id_exp.clone(),
                        default_name: def_lbl_exp.clone(),
                    },
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();

        let def_lbl_imp = default_preset_lbl.clone();
        let import_preset_btn = self
            .btn_small(
                "alcor-preset-import-btn",
                label("components.alcor.presets.import"),
                Some("FolderIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.request(
                    AppCommand::AlcorImportDeskPreset {
                        default_name: def_lbl_imp.clone(),
                        fallback_name: label("components.alcor.presets.importedName"),
                    },
                    Some(Answer::Settings),
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();

        let rename_inline: Option<AnyElement> = self.overlay.alcor_preset_renaming.then(|| {
            let inp = self.inline_input(
                "alcor-preset-rename",
                &active_preset_name,
                Self::commit_desk_preset_rename,
                window,
                cx,
            );
            div()
                .pb(px(6.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(self.text_field(
                            &inp,
                            widgets::input(&inp),
                            Field::Boxed,
                            label("components.alcor.presets.namePlaceholder").into(),
                            true,
                            window,
                            cx,
                        )))
                        .child(
                            self.btn_small(
                                "alcor-preset-rename-save",
                                label("common.marks.save"),
                                None,
                                Tone::Accent,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit_desk_preset_rename(window, cx);
                            })),
                        )
                        .child(
                            self.btn_small(
                                "alcor-preset-rename-cancel",
                                label("common.cancel"),
                                None,
                                Tone::Plain,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay.alcor_preset_renaming = false;
                                this.overlay.alcor_preset_rename_err = None;
                                cx.notify();
                            })),
                        ),
                )
                .when_some(self.overlay.alcor_preset_rename_err.clone(), |d, err| {
                    d.child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.danger)
                            .child(err),
                    )
                })
                .into_any_element()
        });

        let auto_sw_on = alcor.desktop_auto_switch_preset;
        let auto_sw_lbl = label("components.alcor.presets.autoSwitchTitle");
        let auto_sw_toggle = self.toggle(
            "alcor-desk-auto-switch-preset",
            auto_sw_lbl.clone(),
            auto_sw_on,
            false,
            move |this, v, window, cx| {
                this.send_alcor_update(
                    move |a| {
                        a.desktop_auto_switch_preset = v;
                        let cur_id = if is_minimal {
                            a.desktop_minimal_active_preset_id.clone()
                        } else {
                            a.desktop_active_preset_id.clone()
                        };
                        if v && a.desktop_game_preset_id.is_empty() {
                            a.desktop_game_preset_id = cur_id.clone();
                        }
                        if v && a.desktop_idle_preset_id.is_empty() {
                            a.desktop_idle_preset_id = cur_id;
                        }
                    },
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
        let game_rules_btn = self
            .btn_small(
                "alcor-desk-game-rules-btn",
                label("settings.gameRules.editBtn"),
                Some("FilterIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_dialog("gameRules", json!({}), window, cx);
            }))
            .into_any_element();

        let game_preset_ids = preset_ids.clone();
        let game_preset_sel = preset_ids
            .iter()
            .position(|id| *id == alcor.desktop_game_preset_id)
            .or(active_preset_idx);
        let game_preset_select = self.select(
            "alcor-desk-game-preset",
            label("components.alcor.presets.gamePreset"),
            preset_labels.clone(),
            game_preset_sel,
            !auto_sw_on,
            move |this, idx, window, cx| {
                if let Some(id) = game_preset_ids.get(idx).cloned() {
                    this.send_alcor_update(|a| a.desktop_game_preset_id = id, window, cx);
                }
            },
            cx,
        );

        let idle_preset_ids = preset_ids.clone();
        let idle_preset_sel = preset_ids
            .iter()
            .position(|id| *id == alcor.desktop_idle_preset_id)
            .or(active_preset_idx);
        let idle_preset_select = self.select(
            "alcor-desk-idle-preset",
            label("components.alcor.presets.idlePreset"),
            preset_labels.clone(),
            idle_preset_sel,
            !auto_sw_on,
            move |this, idx, window, cx| {
                if let Some(id) = idle_preset_ids.get(idx).cloned() {
                    this.send_alcor_update(|a| a.desktop_idle_preset_id = id, window, cx);
                }
            },
            cx,
        );

        let presets_body = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .pb(px(6.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(rename_btn)
                    .child(dup_btn)
                    .child(del_btn)
                    .child(export_preset_btn)
                    .child(import_preset_btn),
            )
            .children(rename_inline)
            .child(labeled_row(
                true,
                false,
                auto_sw_lbl.clone(),
                label("components.alcor.presets.autoSwitchDesc"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(game_rules_btn)
                    .child(auto_sw_toggle)
                    .into_any_element(),
            ))
            .child(labeled_row(
                true,
                !auto_sw_on,
                label("components.alcor.presets.gamePreset"),
                label("components.alcor.presets.gamePresetDesc"),
                game_preset_select,
            ))
            .child(labeled_row(
                true,
                !auto_sw_on,
                label("components.alcor.presets.idlePreset"),
                label("components.alcor.presets.idlePresetDesc"),
                idle_preset_select,
            ))
            .into_any_element();

        let presets_title = label("components.alcor.presets.title");
        let presets_desc = label("components.alcor.presets.desc");
        let presets_card = SectionCard::new(
            self.setting_card(
                "alcor-desk-presets-card",
                self.glyph("DashboardIcon"),
                presets_title.clone(),
                Some(presets_desc.clone().into_any_element()),
                None,
                vec![preset_select],
                Some(presets_body),
            ),
            [presets_title, presets_desc, auto_sw_lbl],
        );

        // 1. Dedicated Layout Designer Card (always enabled; temporarily hides floating monitor while open)
        let _ = desk_on;
        let open_designer_btn = self
            .btn(
                "alcor-desk-open-designer",
                label("components.alcor.designer.openBtn"),
                Some("PanelIcon"),
                Tone::Accent,
            )
            .px(px(14.))
            .rounded(px(6.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_desk_designer(cx);
            }))
            .into_any_element();

        let scale_cur = if is_minimal {
            alcor.desktop_minimal_font_scale_pct.clamp(65, 180)
        } else {
            alcor.desktop_font_scale_pct.clamp(65, 180)
        };
        let scale_ctrl = self.slider(
            "alcor-desk-font-scale",
            f32::from(scale_cur),
            65.0,
            180.0,
            1.0,
            150.0,
            format!("{scale_cur}%"),
            false,
            move |this, val, _, cx| {
                let pct = val.round().clamp(65.0, 180.0) as u8;
                if is_minimal {
                    this.held.settings.settings.alcor.desktop_minimal_font_scale_pct = pct;
                } else {
                    this.held.settings.settings.alcor.desktop_font_scale_pct = pct;
                }
                this.sync_desk_monitor(cx);
            },
            move |this, val, window, cx| {
                let pct = val.round().clamp(65.0, 180.0) as u8;
                this.send_alcor_update(
                    move |a| {
                        if is_minimal {
                            a.desktop_minimal_font_scale_pct = pct;
                        } else {
                            a.desktop_font_scale_pct = pct;
                        }
                    },
                    window,
                    cx,
                );
            },
            cx,
        );

        let gap_cur = if is_minimal {
            alcor.desktop_minimal_section_gap.min(24)
        } else {
            alcor.desktop_section_gap.min(24)
        };
        let gap_ctrl = self.slider(
            "alcor-desk-gap",
            f32::from(gap_cur),
            0.0,
            24.0,
            1.0,
            150.0,
            format!("{gap_cur} px"),
            false,
            move |this, val, _, cx| {
                let g = val.round().clamp(0.0, 24.0) as u8;
                if is_minimal {
                    this.held.settings.settings.alcor.desktop_minimal_section_gap = g;
                } else {
                    this.held.settings.settings.alcor.desktop_section_gap = g;
                }
                this.sync_desk_monitor(cx);
            },
            move |this, val, window, cx| {
                let g = val.round().clamp(0.0, 24.0) as u8;
                this.send_alcor_update(
                    move |a| {
                        if is_minimal {
                            a.desktop_minimal_section_gap = g;
                        } else {
                            a.desktop_section_gap = g;
                        }
                    },
                    window,
                    cx,
                );
            },
            cx,
        );

        let fps_idle_modes = [
            alcor_app::settings::FpsIdleMode::AlwaysShow,
            alcor_app::settings::FpsIdleMode::HideAndShrink,
            alcor_app::settings::FpsIdleMode::HideKeepSlot,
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
        let fps_idle_select = self.select(
            "alcor-desk-fps-idle-mode",
            label("components.alcor.desk.fpsIdleTitle"),
            fps_idle_labels,
            fps_idle_sel,
            false,
            move |this, idx, window, cx| {
                let m = fps_idle_modes[idx];
                this.send_alcor_update(|a| a.desktop_fps_idle_mode = m, window, cx);
            },
            cx,
        );

        let designer_body = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(labeled_row(
                false,
                false,
                label("components.alcor.desk.fontScaleLabel"),
                label("components.alcor.desk.fontScaleDesc"),
                scale_ctrl,
            ))
            .child(labeled_row(
                true,
                false,
                label("components.alcor.desk.gapLabel"),
                label("components.alcor.desk.gapDesc"),
                gap_ctrl,
            ))
            .child(labeled_row(
                true,
                false,
                label("components.alcor.desk.fpsIdleTitle"),
                label("components.alcor.desk.fpsIdleDesc"),
                fps_idle_select,
            ))
            .into_any_element();

        let designer_title = label("components.alcor.designer.cardTitle");
        let designer_desc = label("components.alcor.designer.cardDesc");
        let designer_card = SectionCard::new(
            self.setting_card(
                "alcor-desk-designer-card",
                self.glyph("PanelIcon"),
                designer_title.clone(),
                Some(designer_desc.clone().into_any_element()),
                None,
                vec![open_designer_btn],
                Some(designer_body),
            ),
            [
                designer_title,
                designer_desc,
                label("components.alcor.designer.openBtn"),
                label("components.alcor.desk.fontScaleLabel"),
                label("components.alcor.desk.gapLabel"),
                label("components.alcor.desk.fpsIdleTitle"),
            ],
        );

        // 2. Appearance & Transparency (independent per mode: Standard vs Minimal)
        let cur_bg_theme = if is_minimal {
            alcor.desktop_minimal_bg_theme.as_str()
        } else {
            alcor.desktop_bg_theme.as_str()
        };
        let cur_transparent = if is_minimal {
            alcor.desktop_minimal_transparent
        } else {
            alcor.desktop_transparent
        };
        let cur_text_shadow = if is_minimal {
            alcor.desktop_minimal_text_shadow
        } else {
            alcor.desktop_text_shadow
        };
        let bg_keys: &[&str] = &["system", "dark", "light"];
        let bg_labels = vec![
            label("components.alcor.desk.themeSystem"),
            label("components.alcor.desk.themeDark"),
            label("components.alcor.desk.themeLight"),
        ];
        let bg_sel = bg_keys
            .iter()
            .position(|k| *k == cur_bg_theme)
            .or(Some(0));
        let bg_ctrl = self.select(
            "alcor-desk-bg-theme",
            label("components.alcor.desk.theme"),
            bg_labels,
            bg_sel,
            desk_off,
            move |this, idx, window, cx| {
                let theme = bg_keys[idx].to_string();
                this.send_alcor_update(
                    move |a| {
                        if is_minimal {
                            a.desktop_minimal_bg_theme = theme;
                        } else {
                            a.desktop_bg_theme = theme;
                        }
                    },
                    window,
                    cx,
                );
            },
            cx,
        );
        let pure_lbl = label("components.alcor.desk.pureTransparent");
        let pure_toggle = self.toggle(
            "alcor-desk-pure-transparent",
            pure_lbl.clone(),
            cur_transparent,
            desk_off,
            move |this, v, window, cx| {
                this.send_alcor_update(
                    move |a| {
                        if is_minimal {
                            a.desktop_minimal_transparent = v;
                        } else {
                            a.desktop_transparent = v;
                        }
                    },
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
        let shadow_lbl = label("components.alcor.desk.textShadow");
        let shadow_disabled = desk_off || !cur_transparent;
        let shadow_toggle = self.toggle(
            "alcor-desk-text-shadow",
            shadow_lbl.clone(),
            cur_text_shadow,
            shadow_disabled,
            move |this, v, window, cx| {
                this.send_alcor_update(
                    move |a| {
                        if is_minimal {
                            a.desktop_minimal_text_shadow = v;
                        } else {
                            a.desktop_text_shadow = v;
                        }
                    },
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
        let shadow_desc = if cur_transparent {
            label("components.alcor.desk.textShadowDesc")
        } else {
            label("components.alcor.desk.textShadowDisabled")
        };
        let opacity_desc = if cur_transparent {
            label("components.alcor.desk.opacityDisabledByPure")
        } else {
            label("components.alcor.desk.opacityDesc")
        };
        let appearance_body = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(labeled_row(
                false,
                false,
                label("components.alcor.desk.theme"),
                label("components.alcor.desk.themeDesc"),
                bg_ctrl,
            ))
            .child(labeled_row(
                true,
                false,
                pure_lbl.clone(),
                label("components.alcor.desk.pureTransparentDesc"),
                pure_toggle,
            ))
            .child(labeled_row(
                true,
                !cur_transparent,
                shadow_lbl.clone(),
                shadow_desc,
                shadow_toggle,
            ))
            .child(labeled_row(
                true,
                cur_transparent,
                label("components.desktop.opacity.title"),
                opacity_desc,
                opacity_ctrl,
            ))
            .into_any_element();
        let appearance_lbl = label("components.alcor.desk.appearance");
        let appearance_card = SectionCard::new(
            self.setting_card(
                "alcor-desk-appearance",
                self.glyph("ThemeIcon"),
                appearance_lbl.clone(),
                None,
                None,
                Vec::new(),
                Some(appearance_body),
            ),
            [
                appearance_lbl,
                pure_lbl,
                shadow_lbl,
                label("components.alcor.desk.theme"),
            ],
        )
        .disabled(desk_off);

        // 3. Desktop Monitor toggle toast popup (position + stay duration + fullscreen visibility)
        let desk_toast_card = self.alcor_popup_card(
            "alcor-desk-toast",
            alcor.desktop_toast_position,
            alcor.desktop_toast_duration_ms,
            alcor.desktop_toast_suppress_in_fullscreen,
            None,
            false,
            |a, pos| a.desktop_toast_position = pos,
            |a, ms| a.desktop_toast_duration_ms = ms,
            |a, fs| a.desktop_toast_suppress_in_fullscreen = fs,
            |_, _| {},
            cx,
        );

        // 4. Hotkeys (toggle monitor + cycle presets + cycle style, always enabled)
        let hotkeys_title = label("components.alcor.replay.hotkeys");
        let toggle_hk_lbl = label("components.alcor.desk.toggleHotkey");
        let cycle_hk_lbl = label("components.alcor.presets.cycleHotkeyTitle");
        let cycle_hk_desc = label("components.alcor.presets.cycleHotkeyDesc");
        let style_hk_lbl = label("components.alcor.minimal.styleCycleTitle");
        let style_hk_desc = label("components.alcor.minimal.styleCycleDesc");
        let desk_hk_err = self
            .alcor_hotkey_conflict(AlcorHotkeySlot::DesktopToggle, &alcor.gamebar_hotkey)
            .or_else(|| {
                self.alcor_hotkey_conflict(
                    AlcorHotkeySlot::DeskPresetCycle,
                    &alcor.desktop_preset_hotkey,
                )
            })
            .or_else(|| {
                self.alcor_hotkey_conflict(
                    AlcorHotkeySlot::DeskStyleCycle,
                    &alcor.desktop_style_cycle_hotkey,
                )
            });
        let toggle_hk_ctrls = self.alcor_hotkey_controls(
            "alcor-hk-desk",
            AlcorHotkeySlot::DesktopToggle,
            &alcor.gamebar_hotkey,
            false,
            window,
            cx,
        );
        let cycle_hk_ctrls = self.alcor_hotkey_controls(
            "alcor-preset-cycle-hk",
            AlcorHotkeySlot::DeskPresetCycle,
            &alcor.desktop_preset_hotkey,
            false,
            window,
            cx,
        );
        let style_hk_ctrls = self.alcor_hotkey_controls(
            "alcor-style-cycle-hk",
            AlcorHotkeySlot::DeskStyleCycle,
            &alcor.desktop_style_cycle_hotkey,
            false,
            window,
            cx,
        );
        let hk_body = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(labeled_row(
                false,
                false,
                toggle_hk_lbl.clone(),
                label("components.alcor.desk.toggleHotkeyDesc"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(toggle_hk_ctrls)
                    .into_any_element(),
            ))
            .child(labeled_row(
                true,
                false,
                cycle_hk_lbl.clone(),
                cycle_hk_desc,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(cycle_hk_ctrls)
                    .into_any_element(),
            ))
            .child(labeled_row(
                true,
                false,
                style_hk_lbl.clone(),
                style_hk_desc,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(style_hk_ctrls)
                    .into_any_element(),
            ))
            .into_any_element();
        let hk_card = SectionCard::new(
            self.setting_card(
                "alcor-desk-hotkey-card",
                self.glyph("KeyboardIcon"),
                hotkeys_title.clone(),
                None,
                desk_hk_err,
                Vec::new(),
                Some(hk_body),
            ),
            [hotkeys_title, toggle_hk_lbl, cycle_hk_lbl, style_hk_lbl],
        );

        // 5. Ping probe target & Desktop Clock options (compact single card)
        let ping_cfg = alcor.ping.clone();
        let ping_modes = ["gateway", "223.5.5.5", "1.1.1.1", "8.8.8.8", "custom"];
        let ping_labels = vec![
            label("components.alcor.ping.targetGateway"),
            "223.5.5.5 (AliDNS)".to_owned(),
            "1.1.1.1 (Cloudflare)".to_owned(),
            "8.8.8.8 (Google)".to_owned(),
            label("components.alcor.ping.targetCustom"),
        ];
        let ping_sel = ping_modes
            .iter()
            .position(|m| *m == ping_cfg.mode.as_str())
            .or(Some(0));
        let ping_select = self.select(
            "alcor-ping-target-select",
            label("components.alcor.ping.targetLabel"),
            ping_labels,
            ping_sel,
            false,
            move |this, idx, window, cx| {
                let next = ping_modes[idx].to_owned();
                this.send_alcor_update(|a| a.ping.mode = next, window, cx);
            },
            cx,
        );
        let clock_sec_cb = self.alcor_check_item(
            "alcor-desk-clock-seconds",
            label("components.alcor.clock.showSeconds"),
            alcor.desktop_clock_show_seconds,
            desk_off,
            |a, v| a.desktop_clock_show_seconds = v,
            cx,
        );
        let ping_title = label("components.alcor.ping.title");
        let ping_desc = label("components.alcor.ping.desc");
        let mut ping_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("components.alcor.ping.targetLabel")),
                    )
                    .child(ping_select),
            );
        if ping_cfg.mode == "custom" {
            let input_ent = self.alcor_ping_host_input(&ping_cfg.custom_host, window, cx);
            ping_row = ping_row.child(
                div()
                    .w(px(200.))
                    .child(self.text_field(
                        &input_ent,
                        widgets::input(&input_ent),
                        Field::Boxed,
                        label("components.alcor.ping.customPlaceholder").into(),
                        true,
                        window,
                        cx,
                    )),
            );
        }
        ping_row = ping_row.child(clock_sec_cb);
        let ping_clock_card = SectionCard::new(
            self.setting_card(
                "alcor-ping-clock-card",
                self.glyph("NetworkIcon"),
                ping_title.clone(),
                Some(ping_desc.clone().into_any_element()),
                None,
                Vec::new(),
                Some(ping_row.into_any_element()),
            ),
            [
                ping_title,
                ping_desc,
                "Ping".into(),
                label("components.alcor.ping.targetGateway"),
                label("components.alcor.ping.targetCustom"),
                label("components.metric.clock.name"),
                label("components.alcor.clock.showSeconds"),
            ],
        );

        // Unified order: Style -> Presets -> Canvas -> Appearance -> Ping & Clock -> Popup -> Hotkeys
        vec![
            mode_card,
            presets_card,
            designer_card,
            appearance_card,
            ping_clock_card,
            desk_toast_card,
            hk_card,
        ]
    }

    fn alcor_ping_host_input(
        &mut self,
        current: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let key = "alcor-ping-custom-host".to_owned();
        if let Some(existing) = self.overlay.inputs.get(&key).cloned() {
            let focused = existing.read(cx).focus_handle(cx).is_focused(window);
            if !focused && existing.read(cx).value().as_ref() != current {
                let next = current.to_owned();
                existing.update(cx, |s, cx| s.set_value(next, window, cx));
            }
            return existing;
        }
        let init = current.to_owned();
        let ent = cx.new(|cx| InputState::new(window, cx).default_value(init));
        let weak = ent.downgrade();
        self.overlay.input_subscriptions.push(cx.subscribe_in(
            &ent,
            window,
            move |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    if let Some(e) = weak.upgrade() {
                        let val = e.read(cx).value().trim().to_owned();
                        if val != this.held.settings.alcor.ping.custom_host {
                            this.send_alcor_update(|a| a.ping.custom_host = val, window, cx);
                        }
                    }
                }
                _ => {}
            },
        ));
        self.overlay.inputs.insert(key, ent.clone());
        ent
    }

    /// Live ordering preview strip for Taskbar Monitor readings.
    pub(super) fn alcor_order_preview_bar(
        &self,
        monitor: Monitor,
        _kind_keys: &[String],
        chosen: &[Reading],
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.nav.palette;
        let reset_btn = self
            .btn_small(
                "alcor-order-reset-tb",
                label("components.alcor.order.resetOrder"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.arrange_readings(monitor, Vec::new(), window, cx);
            }))
            .into_any_element();

        let items: Vec<String> = chosen
            .iter()
            .map(|r| label(&format!("components.metric.{}.name", metric_key(r.metric))))
            .collect();
        let chips = if items.is_empty() {
            vec![
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("components.alcor.order.empty"))
                    .into_any_element(),
            ]
        } else {
            items
                .into_iter()
                .enumerate()
                .map(|(i, name)| {
                    div()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(p.accent.opacity(0.12))
                        .text_size(theme::font(11.5))
                        .text_color(p.ink)
                        .child(format!("{}. {name}", i + 1))
                        .into_any_element()
                })
                .collect()
        };
        div()
            .p(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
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
                            .text_size(theme::font(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.muted)
                            .child(label("components.alcor.order.taskbarPreview")),
                    )
                    .child(reset_btn),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .children(chips),
            )
            .into_any_element()
    }

    pub(in crate::frontend) fn popup_position_select(
        &self,
        id: &'static str,
        current: PopupPosition,
        disabled: bool,
        apply: fn(&mut AlcorSettings, PopupPosition),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let opts = PopupPosition::ALL;
        let labels = vec![
            label("components.alcor.popup.posTopCenter"),
            label("components.alcor.popup.posTopLeft"),
            label("components.alcor.popup.posTopRight"),
            label("components.alcor.popup.posBottomCenter"),
            label("components.alcor.popup.posBottomLeft"),
            label("components.alcor.popup.posBottomRight"),
        ];
        let sel = opts.iter().position(|p| *p == current).or(Some(0));
        self.select(
            id,
            label("components.alcor.popup.posLabel"),
            labels,
            sel,
            disabled,
            move |this, idx, window, cx| {
                let pos = opts[idx];
                this.send_alcor_update(|a| apply(a, pos), window, cx);
            },
            cx,
        )
    }

    pub(in crate::frontend) fn popup_duration_select(
        &self,
        id: &'static str,
        current_ms: u32,
        disabled: bool,
        apply: fn(&mut AlcorSettings, u32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = current_ms.clamp(500, 5000);
        let secs = (cur as f32 / 1000.0).clamp(0.5, 5.0);
        self.slider_ex(
            id,
            secs,
            0.5,
            5.0,
            0.1,
            136.0,
            48.0,
            crate::frontend::widgets::SliderInputMode::Standard,
            format!("{secs:.1} s"),
            disabled,
            move |this, val, _, _| {
                let ms = (val * 1000.0).round().clamp(500.0, 5000.0) as u32;
                apply(&mut this.held.settings.settings.alcor, ms);
            },
            move |this, val, window, cx| {
                let ms = (val * 1000.0).round().clamp(500.0, 5000.0) as u32;
                this.send_alcor_update(|a| apply(a, ms), window, cx);
            },
            cx,
        )
    }

    /// Universal floating notification card: position + duration slider + `Hide in fullscreen`
    /// + optional click-to-reveal selector (only for file-producing modules: Replay & Screenshot).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::frontend) fn alcor_popup_card(
        &self,
        id: &'static str,
        position: PopupPosition,
        duration_ms: u32,
        suppress_fullscreen: bool,
        click_mode: Option<ToastClickMode>,
        disabled: bool,
        apply_pos: fn(&mut AlcorSettings, PopupPosition),
        apply_dur: fn(&mut AlcorSettings, u32),
        apply_fs: fn(&mut AlcorSettings, bool),
        apply_click: fn(&mut AlcorSettings, ToastClickMode),
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let pos_id: &'static str = match id {
            "alcor-desk-toast" => "alcor-desk-toast-pos",
            "alcor-replay-toast" => "alcor-replay-toast-pos",
            "alcor-lockkeys-toast" => "alcor-lockkeys-toast-pos",
            "alcor-hwalert-toast" => "alcor-hwalert-toast-pos",
            "alcor-power-drain-toast" => "alcor-power-drain-toast-pos",
            _ => "alcor-shot-toast-pos",
        };
        let dur_id: &'static str = match id {
            "alcor-desk-toast" => "alcor-desk-toast-dur",
            "alcor-replay-toast" => "alcor-replay-toast-dur",
            "alcor-lockkeys-toast" => "alcor-lockkeys-toast-dur",
            "alcor-hwalert-toast" => "alcor-hwalert-toast-dur",
            "alcor-power-drain-toast" => "alcor-power-drain-toast-dur",
            _ => "alcor-shot-toast-dur",
        };
        let fs_id: &'static str = match id {
            "alcor-desk-toast" => "alcor-desk-toast-fs",
            "alcor-replay-toast" => "alcor-replay-toast-fs",
            "alcor-lockkeys-toast" => "alcor-lockkeys-toast-fs",
            "alcor-hwalert-toast" => "alcor-hwalert-toast-fs",
            "alcor-power-drain-toast" => "alcor-power-drain-toast-fs",
            _ => "alcor-shot-toast-fs",
        };
        let pos_ctrl = self.popup_position_select(pos_id, position, disabled, apply_pos, cx);
        let dur_ctrl = self.popup_duration_select(dur_id, duration_ms, disabled, apply_dur, cx);
        let fs_lbl = label("components.alcor.popup.suppressFullscreen");
        let fs_ctrl = self.alcor_check_item(
            fs_id,
            fs_lbl.clone(),
            suppress_fullscreen,
            disabled,
            apply_fs,
            cx,
        );

        let title = label("components.alcor.popup.title");
        let desc = if click_mode.is_some() {
            label("components.alcor.popup.descWithClick")
        } else {
            label("components.alcor.popup.desc")
        };

        let p = self.nav.palette;
        let inline_field = |field_label: String, ctrl: AnyElement| -> AnyElement {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(field_label),
                )
                .child(ctrl)
                .into_any_element()
        };

        let mut rows = vec![
            inline_field(label("components.alcor.popup.posLabel"), pos_ctrl),
            inline_field(label("components.alcor.lockkeys.duration"), dur_ctrl),
            fs_ctrl,
        ];
        let mut terms = vec![
            title.clone(),
            desc.clone(),
            label("components.alcor.popup.posLabel"),
            label("components.alcor.lockkeys.duration"),
            fs_lbl,
        ];
        if let Some(mode) = click_mode {
            let click_opts = [
                ToastClickMode::Off,
                ToastClickMode::DesktopOnly,
                ToastClickMode::Always,
            ];
            let click_labels = vec![
                label("components.alcor.toastClick.off"),
                label("components.alcor.toastClick.desktopOnly"),
                label("components.alcor.toastClick.always"),
            ];
            let sel = click_opts.iter().position(|m| *m == mode).or(Some(0));
            let click_id: &'static str = if id == "alcor-replay-toast" {
                "alcor-replay-toast-click"
            } else {
                "alcor-shot-toast-click"
            };
            terms.push(label("components.alcor.toastClick.title"));
            terms.extend(click_labels.clone());
            rows.push(inline_field(
                label("components.alcor.toastClick.title"),
                self.select(
                    click_id,
                    label("components.alcor.toastClick.title"),
                    click_labels,
                    sel,
                    disabled,
                    move |this, idx, window, cx| {
                        let next = click_opts[idx];
                        this.send_alcor_update(|a| apply_click(a, next), window, cx);
                    },
                    cx,
                ),
            ));
        }

        SectionCard::new(
            self.setting_card(
                id,
                self.glyph("BellIcon"),
                title,
                Some(desc.into_any_element()),
                None,
                Vec::new(),
                Some(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(14.))
                        .gap_y(px(8.))
                        .children(rows)
                        .into_any_element(),
                ),
            ),
            terms,
        )
        .disabled(disabled)
    }

    /// Reusable spacious checkbox row with title + clear plain-language description.
    fn alcor_desc_check_row(
        &self,
        id: &'static str,
        title: String,
        desc: String,
        checked: bool,
        disabled: bool,
        apply: fn(&mut AlcorSettings, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.nav.palette;
        Button::new(SharedString::from(id))
            .w_full()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(7.))
            .flex()
            .items_start()
            .justify_start()
            .gap(px(12.))
            .when(disabled, |b| b.opacity(0.55))
            .role(Role::CheckBox)
            .aria_toggled(if checked { Toggled::True } else { Toggled::False })
            .when(!disabled, |b| {
                b.hover(move |s| s.bg(p.hover))
                    .active(move |s| s.bg(p.press))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.send_alcor_update(|a| apply(a, !checked), window, cx);
                    }))
            })
            .child(div().pt(px(2.)).child(self.check_box(checked, disabled)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(theme::font(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if disabled { p.muted } else { p.ink })
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .line_height(px(17.))
                            .text_color(p.muted)
                            .child(desc),
                    ),
            )
            .into_any_element()
    }

    /// Taskbar Monitor mouse interaction controls (spacious layout with clear plain-language explanations).
    pub(super) fn alcor_taskbar_interaction_cards(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let alcor = self.held.settings.alcor.clone();
        let disabled = !self.held.settings.taskbar_monitor.enabled;
        let title = label("components.alcor.interaction.title");
        vec![
            SectionCard::new(
                self.setting_card(
                    "alcor-tb-interactions",
                    self.glyph("PointerIcon"),
                    title.clone(),
                    Some(label("components.alcor.interaction.desc").into_any_element()),
                    None,
                    Vec::new(),
                    Some(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(self.alcor_desc_check_row(
                                "alcor-tb-disable-hover",
                                label("components.alcor.interaction.disableHover"),
                                label("components.alcor.interaction.disableHoverDesc"),
                                alcor.taskbar_disable_hover_panel,
                                disabled,
                                |a, v| a.taskbar_disable_hover_panel = v,
                                cx,
                            ))
                            .child(self.alcor_desc_check_row(
                                "alcor-tb-disable-left",
                                label("components.alcor.interaction.disableLeft"),
                                label("components.alcor.interaction.disableLeftDesc"),
                                alcor.taskbar_disable_left_click,
                                disabled,
                                |a, v| a.taskbar_disable_left_click = v,
                                cx,
                            ))
                            .child(self.alcor_desc_check_row(
                                "alcor-tb-disable-right",
                                label("components.alcor.interaction.disableRight"),
                                label("components.alcor.interaction.disableRightDesc"),
                                alcor.taskbar_disable_right_click,
                                disabled,
                                |a, v| a.taskbar_disable_right_click = v,
                                cx,
                            ))
                            .into_any_element(),
                    ),
                ),
                [title],
            )
            .disabled(disabled),
        ]
    }

    /// Streamlined Taskbar Media Player cards (6 clean grouped cards, 100% features preserved).
    pub(super) fn alcor_media_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        use crate::settings::TaskbarPlace;
        let m = self.held.settings.alcor.media.clone();

        let place_title = label("components.alcor.media.placeTitle");
        let place_desc = label("components.alcor.media.placeDesc");
        let place_seg = self.segments_disabled(
            "setting-mediaPlace",
            [
                ("start", TaskbarPlace::Start),
                ("tray", TaskbarPlace::Tray),
            ]
            .iter()
            .map(|&(name, place_val)| {
                (
                    label(&format!("components.taskbar.place.{name}")),
                    None,
                    FrontendAction::SetAlcorMediaPlace(place_val),
                    m.place == place_val,
                )
            })
            .collect(),
            !m.enabled,
            cx,
        );
        let reach = m
            .enabled
            .then(crate::shell::alcor_media_widget::offset_reach)
            .flatten();
        let side = reach.map_or(m.place, |r| r.side);
        let offset = m.offsets.of(m.place);
        let most = reach.map_or(600u16.max(offset), |r| r.most.max(offset).max(1));
        let offset_title = label("components.taskbar.offset.title");
        let offset_desc = label(match side {
            TaskbarPlace::Tray => "components.alcor.media.offsetTrayDesc",
            TaskbarPlace::Start => "components.alcor.media.offsetStartDesc",
        });
        let offset_unit = label("components.taskbar.offset.unit");
        const MEDIA_SLIDER_TRACK_W: f32 = 260.0;
        let offset_slider = self.slider_ex(
            "alcor-media-offset",
            f32::from(offset.min(most)),
            0.0,
            f32::from(most),
            1.0,
            MEDIA_SLIDER_TRACK_W,
            68.0,
            crate::frontend::widgets::SliderInputMode::Standard,
            format!("{offset} {offset_unit}"),
            !m.enabled,
            move |this, val, _window, cx| {
                let px_off = val
                    .round()
                    .clamp(0.0, f32::from(crate::settings::MAX_TASKBAR_OFFSET))
                    as u16;
                let s = this.held.settings.alcor.media.place;
                this.held.settings.settings.alcor.media.offsets =
                    this.held.settings.settings.alcor.media.offsets.with(s, px_off);
                alcor_runtime::preview_media_settings(
                    this.held.settings.settings.alcor.media.clone(),
                );
                cx.notify();
            },
            move |this, val, window, cx| {
                let px_off = val
                    .round()
                    .clamp(0.0, f32::from(crate::settings::MAX_TASKBAR_OFFSET))
                    as u16;
                let s = this.held.settings.alcor.media.place;
                this.send_alcor_update(
                    move |a| a.media.offsets = a.media.offsets.with(s, px_off),
                    window,
                    cx,
                );
            },
            cx,
        );
        let p = self.nav.palette;
        // Mark the farthest offset where the full (unshrunk) player still fits,
        // matching Taskbar Monitor's offset tick directly under the slider track.
        let offset_tick = reach
            .and_then(|r| r.whole)
            .filter(|&whole| whole < most)
            .map(|whole| {
                let x = (MEDIA_SLIDER_TRACK_W * (f32::from(whole) / f32::from(most)))
                    .clamp(0.0, MEDIA_SLIDER_TRACK_W);
                div()
                    .absolute()
                    .left(px(x - 1.))
                    .top(px(21.))
                    .w(px(2.))
                    .h(px(5.))
                    .rounded(px(1.))
                    .bg(p.faint)
            });
        let offset_caption = match reach {
            None => label("components.alcor.media.offsetUnknown"),
            Some(r) => match r.whole.filter(|&whole| offset <= whole) {
                Some(whole) if whole == offset => label("components.alcor.media.offsetFarthest"),
                Some(whole) => {
                    let rem = u64::from(whole - offset);
                    match side {
                        TaskbarPlace::Tray => tr!("components.alcor.media.offsetRoomLeft", count = rem),
                        TaskbarPlace::Start => {
                            tr!("components.alcor.media.offsetRoomRight", count = rem)
                        }
                    }
                }
                None => label("components.alcor.media.offsetShrunk"),
            },
        };
        let offset_reset = self
            .btn(
                "alcor-media-offset-reset",
                label("components.taskbar.offset.reset"),
                None,
                Tone::Plain,
            )
            .inert(!m.enabled || offset == 0)
            .on_click(cx.listener(|this, _, window, cx| {
                let s = this.held.settings.alcor.media.place;
                this.send_alcor_update(
                    move |a| a.media.offsets = a.media.offsets.with(s, 0),
                    window,
                    cx,
                );
            }));
        let offset_body = div()
            .flex()
            .flex_col()
            .pt(px(12.))
            .border_t_1()
            .border_color(p.stroke)
            .child(div().text_size(theme::font(14.)).child(offset_title.clone()))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(offset_desc.clone()),
            )
            .child(
                div()
                    .mt(px(10.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(offset_slider)
                            .children(offset_tick),
                    )
                    .child(offset_reset),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(offset_caption),
            )
            .into_any_element();
        let place_card = SectionCard::new(
            self.setting_card(
                "alcor-media-place-card",
                self.glyph("ColumnsIcon"),
                place_title.clone(),
                Some(place_desc.clone().into_any_element()),
                None,
                vec![place_seg],
                Some(offset_body),
            ),
            [
                place_title,
                place_desc,
                offset_title,
                offset_desc,
                label("components.taskbar.place.start"),
                label("components.taskbar.place.tray"),
            ],
        )
        .disabled(!m.enabled);

        // Secondary display selector for Taskbar Media Player (Rule 1 coupling enforced automatically)
        let media_disp_choices = super::display_choices(&m.display, true);
        let media_disp_sel = media_disp_choices
            .iter()
            .position(|(k, _)| *k == m.display)
            .or(Some(0));
        let media_disp_keys: Vec<String> = media_disp_choices.iter().map(|(k, _)| k.clone()).collect();
        let media_disp_select = self.select(
            "alcor-media-display",
            label("components.taskbar.display.title"),
            media_disp_choices.into_iter().map(|(_, n)| n).collect(),
            media_disp_sel,
            !m.enabled,
            move |this, idx, window, cx| {
                if let Some(key) = media_disp_keys.get(idx).cloned() {
                    this.send_alcor_update(|a| a.media.display = key, window, cx);
                }
            },
            cx,
        );
        let disp_card = self
            .setting_text(
                "alcor-media-display-card",
                "DisplayIcon",
                "components.taskbar.display.title",
                "components.alcor.media.displayDesc",
                vec![media_disp_select],
            )
            .disabled(!m.enabled);

        let hover_off = !m.enabled || m.disable_hover_flyout;

        vec![
            self.alcor_toggle_card(
                "alcor-media-enabled",
                "PlayIcon",
                label("components.alcor.media.title"),
                None,
                m.enabled,
                false,
                |a, v| a.media.enabled = v,
                window,
                cx,
            ),
            place_card,
            disp_card,
            self.alcor_checkbox_card(
                "alcor-media-bar-items",
                "AppsIcon",
                label("components.alcor.media.taskbarShow"),
                None,
                Vec::new(),
                vec![
                    self.alcor_check_item(
                        "alcor-media-artwork",
                        label("components.alcor.media.artwork"),
                        m.show_artwork,
                        !m.enabled,
                        |a, v| a.media.show_artwork = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-title",
                        label("components.alcor.media.songTitle"),
                        m.show_title,
                        !m.enabled,
                        |a, v| a.media.show_title = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-artist",
                        label("components.alcor.media.artist"),
                        m.show_artist,
                        !m.enabled,
                        |a, v| a.media.show_artist = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-controls",
                        label("components.alcor.media.controls"),
                        m.controls_enabled,
                        !m.enabled,
                        |a, v| a.media.controls_enabled = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-prevnext",
                        label("components.alcor.media.prevNext"),
                        m.show_prev_next,
                        !m.enabled || !m.controls_enabled,
                        |a, v| a.media.show_prev_next = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-pause-overlay",
                        label("components.alcor.media.pauseDim"),
                        m.show_pause_overlay,
                        !m.enabled || !m.show_artwork,
                        |a, v| a.media.show_pause_overlay = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-hide-idle",
                        label("components.alcor.media.hideIdle"),
                        m.hide_when_idle,
                        !m.enabled,
                        |a, v| a.media.hide_when_idle = v,
                        cx,
                    ),
                ],
            )
            .disabled(!m.enabled),
            self.alcor_checkbox_card(
                "alcor-media-flyout-items",
                "PanelIcon",
                label("components.alcor.media.flyoutContent"),
                None,
                Vec::new(),
                vec![
                    self.alcor_check_item(
                        "alcor-media-seekbar",
                        label("components.alcor.media.seekbar"),
                        m.seekbar_enabled,
                        hover_off,
                        |a, v| a.media.seekbar_enabled = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-repeat",
                        label("components.alcor.media.repeat"),
                        m.repeat_enabled,
                        hover_off,
                        |a, v| a.media.repeat_enabled = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-shuffle",
                        label("components.alcor.media.shuffle"),
                        m.shuffle_enabled,
                        hover_off,
                        |a, v| a.media.shuffle_enabled = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-player-info",
                        label("components.alcor.media.sourceTag"),
                        m.player_info_enabled,
                        hover_off,
                        |a, v| a.media.player_info_enabled = v,
                        cx,
                    ),
                ],
            )
            .disabled(hover_off),
            SectionCard::new(
                self.setting_card(
                    "alcor-media-interactions",
                    self.glyph("PointerIcon"),
                    label("components.alcor.interaction.title"),
                    Some(label("components.alcor.interaction.mediaDesc").into_any_element()),
                    None,
                    Vec::new(),
                    Some(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(self.alcor_desc_check_row(
                                "alcor-media-disable-hover",
                                label("components.alcor.interaction.disableHover"),
                                label("components.alcor.interaction.mediaDisableHoverDesc"),
                                m.disable_hover_flyout,
                                !m.enabled,
                                |a, v| a.media.disable_hover_flyout = v,
                                cx,
                            ))
                            .child(self.alcor_desc_check_row(
                                "alcor-media-disable-left",
                                label("components.alcor.interaction.disableLeftMedia"),
                                label("components.alcor.interaction.mediaDisableLeftDesc"),
                                m.disable_left_click_switch,
                                !m.enabled,
                                |a, v| a.media.disable_left_click_switch = v,
                                cx,
                            ))
                            .child(self.alcor_desc_check_row(
                                "alcor-media-disable-right",
                                label("components.alcor.interaction.disableRight"),
                                label("components.alcor.interaction.mediaDisableRightDesc"),
                                m.disable_right_click_panel,
                                !m.enabled,
                                |a, v| a.media.disable_right_click_panel = v,
                                cx,
                            ))
                            .into_any_element(),
                    ),
                ),
                [
                    label("components.alcor.interaction.title"),
                    label("components.alcor.interaction.disableHover"),
                    label("components.alcor.interaction.disableLeftMedia"),
                    label("components.alcor.interaction.disableRight"),
                ],
            )
            .disabled(!m.enabled),
        ]
    }

    /// Streamlined Lock Keys cards (unified `提示弹窗` standard; redundant acrylic checkbox removed).
    pub(super) fn alcor_lock_keys_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let lk = self.held.settings.alcor.lock_keys.clone();
        vec![
            self.alcor_toggle_card(
                "alcor-lockkeys-enabled",
                "LockIcon",
                label("components.alcor.lockkeys.title"),
                Some(label("components.alcor.lockkeys.desc")),
                lk.enabled,
                false,
                |a, v| a.lock_keys.enabled = v,
                window,
                cx,
            ),
            self.alcor_popup_card(
                "alcor-lockkeys-toast",
                lk.position,
                lk.duration_ms,
                lk.suppress_in_fullscreen,
                None,
                !lk.enabled,
                |a, pos| a.lock_keys.position = pos,
                |a, ms| a.lock_keys.duration_ms = ms,
                |a, fs| a.lock_keys.suppress_in_fullscreen = fs,
                |_, _| {},
                cx,
            ),
        ]
    }

    /// Recording & Instant Replay cards (unified hardware encoder dual fan-out).
    pub(super) fn alcor_replay_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let rep = self.held.settings.alcor.replay.clone();
        let admission = alcor_runtime::probe_replay_admission_cached(false);
        let is_active = alcor_runtime::is_replay_active();
        let is_saving_replay = alcor_runtime::is_saving_replay();
        let is_recording = alcor_runtime::is_recording();
        let is_rec_paused = alcor_runtime::is_record_paused();
        let is_saving_record = alcor_runtime::is_saving_record();
        let countdown_secs = alcor_runtime::record_countdown_remaining();
        let is_counting_down = countdown_secs > 0;
        let rec_progress = alcor_runtime::record_progress();

        let (hw_supported, encoder_desc) = match &admission {
            AdmissionResult::Supported {
                target,
                backend_label,
                ..
            } => (true, format!("{} ({})", target.adapter_name, backend_label)),
            AdmissionResult::Unsupported {
                adapter_name,
                reason,
            } => (
                false,
                tr!(
                    "components.alcor.replay.unsupportedDetail",
                    adapter = adapter_name,
                    reason = reason
                ),
            ),
        };
        let replay_off = !hw_supported;
        let params_locked = replay_off || is_recording || is_saving_record || is_counting_down;
        let p = self.nav.palette;

        // ── Card 1: Screen Recording ─────────────────────────────────────────
        let (rec_pill_text, rec_pill_tone) = if !hw_supported {
            (label("components.alcor.replay.unsupported"), "bad")
        } else if is_saving_record {
            (label("components.alcor.record.saving"), "info")
        } else if is_counting_down {
            (
                tr!("components.alcor.record.countingDown", secs = countdown_secs),
                "info",
            )
        } else if is_rec_paused {
            let secs = rec_progress.map(|(s, _)| s).unwrap_or(0);
            (
                format!(
                    "{} {:02}:{:02}",
                    label("components.alcor.record.paused"),
                    secs / 60,
                    secs % 60
                ),
                "warn",
            )
        } else if is_recording {
            let (secs, bytes) = rec_progress.unwrap_or((0, 0));
            let size_txt = if bytes >= 1024 * 1024 * 1024 {
                format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
            } else {
                format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
            };
            (
                format!(
                    "{} {:02}:{:02} {size_txt}",
                    label("components.alcor.record.recording"),
                    secs / 60,
                    secs % 60
                ),
                "ok",
            )
        } else {
            (label("components.alcor.replay.ready"), "neutral")
        };

        let rec_toggle_btn = self
            .btn(
                "alcor-record-toggle-btn",
                if is_recording {
                    label("components.alcor.record.stop")
                } else if is_counting_down {
                    label("components.alcor.record.cancelCountdown")
                } else {
                    label("components.alcor.record.start")
                },
                None,
                if is_recording {
                    Tone::Danger
                } else if is_counting_down {
                    Tone::Plain
                } else {
                    Tone::Accent
                },
            )
            .min_w(px(88.))
            .inert_dimmed(!hw_supported || is_saving_record)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorToggleRecord,
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();

        let rec_pause_btn = self
            .btn(
                "alcor-record-pause-btn",
                if is_rec_paused {
                    label("components.alcor.record.resume")
                } else {
                    label("components.alcor.record.pause")
                },
                None,
                Tone::Plain,
            )
            .min_w(px(88.))
            .inert_dimmed(!is_recording || is_saving_record)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorToggleRecordPause,
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();

        let countdown_lbl = label("components.alcor.record.countdown");
        let countdown_cb = self.alcor_check_item(
            "alcor-record-countdown",
            countdown_lbl.clone(),
            rep.record_countdown,
            replay_off || is_counting_down,
            |a, v| a.replay.record_countdown = v,
            cx,
        );
        let indicator_lbl = label("components.alcor.record.indicator");
        let indicator_cb = self.alcor_check_item(
            "alcor-record-indicator",
            indicator_lbl.clone(),
            rep.record_indicator,
            replay_off,
            |a, v| a.replay.record_indicator = v,
            cx,
        );
        let corner_opts: &[(PopupPosition, &str)] = &[
            (PopupPosition::TopLeft, "components.alcor.popup.posTopLeft"),
            (PopupPosition::TopRight, "components.alcor.popup.posTopRight"),
            (PopupPosition::BottomLeft, "components.alcor.popup.posBottomLeft"),
            (PopupPosition::BottomRight, "components.alcor.popup.posBottomRight"),
        ];
        let corner_labels: Vec<String> = corner_opts.iter().map(|(_, k)| label(k)).collect();
        let corner_sel = corner_opts
            .iter()
            .position(|(pos, _)| *pos == rep.record_indicator_position)
            .or(Some(1));
        let corner_ctrl = self.select(
            "alcor-record-indicator-pos",
            label("components.alcor.record.indicatorPos"),
            corner_labels,
            corner_sel,
            replay_off || !rep.record_indicator,
            move |this, idx, window, cx| {
                if let Some((pos, _)) = corner_opts.get(idx).copied() {
                    this.send_alcor_update(|a| a.replay.record_indicator_position = pos, window, cx);
                }
            },
            cx,
        );
        let rec_sub_row = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(countdown_cb)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(indicator_cb)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(label("components.alcor.record.indicatorPos")),
                            )
                            .child(corner_ctrl),
                    ),
            )
            .into_any_element();

        let rec_title = label("components.alcor.record.title");
        let rec_desc = if hw_supported {
            label("components.alcor.record.desc")
        } else {
            encoder_desc.clone()
        };
        let record_card = SectionCard::new(
            self.setting_card(
                "alcor-record-status",
                self.glyph("PlayIcon"),
                rec_title.clone(),
                Some(rec_desc.clone().into_any_element()),
                None,
                vec![
                    self.state_pill(rec_pill_text, rec_pill_tone),
                    rec_toggle_btn,
                    rec_pause_btn,
                ],
                Some(rec_sub_row),
            ),
            [rec_title, rec_desc, countdown_lbl, indicator_lbl],
        )
        .disabled(replay_off);

        // ── Card 2: Instant Replay ───────────────────────────────────────────
        let (pill_text, pill_tone) = if !hw_supported {
            (label("components.alcor.replay.unsupported"), "bad")
        } else if is_saving_replay {
            (label("components.alcor.replay.saving"), "info")
        } else if is_active {
            (label("components.alcor.replay.running"), "ok")
        } else {
            (label("components.alcor.replay.ready"), "neutral")
        };

        let toggle_btn = self
            .btn(
                "alcor-replay-toggle-btn",
                if is_active {
                    label("components.alcor.replay.stop")
                } else {
                    label("components.alcor.replay.start")
                },
                None,
                if is_active {
                    Tone::Danger
                } else {
                    Tone::Accent
                },
            )
            .min_w(px(88.))
            .inert_dimmed(!hw_supported)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorToggleReplay,
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();

        let save_btn = self
            .btn(
                "alcor-replay-save-btn",
                if is_saving_replay {
                    label("components.alcor.replay.saving")
                } else {
                    label("components.alcor.replay.save")
                },
                None,
                Tone::Plain,
            )
            .min_w(px(88.))
            .inert_dimmed(!is_active || is_saving_replay)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorSaveReplay,
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();

        let replay_title = label("components.alcor.replay.title");
        let status_card = SectionCard::new(
            self.setting(
                "alcor-replay-status",
                self.glyph("ChartIcon"),
                replay_title.clone(),
                Some(encoder_desc.clone().into_any_element()),
                None,
                vec![self.state_pill(pill_text, pill_tone), toggle_btn, save_btn],
            ),
            [replay_title, encoder_desc],
        );

        let auto_game_title = label("components.alcor.replay.autoGameTitle");
        let auto_game_desc = label("components.alcor.replay.autoGameDesc");
        let auto_game_rules_btn = self
            .btn_small(
                "alcor-replay-game-rules",
                label("settings.gameRules.editBtn"),
                Some("FilterIcon"),
                Tone::Plain,
            )
            .inert_dimmed(replay_off)
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_dialog("gameRules", json!({}), window, cx);
            }))
            .into_any_element();
        let auto_game_toggle = self.toggle(
            "alcor-replay-auto-game",
            auto_game_title.clone(),
            rep.auto_with_game,
            replay_off,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.replay.auto_with_game = v, window, cx);
            },
            window,
            cx,
        );
        let auto_game_card = SectionCard::new(
            self.setting(
                "alcor-replay-auto-game-card",
                self.glyph("FilterIcon"),
                auto_game_title.clone(),
                Some(auto_game_desc.clone().into_any_element()),
                None,
                vec![auto_game_rules_btn, auto_game_toggle],
            ),
            [auto_game_title, auto_game_desc],
        )
        .disabled(replay_off);

        let res_keys: &[&str] = &["native", "2160p", "1440p", "1080p", "720p"];
        let res_labels = vec![
            label("components.alcor.replay.resNative"),
            "4K (2160p)".to_string(),
            "2K (1440p)".to_string(),
            "1080p".to_string(),
            "720p".to_string(),
        ];
        let res_sel = res_keys
            .iter()
            .position(|k| *k == rep.resolution.as_str())
            .or(Some(0));
        let res_lbl = label("components.alcor.replay.resolution");
        let res_ctrl = self.select(
            "alcor-replay-res",
            res_lbl.clone(),
            res_labels,
            res_sel,
            params_locked,
            move |this, idx, window, cx| {
                let r = res_keys[idx].to_string();
                this.send_alcor_update(|a| a.replay.resolution = r, window, cx);
            },
            cx,
        );
        let fps_opts: &[(u32, &str)] = &[(30, "30 FPS"), (60, "60 FPS"), (120, "120 FPS")];
        let fps_sel = fps_opts.iter().position(|(v, _)| *v == rep.fps).or(Some(1));
        let fps_ctrl = self.select(
            "alcor-replay-fps",
            label("components.alcor.replay.fps"),
            fps_opts.iter().map(|(_, l)| (*l).to_string()).collect(),
            fps_sel,
            params_locked,
            move |this, idx, window, cx| {
                let f = fps_opts[idx].0;
                this.send_alcor_update(|a| a.replay.fps = f, window, cx);
            },
            cx,
        );
        let res_enum = match rep.resolution.as_str() {
            "2160p" => ReplayResolution::Uhd2160,
            "1440p" => ReplayResolution::Qhd1440,
            "1080p" => ReplayResolution::Fhd1080,
            "720p" => ReplayResolution::Hd720,
            _ => ReplayResolution::Native,
        };
        let hdr_enum = match rep.hdr_mode.as_str() {
            "native10BitPq" => HdrMode::Native10BitPq,
            _ => HdrMode::AutoToneMapSdr,
        };
        let native_h = primary_monitor_height();
        let rec_height = res_enum
            .max_height()
            .map(|cap| cap.min(native_h))
            .unwrap_or(native_h);
        let rec_mbps =
            recommended_bitrate_mbps(rec_height, rep.fps, hdr_enum == HdrMode::Native10BitPq);
        let eff_mbps =
            resolve_effective_bitrate_mbps(rep.bitrate_mbps, res_enum, None, rep.fps, hdr_enum);

        let br_lbl = label("components.alcor.replay.bitrate");
        let is_rec_br = rep.bitrate_mbps == 0 || rep.bitrate_mbps == rec_mbps;
        let br_slider_val = (eff_mbps.clamp(6, 120)) as f32;
        let br_val_text = format!("{eff_mbps} Mbps");
        let br_slider = self.slider_ex(
            "alcor-replay-bitrate-slider",
            br_slider_val,
            6.0,
            120.0,
            2.0,
            170.0,
            72.0,
            crate::frontend::widgets::SliderInputMode::Standard,
            br_val_text,
            params_locked,
            |this, val, _, _| {
                let mbps = (val.round() as u32).clamp(6, 120);
                this.held.settings.settings.alcor.replay.bitrate_mbps = mbps;
            },
            |this, val, window, cx| {
                let mbps = (val.round() as u32).clamp(6, 120);
                this.send_alcor_update(|a| a.replay.bitrate_mbps = mbps, window, cx);
            },
            cx,
        );
        let br_rec_btn = self
            .btn_small(
                "alcor-replay-br-rec",
                label("components.alcor.replay.recommendedBtn"),
                None,
                Tone::Plain,
            )
            .inert_dimmed(params_locked || is_rec_br)
            .on_click(cx.listener(|this, _, window, cx| {
                this.send_alcor_update(|a| a.replay.bitrate_mbps = 0, window, cx);
            }))
            .into_any_element();
        let _apply_lbl = label("components.alcor.replay.apply");
        let quality_ctrls = vec![res_ctrl, fps_ctrl];

        // Target display (Primary default + connected physical monitors; NO foregroundWindow).
        let rep_displays = alcor_screenshot::list_connected_displays_cached();
        let mut rep_mon_keys: Vec<String> = vec!["primary".into()];
        let mut rep_mon_labels: Vec<String> = vec![label("components.alcor.record.monPrimary")];
        for (idx, disp) in rep_displays.iter().enumerate() {
            let key = format!("device:{}", disp.device_name);
            let name = if disp.primary {
                tr!(
                    "components.alcor.screenshot.monDisplayPrimary",
                    index = idx + 1,
                    width = disp.width(),
                    height = disp.height()
                )
            } else {
                tr!(
                    "components.alcor.screenshot.monDisplay",
                    index = idx + 1,
                    width = disp.width(),
                    height = disp.height()
                )
            };
            rep_mon_keys.push(key);
            rep_mon_labels.push(name);
        }
        let saved_rep_mon = rep.target_monitor.trim();
        let mut rep_mon_sel = rep_mon_keys
            .iter()
            .position(|k| k.eq_ignore_ascii_case(saved_rep_mon));
        if rep_mon_sel.is_none() && saved_rep_mon.starts_with("device:") {
            rep_mon_keys.push(saved_rep_mon.to_string());
            rep_mon_labels.push(label("components.alcor.screenshot.monDisconnected"));
            rep_mon_sel = Some(rep_mon_keys.len() - 1);
        }
        let rep_mon_sel = rep_mon_sel.or(Some(0));
        let rep_mon_keys_cb = rep_mon_keys.clone();
        let rep_mon_lbl = label("components.alcor.record.monitorLabel");
        let rep_mon_ctrl = self.select(
            "alcor-replay-monitor",
            rep_mon_lbl.clone(),
            rep_mon_labels.clone(),
            rep_mon_sel,
            params_locked,
            move |this, idx, window, cx| {
                if let Some(key) = rep_mon_keys_cb.get(idx).cloned() {
                    this.send_alcor_update(|a| a.replay.target_monitor = key, window, cx);
                }
            },
            cx,
        );

        let sys_audio_lbl = label("components.alcor.record.systemAudio");
        let sys_audio_cb = self.alcor_check_item(
            "alcor-replay-sys-audio",
            sys_audio_lbl.clone(),
            rep.capture_system_audio,
            params_locked,
            |a, v| a.replay.capture_system_audio = v,
            cx,
        );
        let mic_lbl = label("components.alcor.replay.mixMic");
        let mic_cb = self.alcor_check_item(
            "alcor-replay-mic",
            mic_lbl.clone(),
            rep.capture_mic,
            params_locked,
            |a, v| a.replay.capture_mic = v,
            cx,
        );
        let cursor_lbl = label("components.alcor.record.captureCursor");
        let cursor_cb = self.alcor_check_item(
            "alcor-replay-cursor",
            cursor_lbl.clone(),
            rep.capture_cursor,
            params_locked,
            |a, v| a.replay.capture_cursor = v,
            cx,
        );
        let quality_sub = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(theme::font(13.))
                            .text_color(if params_locked { p.muted } else { p.ink })
                            .child(br_lbl.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(br_slider)
                            .child(br_rec_btn),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(theme::font(13.))
                            .text_color(if params_locked { p.muted } else { p.ink })
                            .child(rep_mon_lbl.clone()),
                    )
                    .child(rep_mon_ctrl),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(14.))
                    .gap_y(px(6.))
                    .child(sys_audio_cb)
                    .child(mic_cb)
                    .child(cursor_cb),
            )
            .into_any_element();

        let quality_title = label("components.alcor.replay.quality");
        let quality_card = SectionCard::new(
            self.setting_card(
                "alcor-replay-quality-card",
                self.glyph("GaugeIcon"),
                quality_title.clone(),
                None,
                None,
                quality_ctrls,
                Some(quality_sub),
            ),
            [
                quality_title,
                res_lbl,
                br_lbl,
                rep_mon_lbl,
                sys_audio_lbl,
                mic_lbl,
                cursor_lbl,
            ],
        )
        .disabled(params_locked);

        let est_mb = estimate_buffer_mb(rep.duration_secs, eff_mbps);
        let est_str = format!("{:.2} GB", est_mb as f64 / 1024.0);
        let dur_cur = rep.duration_secs.clamp(15, 600);
        let dur_box = self.slider_ex(
            "alcor-replay-duration",
            dur_cur as f32,
            15.0,
            600.0,
            5.0,
            165.0,
            62.0,
            crate::frontend::widgets::SliderInputMode::Standard,
            format!("{dur_cur} s"),
            params_locked,
            |this, val, _, cx| {
                this.held.settings.settings.alcor.replay.duration_secs =
                    val.round().clamp(15.0, 600.0) as u32;
                cx.notify();
            },
            |this, val, window, cx| {
                let secs = val.round().clamp(15.0, 600.0) as u32;
                this.send_alcor_update(|a| a.replay.duration_secs = secs, window, cx);
            },
            cx,
        );
        let dur_desc = tr!("components.alcor.replay.durationDesc", size = est_str);
        let dur_title = label("components.alcor.replay.duration");
        let dur_card = SectionCard::new(
            self.setting(
                "alcor-replay-dur-card",
                self.glyph("TimerIcon"),
                dur_title.clone(),
                Some(dur_desc.clone().into_any_element()),
                None,
                vec![dur_box],
            ),
            [dur_title, dur_desc],
        )
        .disabled(params_locked);

        let auto_decision = resolve_effective_buffer_mode(
            BufferMode::Auto,
            rep.duration_secs,
            eff_mbps,
            rep.memory_budget_mb,
        );
        let auto_hint = match auto_decision {
            BufferMode::MemoryRing => label("components.alcor.replay.autoPolicyRam"),
            _ => label("components.alcor.replay.autoPolicyDisk"),
        };
        let buf_keys: &[&str] = &["auto", "memoryRing", "diskSegments"];
        let buf_labels = vec![
            label("components.alcor.replay.bufferAuto"),
            label("components.alcor.replay.bufferRam"),
            label("components.alcor.replay.bufferDisk"),
        ];
        let buf_sel = buf_keys
            .iter()
            .position(|k| *k == rep.buffer_mode.as_str())
            .or(Some(0));
        let buf_title = label("components.alcor.replay.bufferMode");
        let buf_ctrl = self.select(
            "alcor-replay-buffer",
            buf_title.clone(),
            buf_labels,
            buf_sel,
            replay_off,
            move |this, idx, window, cx| {
                let mode = buf_keys[idx].to_string();
                this.send_alcor_update(|a| a.replay.buffer_mode = mode, window, cx);
            },
            cx,
        );
        let budget_mb = rep.memory_budget_mb.clamp(512, 8192);
        let budget_text = format!("{:.2} GB", budget_mb as f32 / 1024.0);
        let budget_disabled = replay_off || rep.buffer_mode != "auto";
        let budget_slider = self.slider_ex(
            "alcor-replay-ram-budget-slider",
            budget_mb as f32,
            512.0,
            8192.0,
            256.0,
            170.0,
            70.0,
            crate::frontend::widgets::SliderInputMode::MemoryMb,
            budget_text,
            budget_disabled,
            |this, val, _, _| {
                let mb = ((val / 256.0).round() as u32 * 256).clamp(512, 8192);
                this.held.settings.settings.alcor.replay.memory_budget_mb = mb;
            },
            |this, val, window, cx| {
                let mb = ((val / 256.0).round() as u32 * 256).clamp(512, 8192);
                this.send_alcor_update(|a| a.replay.memory_budget_mb = mb, window, cx);
            },
            cx,
        );
        let ram_limit_lbl = label("components.alcor.replay.ramLimit");
        let buf_body = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .when(budget_disabled, |d| d.opacity(0.45))
            .child(
                div()
                    .text_size(theme::font(13.))
                    .text_color(if budget_disabled { p.muted } else { p.ink })
                    .child(ram_limit_lbl.clone()),
            )
            .child(budget_slider)
            .into_any_element();
        let buf_card = SectionCard::new(
            self.setting_card(
                "alcor-replay-buffer-card",
                self.glyph("DiskIcon"),
                buf_title.clone(),
                Some(auto_hint.clone().into_any_element()),
                None,
                vec![buf_ctrl],
                Some(buf_body),
            ),
            [buf_title, auto_hint, ram_limit_lbl],
        )
        .disabled(replay_off);

        let hdr_keys: &[&str] = &["autoToneMapSdr", "native10BitPq"];
        let hdr_labels = vec![
            label("components.alcor.replay.hdrToneMap"),
            label("components.alcor.replay.hdrNative"),
        ];
        let hdr_sel = hdr_keys
            .iter()
            .position(|k| *k == rep.hdr_mode.as_str())
            .or(Some(0));
        let hdr_ctrl = self.select(
            "alcor-replay-hdr",
            label("components.alcor.replay.hdrColor"),
            hdr_labels,
            hdr_sel,
            params_locked,
            move |this, idx, window, cx| {
                let mode = hdr_keys[idx].to_string();
                this.send_alcor_update(|a| a.replay.hdr_mode = mode, window, cx);
            },
            cx,
        );
        let color_title = label("components.alcor.color.title");
        let color_card = SectionCard::new(
            self.setting(
                "alcor-replay-color",
                self.glyph("ThemeIcon"),
                color_title.clone(),
                Some(label("components.alcor.replay.colorDesc").into_any_element()),
                None,
                vec![hdr_ctrl],
            ),
            [color_title, "HDR".into()],
        )
        .disabled(params_locked);

        let p = self.nav.palette;
        let export_path = if rep.export_dir.trim().is_empty() {
            label("components.alcor.replay.unset")
        } else {
            rep.export_dir.clone()
        };
        let temp_path = if rep.temp_dir.trim().is_empty() {
            label("components.alcor.replay.defaultCacheDir")
        } else {
            rep.temp_dir.clone()
        };
        let temp_disabled = replay_off || rep.buffer_mode == "memoryRing";
        let dir_row = |label_txt: String, path_txt: String, row_disabled: bool, btn: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .when(row_disabled, |d| d.opacity(0.45))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .min_w(px(88.))
                                .flex_shrink_0()
                                .text_color(if row_disabled { p.muted } else { p.ink })
                                .child(label_txt),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(path_txt),
                        ),
                )
                .child(btn)
        };
        let change_lbl = label("components.alcor.replay.change");
        let open_dir_lbl = label("system.openFolder");
        let export_open_path = if rep.export_dir.trim().is_empty() {
            crate::settings::default_replay_export_dir()
                .to_string_lossy()
                .into_owned()
        } else {
            rep.export_dir.clone()
        };
        let export_open_btn = self
            .btn_small(
                "alcor-replay-export-open",
                open_dir_lbl.clone(),
                Some("FolderIcon"),
                Tone::Plain,
            )
            .inert_dimmed(replay_off)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.request(
                    AppCommand::AlcorOpenDir {
                        path: export_open_path.clone(),
                    },
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }));
        let export_change_btn = self
            .btn_small(
                "alcor-replay-export-dir",
                change_lbl.clone(),
                None,
                Tone::Plain,
            )
            .inert_dimmed(replay_off)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorPickReplayDir { is_temp: false },
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }));
        let export_btn = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(export_open_btn)
            .child(export_change_btn)
            .into_any_element();

        let temp_open_path = if rep.temp_dir.trim().is_empty() {
            crate::settings::default_replay_cache_dir()
                .to_string_lossy()
                .into_owned()
        } else {
            rep.temp_dir.clone()
        };
        let temp_open_btn = self
            .btn_small(
                "alcor-replay-temp-open",
                open_dir_lbl,
                Some("FolderIcon"),
                Tone::Plain,
            )
            .inert_dimmed(temp_disabled)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.request(
                    AppCommand::AlcorOpenDir {
                        path: temp_open_path.clone(),
                    },
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }));
        let temp_change_btn = self
            .btn_small("alcor-replay-temp-dir", change_lbl, None, Tone::Plain)
            .inert_dimmed(temp_disabled)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorPickReplayDir { is_temp: true },
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }));
        let temp_btn = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(temp_open_btn)
            .child(temp_change_btn)
            .into_any_element();
        let folders_title = label("components.alcor.replay.folders");
        let export_dir_lbl = label("components.alcor.replay.exportDir");
        let cache_dir_lbl = label("components.alcor.replay.cacheDir");
        let org_app_lbl = label("components.alcor.archive.organizeByApp");
        let org_app_cb = self.alcor_check_item(
            "alcor-replay-organize-app",
            org_app_lbl.clone(),
            rep.organize_by_app,
            replay_off,
            |a, v| a.replay.organize_by_app = v,
            cx,
        );
        let dirs_card = SectionCard::new(
            self.setting_card(
                "alcor-replay-dirs",
                self.glyph("FolderIcon"),
                folders_title.clone(),
                None,
                None,
                Vec::new(),
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(dir_row(
                            export_dir_lbl.clone(),
                            export_path,
                            replay_off,
                            export_btn,
                        ))
                        .child(dir_row(
                            cache_dir_lbl.clone(),
                            temp_path,
                            temp_disabled,
                            temp_btn,
                        ))
                        .child(div().flex().items_start().child(org_app_cb))
                        .into_any_element(),
                ),
            ),
            [folders_title, export_dir_lbl, cache_dir_lbl, org_app_lbl],
        )
        .disabled(replay_off);

        let toast_card = self.alcor_popup_card(
            "alcor-replay-toast",
            rep.toast_position,
            rep.toast_duration_ms,
            rep.suppress_in_fullscreen,
            Some(rep.toast_click_mode),
            replay_off,
            |a, pos| a.replay.toast_position = pos,
            |a, ms| a.replay.toast_duration_ms = ms,
            |a, fs| a.replay.suppress_in_fullscreen = fs,
            |a, mode| a.replay.toast_click_mode = mode,
            cx,
        );

        let hk_row = |label_txt: String, ctrls: Vec<AnyElement>| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(div().text_color(p.ink).child(label_txt))
                .child(div().flex().items_center().gap(px(8.)).children(ctrls))
        };
        let hk_rec_toggle_ctrls = self.alcor_hotkey_controls(
            "alcor-hk-rec-tog",
            AlcorHotkeySlot::RecordToggle,
            &rep.record_hotkey_toggle,
            replay_off,
            window,
            cx,
        );
        let hk_rec_pause_ctrls = self.alcor_hotkey_controls(
            "alcor-hk-rec-pause",
            AlcorHotkeySlot::RecordPause,
            &rep.record_hotkey_pause,
            replay_off,
            window,
            cx,
        );
        let hk_toggle_ctrls = self.alcor_hotkey_controls(
            "alcor-hk-rep-tog",
            AlcorHotkeySlot::ReplayToggle,
            &rep.hotkey_toggle,
            replay_off,
            window,
            cx,
        );
        let hk_save_ctrls = self.alcor_hotkey_controls(
            "alcor-hk-rep-save",
            AlcorHotkeySlot::ReplaySave,
            &rep.hotkey_save,
            replay_off,
            window,
            cx,
        );
        let hotkeys_title = label("components.alcor.replay.hotkeys");
        let hk_rec_toggle_lbl = label("components.alcor.record.hkToggle");
        let hk_rec_pause_lbl = label("components.alcor.record.hkPause");
        let hk_toggle_lbl = label("components.alcor.replay.hkToggle");
        let hk_save_lbl = label("components.alcor.replay.hkSave");
        let replay_hk_err = self
            .alcor_hotkey_conflict(AlcorHotkeySlot::RecordToggle, &rep.record_hotkey_toggle)
            .or_else(|| {
                self.alcor_hotkey_conflict(AlcorHotkeySlot::RecordPause, &rep.record_hotkey_pause)
            })
            .or_else(|| {
                self.alcor_hotkey_conflict(AlcorHotkeySlot::ReplayToggle, &rep.hotkey_toggle)
            })
            .or_else(|| self.alcor_hotkey_conflict(AlcorHotkeySlot::ReplaySave, &rep.hotkey_save));
        let hotkeys_card = SectionCard::new(
            self.setting_card(
                "alcor-replay-hotkeys",
                self.glyph("KeyboardIcon"),
                hotkeys_title.clone(),
                None,
                replay_hk_err,
                Vec::new(),
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(hk_row(hk_rec_toggle_lbl.clone(), hk_rec_toggle_ctrls))
                        .child(hk_row(hk_rec_pause_lbl.clone(), hk_rec_pause_ctrls))
                        .child(hk_row(hk_toggle_lbl.clone(), hk_toggle_ctrls))
                        .child(hk_row(hk_save_lbl.clone(), hk_save_ctrls))
                        .into_any_element(),
                ),
            ),
            [
                hotkeys_title,
                hk_rec_toggle_lbl,
                hk_rec_pause_lbl,
                hk_toggle_lbl,
                hk_save_lbl,
            ],
        )
        .disabled(replay_off);

        vec![
            record_card,
            status_card,
            auto_game_card,
            quality_card,
            dur_card,
            buf_card,
            color_card,
            dirs_card,
            toast_card,
            hotkeys_card,
        ]
    }

    /// Quick Screenshot settings cards (zero idle overhead; works on AC & DC).
    pub(super) fn alcor_screenshot_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let shot = self.held.settings.alcor.screenshot.clone();
        let shot_off = !shot.enabled;
        let p = self.nav.palette;

        // 1. Master toggle
        let enable_card = self.alcor_toggle_card(
            "alcor-shot-enabled",
            "SquareDashedIcon",
            label("components.alcor.screenshot.title"),
            Some(label("components.alcor.screenshot.desc")),
            shot.enabled,
            false,
            |a, v| a.screenshot.enabled = v,
            window,
            cx,
        );

        // 2. Hotkey (default Ctrl+F9)
        let hk_title = label("components.alcor.screenshot.hotkeyTitle");
        let hk_desc = label("components.alcor.screenshot.hotkeyDesc");
        let shot_hk_err = if shot.enabled {
            self.alcor_hotkey_conflict(AlcorHotkeySlot::Screenshot, &shot.hotkey)
        } else {
            None
        };
        let hk_card = SectionCard::new(
            self.setting(
                "alcor-shot-hotkey",
                self.glyph("KeyboardIcon"),
                hk_title.clone(),
                Some(hk_desc.clone().into_any_element()),
                shot_hk_err,
                self.alcor_hotkey_controls(
                    "alcor-hk-shot",
                    AlcorHotkeySlot::Screenshot,
                    &shot.hotkey,
                    shot_off,
                    window,
                    cx,
                ),
            ),
            [hk_title, hk_desc],
        )
        .disabled(shot_off);

        // 3. Target monitor + cursor visibility
        let displays = alcor_screenshot::list_connected_displays_cached();
        let mut mon_keys: Vec<String> = vec!["cursor".into(), "primary".into()];
        let mut mon_labels: Vec<String> = vec![
            label("components.alcor.screenshot.monCursor"),
            label("components.alcor.screenshot.monPrimary"),
        ];
        for (idx, disp) in displays.iter().enumerate() {
            let key = format!("device:{}", disp.device_name);
            let name = if disp.primary {
                tr!(
                    "components.alcor.screenshot.monDisplayPrimary",
                    index = idx + 1,
                    width = disp.width(),
                    height = disp.height()
                )
            } else {
                tr!(
                    "components.alcor.screenshot.monDisplay",
                    index = idx + 1,
                    width = disp.width(),
                    height = disp.height()
                )
            };
            mon_keys.push(key);
            mon_labels.push(name);
        }
        let saved_mon = shot.target_monitor.trim();
        let mut mon_sel = mon_keys
            .iter()
            .position(|k| k.eq_ignore_ascii_case(saved_mon));
        if mon_sel.is_none() && saved_mon.starts_with("device:") {
            mon_keys.push(saved_mon.to_string());
            mon_labels.push(label("components.alcor.screenshot.monDisconnected"));
            mon_sel = Some(mon_keys.len() - 1);
        }
        let mon_sel = mon_sel.or(Some(0));
        let mon_keys_cb = mon_keys.clone();
        let mon_ctrl = self.select(
            "alcor-shot-monitor",
            label("components.alcor.screenshot.monitorLabel"),
            mon_labels.clone(),
            mon_sel,
            shot_off,
            move |this, idx, window, cx| {
                if let Some(key) = mon_keys_cb.get(idx).cloned() {
                    this.send_alcor_update(|a| a.screenshot.target_monitor = key, window, cx);
                }
            },
            cx,
        );

        let cur_keys: &[&str] = &["hidden", "followScreen"];
        let cur_labels = vec![
            label("components.alcor.screenshot.cursorHidden"),
            label("components.alcor.screenshot.cursorFollow"),
        ];
        let cur_sel = cur_keys
            .iter()
            .position(|k| *k == shot.cursor_mode.as_str())
            .or(Some(0));
        let cur_ctrl = self.select(
            "alcor-shot-cursor",
            label("components.alcor.screenshot.cursorLabel"),
            cur_labels.clone(),
            cur_sel,
            shot_off,
            move |this, idx, window, cx| {
                let mode = cur_keys[idx].to_string();
                this.send_alcor_update(|a| a.screenshot.cursor_mode = mode, window, cx);
            },
            cx,
        );

        let capture_title = label("components.alcor.screenshot.captureTitle");
        let capture_desc = label("components.alcor.screenshot.captureDesc");
        let mut capture_terms = vec![capture_title.clone(), capture_desc.clone()];
        capture_terms.extend(mon_labels);
        capture_terms.extend(cur_labels);
        let capture_card = SectionCard::new(
            self.setting(
                "alcor-shot-capture",
                self.glyph("DisplayIcon"),
                capture_title,
                Some(capture_desc.into_any_element()),
                None,
                vec![mon_ctrl, cur_ctrl],
            ),
            capture_terms,
        )
        .disabled(shot_off);

        // 4. Save folder, per-app subfolder archiving, clipboard copy
        let save_path = if shot.save_dir.trim().is_empty() {
            crate::settings::default_screenshot_save_dir()
                .to_string_lossy()
                .into_owned()
        } else {
            shot.save_dir.clone()
        };
        let save_dir_lbl = label("components.alcor.screenshot.saveDirLabel");
        let shot_open_path = save_path.clone();
        let open_dir_btn = self
            .btn_small(
                "alcor-shot-open-dir",
                label("system.openFolder"),
                Some("FolderIcon"),
                Tone::Plain,
            )
            .inert_dimmed(shot_off)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.request(
                    AppCommand::AlcorOpenDir {
                        path: shot_open_path.clone(),
                    },
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }));
        let pick_dir_btn = self
            .btn_small(
                "alcor-shot-pick-dir",
                label("components.alcor.replay.change"),
                None,
                Tone::Plain,
            )
            .inert_dimmed(shot_off)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorPickScreenshotDir,
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }));
        let save_btns = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(open_dir_btn)
            .child(pick_dir_btn)
            .into_any_element();
        let save_row = div()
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
                            .min_w(px(88.))
                            .flex_shrink_0()
                            .text_color(if shot_off { p.muted } else { p.ink })
                            .child(save_dir_lbl.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(save_path),
                    ),
            )
            .child(save_btns);

        let org_lbl = label("components.alcor.archive.organizeByApp");
        let org_cb = self.alcor_check_item(
            "alcor-shot-organize-app",
            org_lbl.clone(),
            shot.organize_by_app,
            shot_off,
            |a, v| a.screenshot.organize_by_app = v,
            cx,
        );
        let clip_lbl = label("components.alcor.screenshot.copyClipboard");
        let clip_cb = self.alcor_check_item(
            "alcor-shot-clipboard",
            clip_lbl.clone(),
            shot.copy_to_clipboard,
            shot_off,
            |a, v| a.screenshot.copy_to_clipboard = v,
            cx,
        );
        let output_title = label("components.alcor.screenshot.outputTitle");
        let output_card = SectionCard::new(
            self.setting_card(
                "alcor-shot-output",
                self.glyph("FolderIcon"),
                output_title.clone(),
                None,
                None,
                Vec::new(),
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(save_row)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_x(px(12.))
                                .gap_y(px(4.))
                                .child(org_cb)
                                .child(clip_cb),
                        )
                        .into_any_element(),
                ),
            ),
            [output_title, save_dir_lbl, org_lbl, clip_lbl],
        )
        .disabled(shot_off);

        // 3. Standalone Color card (HDR mode, symmetric with Instant Replay)
        let shot_hdr_keys: &[&str] = &["toneMap", "nativeHdr"];
        let shot_hdr_labels = vec![
            label("components.alcor.screenshot.hdrToneMap"),
            label("components.alcor.screenshot.hdrNative"),
        ];
        let shot_hdr_sel = shot_hdr_keys
            .iter()
            .position(|k| *k == shot.hdr_mode.as_str())
            .or(Some(0));
        let shot_hdr_ctrl = self.select(
            "alcor-shot-hdr",
            label("components.alcor.color.title"),
            shot_hdr_labels,
            shot_hdr_sel,
            shot_off,
            move |this, idx, window, cx| {
                let mode = shot_hdr_keys[idx].to_string();
                this.send_alcor_update(|a| a.screenshot.hdr_mode = mode, window, cx);
            },
            cx,
        );
        let shot_color_title = label("components.alcor.color.title");
        let shot_color_card = SectionCard::new(
            self.setting(
                "alcor-shot-color",
                self.glyph("ThemeIcon"),
                shot_color_title.clone(),
                Some(label("components.alcor.screenshot.colorDesc").into_any_element()),
                None,
                vec![shot_hdr_ctrl],
            ),
            [shot_color_title, "HDR".into()],
        )
        .disabled(shot_off);

        // 4. Toast Popup (Position + Duration + Click-to-Reveal, default Off)
        let toast_card = self.alcor_popup_card(
            "alcor-shot-toast",
            shot.toast_position,
            shot.toast_duration_ms,
            shot.suppress_in_fullscreen,
            Some(shot.toast_click_mode),
            shot_off,
            |a, pos| a.screenshot.toast_position = pos,
            |a, ms| a.screenshot.toast_duration_ms = ms,
            |a, fs| a.screenshot.suppress_in_fullscreen = fs,
            |a, mode| a.screenshot.toast_click_mode = mode,
            cx,
        );

        // Unified card order matching Instant Replay:
        // Enable -> Capture Params -> Color -> Storage & Actions -> Toast Popup -> Hotkey
        vec![
            enable_card,
            capture_card,
            shot_color_card,
            output_card,
            toast_card,
            hk_card,
        ]
    }
}
