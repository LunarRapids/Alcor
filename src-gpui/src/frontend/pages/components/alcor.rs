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
use crate::settings::{AlcorSettings, POPUP_DURATIONS_MS, PopupPosition, ToastClickMode};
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
    fn alcor_hotkey_conflict(&self, slot: AlcorHotkeySlot, chord: &str) -> Option<String> {
        let trimmed = chord.trim();
        if trimmed.is_empty() {
            return None;
        }
        let norm = |s: &str| s.trim().to_ascii_lowercase();
        let target = norm(trimmed);
        let a = &self.held.settings.alcor;
        let peers: [(Option<AlcorHotkeySlot>, &str, String); 6] = [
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
                AlcorHotkeySlot::ReplayToggle => a.replay.hotkey_toggle = chord,
                AlcorHotkeySlot::ReplaySave => a.replay.hotkey_save = chord,
                AlcorHotkeySlot::Screenshot => a.screenshot.hotkey = chord,
            },
            window,
            cx,
        );
    }

    fn alcor_hotkey_controls(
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

    fn commit_alcor_bitrate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self
            .overlay
            .inputs
            .get("alcor-replay-bitrate-custom")
            .cloned()
        else {
            return;
        };
        let raw = input.read(cx).value().trim().to_string();
        let Ok(parsed) = raw.parse::<u32>() else {
            let cur = self.held.settings.alcor.replay.bitrate_mbps.max(4);
            input.update(cx, |s, cx| s.set_value(cur.to_string(), window, cx));
            cx.notify();
            return;
        };
        let clamped = parsed.clamp(4, 200);
        if clamped != parsed {
            input.update(cx, |s, cx| s.set_value(clamped.to_string(), window, cx));
        }
        self.overlay.alcor_custom_bitrate = true;
        self.send_alcor_update(|a| a.replay.bitrate_mbps = clamped, window, cx);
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
        let active_id = self.held.settings.alcor.desktop_active_preset_id.clone();
        let mut test_settings = self.held.settings.settings.clone();
        test_settings.ensure_desktop_presets();
        match test_settings.rename_desktop_preset(&active_id, &raw, &default_name) {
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

    fn alcor_checkbox_card(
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
    /// 4. Window behavior (`behavior_card`)
    /// 5. Toggle notification popup (6 positions + 0.5–5.0 s)
    /// 6. Hotkeys (toggle monitor + cycle presets)
    pub(super) fn alcor_desktop_extra_cards(
        &mut self,
        opacity_ctrl: AnyElement,
        behavior_card: SectionCard,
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

        // 0. Standalone Desktop Monitor Presets Card (placed directly between Master Toggle and Layout Canvas)
        let default_preset_lbl = label("components.alcor.presets.defaultName");
        let presets = if alcor.desktop_presets.is_empty() {
            vec![crate::settings::DeskPreset::default()]
        } else {
            alcor.desktop_presets.clone()
        };
        let preset_display = |p: &crate::settings::DeskPreset| -> String {
            if p.name.trim().is_empty() {
                default_preset_lbl.clone()
            } else {
                p.name.clone()
            }
        };
        let preset_ids: Vec<String> = presets.iter().map(|p| p.id.clone()).collect();
        let preset_labels: Vec<String> = presets.iter().map(&preset_display).collect();
        let active_preset_idx = preset_ids
            .iter()
            .position(|id| *id == alcor.desktop_active_preset_id)
            .or(Some(0));
        let active_preset_id = active_preset_idx
            .and_then(|i| preset_ids.get(i).cloned())
            .unwrap_or_else(|| crate::settings::DEFAULT_DESK_PRESET_ID.into());
        let active_preset_name = active_preset_idx
            .and_then(|i| preset_labels.get(i).cloned())
            .unwrap_or_else(|| default_preset_lbl.clone());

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
                    this.request(
                        AppCommand::AlcorApplyDeskPreset { id },
                        Some(Answer::Settings),
                        RequestMeta::default(),
                        window,
                        cx,
                    );
                }
            },
            cx,
        );

        let can_delete_preset = presets.len() > 1;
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
                next_settings.ensure_desktop_presets();
                if next_settings
                    .duplicate_desktop_preset(&active_id_dup, &def_lbl_dup, &copy_suffix)
                    .is_some()
                {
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
                        next_settings.ensure_desktop_presets();
                        if next_settings.delete_desktop_preset(&del_id) {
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
            |this, v, window, cx| {
                this.send_alcor_update(
                    |a| {
                        a.desktop_auto_switch_preset = v;
                        if v && a.desktop_game_preset_id.is_empty() {
                            a.desktop_game_preset_id = a.desktop_active_preset_id.clone();
                        }
                        if v && a.desktop_idle_preset_id.is_empty() {
                            a.desktop_idle_preset_id = a.desktop_active_preset_id.clone();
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

        const SCALE_PRESETS: &[u8] = &[70, 75, 80, 85, 90, 95, 100, 110, 120, 130, 140, 150];
        let scale_cur = alcor.desktop_font_scale_pct.clamp(65, 180);
        let scale_is_custom = !SCALE_PRESETS.contains(&scale_cur);
        let show_custom_scale = self.overlay.alcor_custom_font_scale || scale_is_custom;
        let mut scale_labels: Vec<String> = SCALE_PRESETS
            .iter()
            .map(|&pct| tr!("components.alcor.desk.fontScale", pct = pct))
            .collect();
        scale_labels.push(label("components.alcor.replay.custom"));
        let scale_sel = if show_custom_scale {
            Some(SCALE_PRESETS.len())
        } else {
            SCALE_PRESETS
                .iter()
                .position(|&pct| pct == scale_cur)
                .or(Some(6))
        };
        let scale_select = self.select(
            "alcor-desk-font-scale",
            label("components.alcor.desk.fontScaleLabel"),
            scale_labels,
            scale_sel,
            false,
            move |this, idx, window, cx| {
                if idx < SCALE_PRESETS.len() {
                    this.overlay.alcor_custom_font_scale = false;
                    let pct = SCALE_PRESETS[idx];
                    this.send_alcor_update(|a| a.desktop_font_scale_pct = pct, window, cx);
                } else {
                    this.overlay.alcor_custom_font_scale = true;
                    let seed = this
                        .held
                        .settings
                        .alcor
                        .desktop_font_scale_pct
                        .clamp(65, 180);
                    if let Some(inp) = this.overlay.inputs.get("alcor-desk-scale-custom").cloned() {
                        inp.update(cx, |s, cx| s.set_value(seed.to_string(), window, cx));
                    }
                    cx.notify();
                }
            },
            cx,
        );
        let scale_ctrl: AnyElement = if show_custom_scale {
            let scale_input = self.inline_input(
                "alcor-desk-scale-custom",
                &scale_cur.to_string(),
                Self::commit_alcor_font_scale,
                window,
                cx,
            );
            let scale_apply = self
                .btn_small(
                    "alcor-desk-scale-apply",
                    label("components.alcor.replay.apply"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.commit_alcor_font_scale(window, cx);
                }))
                .into_any_element();
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(scale_select)
                .child(div().w(px(58.)).child(self.text_field(
                    &scale_input,
                    widgets::input(&scale_input),
                    Field::Boxed,
                    scale_cur.to_string().into(),
                    true,
                    window,
                    cx,
                )))
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child("%"),
                )
                .child(scale_apply)
                .into_any_element()
        } else {
            scale_select
        };

        const GAP_PRESETS: &[u8] = &[0, 2, 4, 6, 8, 10, 12, 16, 20];
        let gap_cur = alcor.desktop_section_gap.min(24);
        let gap_is_custom = !GAP_PRESETS.contains(&gap_cur);
        let show_custom_gap = self.overlay.alcor_custom_desk_gap || gap_is_custom;
        let mut gap_labels: Vec<String> = GAP_PRESETS
            .iter()
            .map(|&g| tr!("components.alcor.desk.gapPx", px = g))
            .collect();
        gap_labels.push(label("components.alcor.replay.custom"));
        let gap_sel = if show_custom_gap {
            Some(GAP_PRESETS.len())
        } else {
            GAP_PRESETS.iter().position(|&g| g == gap_cur).or(Some(2))
        };
        let gap_select = self.select(
            "alcor-desk-gap",
            label("components.alcor.desk.gapLabel"),
            gap_labels,
            gap_sel,
            false,
            move |this, idx, window, cx| {
                if idx < GAP_PRESETS.len() {
                    this.overlay.alcor_custom_desk_gap = false;
                    let g = GAP_PRESETS[idx];
                    this.send_alcor_update(|a| a.desktop_section_gap = g, window, cx);
                } else {
                    this.overlay.alcor_custom_desk_gap = true;
                    let seed = this.held.settings.alcor.desktop_section_gap.min(24);
                    if let Some(inp) = this.overlay.inputs.get("alcor-desk-gap-custom").cloned() {
                        inp.update(cx, |s, cx| s.set_value(seed.to_string(), window, cx));
                    }
                    cx.notify();
                }
            },
            cx,
        );
        let gap_ctrl: AnyElement = if show_custom_gap {
            let gap_input = self.inline_input(
                "alcor-desk-gap-custom",
                &gap_cur.to_string(),
                Self::commit_alcor_desk_gap,
                window,
                cx,
            );
            let gap_apply = self
                .btn_small(
                    "alcor-desk-gap-apply",
                    label("components.alcor.replay.apply"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.commit_alcor_desk_gap(window, cx);
                }))
                .into_any_element();
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(gap_select)
                .child(div().w(px(56.)).child(self.text_field(
                    &gap_input,
                    widgets::input(&gap_input),
                    Field::Boxed,
                    gap_cur.to_string().into(),
                    true,
                    window,
                    cx,
                )))
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child("px"),
                )
                .child(gap_apply)
                .into_any_element()
        } else {
            gap_select
        };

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
            ],
        );

        // 2. Appearance & Transparency (every control clearly labeled with plain explanation)
        let bg_keys: &[&str] = &["system", "dark", "light"];
        let bg_labels = vec![
            label("components.alcor.desk.themeSystem"),
            label("components.alcor.desk.themeDark"),
            label("components.alcor.desk.themeLight"),
        ];
        let bg_sel = bg_keys
            .iter()
            .position(|k| *k == alcor.desktop_bg_theme.as_str())
            .or(Some(0));
        let bg_ctrl = self.select(
            "alcor-desk-bg-theme",
            label("components.alcor.desk.theme"),
            bg_labels,
            bg_sel,
            desk_off,
            move |this, idx, window, cx| {
                let theme = bg_keys[idx].to_string();
                this.send_alcor_update(|a| a.desktop_bg_theme = theme, window, cx);
            },
            cx,
        );
        let pure_lbl = label("components.alcor.desk.pureTransparent");
        let pure_toggle = self.toggle(
            "alcor-desk-pure-transparent",
            pure_lbl.clone(),
            alcor.desktop_transparent,
            desk_off,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.desktop_transparent = v, window, cx);
            },
            window,
            cx,
        );
        let shadow_lbl = label("components.alcor.desk.textShadow");
        let shadow_disabled = desk_off || !alcor.desktop_transparent;
        let shadow_toggle = self.toggle(
            "alcor-desk-text-shadow",
            shadow_lbl.clone(),
            alcor.desktop_text_shadow,
            shadow_disabled,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.desktop_text_shadow = v, window, cx);
            },
            window,
            cx,
        );
        let shadow_desc = if alcor.desktop_transparent {
            label("components.alcor.desk.textShadowDesc")
        } else {
            label("components.alcor.desk.textShadowDisabled")
        };
        let opacity_desc = if alcor.desktop_transparent {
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
                !alcor.desktop_transparent,
                shadow_lbl.clone(),
                shadow_desc,
                shadow_toggle,
            ))
            .child(labeled_row(
                true,
                alcor.desktop_transparent,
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

        // 3. Desktop Monitor toggle toast popup (position + stay duration)
        let desk_toast_card = self.alcor_popup_card(
            "alcor-desk-toast",
            alcor.desktop_toast_position,
            alcor.desktop_toast_duration_ms,
            None,
            false,
            |a, pos| a.desktop_toast_position = pos,
            |a, ms| a.desktop_toast_duration_ms = ms,
            |_, _| {},
            cx,
        );

        // 4. Hotkeys (toggle monitor + cycle presets, always enabled)
        let hotkeys_title = label("components.alcor.replay.hotkeys");
        let toggle_hk_lbl = label("components.alcor.desk.toggleHotkey");
        let cycle_hk_lbl = label("components.alcor.presets.cycleHotkeyTitle");
        let cycle_hk_desc = label("components.alcor.presets.cycleHotkeyDesc");
        let desk_hk_err = self
            .alcor_hotkey_conflict(AlcorHotkeySlot::DesktopToggle, &alcor.gamebar_hotkey)
            .or_else(|| {
                self.alcor_hotkey_conflict(
                    AlcorHotkeySlot::DeskPresetCycle,
                    &alcor.desktop_preset_hotkey,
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
            [hotkeys_title, toggle_hk_lbl, cycle_hk_lbl],
        );

        // Unified order: Presets -> Canvas -> Appearance -> Behavior -> Popup -> Hotkeys
        vec![
            presets_card,
            designer_card,
            appearance_card,
            behavior_card,
            desk_toast_card,
            hk_card,
        ]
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
        let vals = POPUP_DURATIONS_MS;
        let labels = vec![
            label("components.alcor.lockkeys.sec05"),
            label("components.alcor.lockkeys.sec10"),
            label("components.alcor.lockkeys.sec15"),
            label("components.alcor.lockkeys.sec20"),
            label("components.alcor.lockkeys.sec30"),
            label("components.alcor.lockkeys.sec50"),
        ];
        let sel = vals.iter().position(|ms| *ms == current_ms).or(Some(3));
        self.select(
            id,
            label("components.alcor.lockkeys.duration"),
            labels,
            sel,
            disabled,
            move |this, idx, window, cx| {
                let ms = vals[idx];
                this.send_alcor_update(|a| apply(a, ms), window, cx);
            },
            cx,
        )
    }

    /// Unified floating notification card: position + duration + optional click-to-reveal selector.
    #[allow(clippy::too_many_arguments)]
    fn alcor_popup_card(
        &self,
        id: &'static str,
        position: PopupPosition,
        duration_ms: u32,
        click_mode: Option<ToastClickMode>,
        disabled: bool,
        apply_pos: fn(&mut AlcorSettings, PopupPosition),
        apply_dur: fn(&mut AlcorSettings, u32),
        apply_click: fn(&mut AlcorSettings, ToastClickMode),
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let pos_id: &'static str = match id {
            "alcor-desk-toast" => "alcor-desk-toast-pos",
            "alcor-replay-toast" => "alcor-replay-toast-pos",
            _ => "alcor-shot-toast-pos",
        };
        let dur_id: &'static str = match id {
            "alcor-desk-toast" => "alcor-desk-toast-dur",
            "alcor-replay-toast" => "alcor-replay-toast-dur",
            _ => "alcor-shot-toast-dur",
        };
        let pos_ctrl = self.popup_position_select(pos_id, position, disabled, apply_pos, cx);
        let dur_ctrl = self.popup_duration_select(dur_id, duration_ms, disabled, apply_dur, cx);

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
        ];
        let mut terms = vec![title.clone(), desc.clone()];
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

    /// Streamlined Taskbar Media Player cards (5 clean grouped cards, 100% features preserved).
    pub(super) fn alcor_media_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let m = self.held.settings.alcor.media.clone();

        let hover_off = !m.enabled || m.disable_hover_flyout;
        let opacity_vals: &[u8] = &[110, 175, 225];
        let opacity_labels = vec![
            label("components.alcor.media.densityLight"),
            label("components.alcor.media.densityBalanced"),
            label("components.alcor.media.densityDeep"),
        ];
        let op_sel = opacity_vals
            .iter()
            .position(|v| *v == m.acrylic_blur_opacity)
            .or(Some(1));
        let op_ctrl = self.select(
            "alcor-media-opacity",
            label("components.alcor.media.density"),
            opacity_labels,
            op_sel,
            hover_off || !m.acrylic_enabled,
            move |this, idx, window, cx| {
                let val = opacity_vals[idx];
                this.send_alcor_update(|a| a.media.acrylic_blur_opacity = val, window, cx);
            },
            cx,
        );
        let blur_bg_lbl = label("components.alcor.media.blurBg");
        let acrylic_toggle = self.toggle(
            "alcor-media-acrylic",
            blur_bg_lbl.clone(),
            m.acrylic_enabled,
            hover_off,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.media.acrylic_enabled = v, window, cx);
            },
            window,
            cx,
        );
        let flyout_bg_lbl = label("components.alcor.media.flyoutBg");
        let bg_card = SectionCard::new(
            self.setting(
                "alcor-media-bg-card",
                self.glyph("ThemeIcon"),
                flyout_bg_lbl.clone(),
                None,
                None,
                vec![op_ctrl, acrylic_toggle],
            ),
            [flyout_bg_lbl, blur_bg_lbl],
        )
        .disabled(hover_off);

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
                "ChartIcon",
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
            bg_card,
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

    /// Streamlined Lock Keys cards (position + 0.5s~3.0s duration + visual options).
    pub(super) fn alcor_lock_keys_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let lk = self.held.settings.alcor.lock_keys.clone();
        let pos_ctrl = self.popup_position_select(
            "alcor-lockkeys-position",
            lk.position,
            !lk.enabled,
            |a, pos| a.lock_keys.position = pos,
            cx,
        );
        let dur_ctrl = self.popup_duration_select(
            "alcor-lockkeys-duration",
            lk.duration_ms,
            !lk.enabled,
            |a, ms| a.lock_keys.duration_ms = ms,
            cx,
        );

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
        let pos_labeled = inline_field(label("components.alcor.popup.posLabel"), pos_ctrl);
        let dur_labeled = inline_field(label("components.alcor.lockkeys.duration"), dur_ctrl);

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
            self.alcor_checkbox_card(
                "alcor-lockkeys-options",
                "TimerIcon",
                label("components.alcor.lockkeys.appearance"),
                None,
                vec![pos_labeled, dur_labeled],
                vec![
                    self.alcor_check_item(
                        "alcor-lockkeys-fullscreen",
                        label("components.alcor.lockkeys.dndFullscreen"),
                        lk.suppress_in_fullscreen,
                        !lk.enabled,
                        |a, v| a.lock_keys.suppress_in_fullscreen = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-lockkeys-acrylic",
                        label("components.alcor.media.blurBg"),
                        lk.acrylic_enabled,
                        !lk.enabled,
                        |a, v| a.lock_keys.acrylic_enabled = v,
                        cx,
                    ),
                ],
            )
            .disabled(!lk.enabled),
        ]
    }

    /// Streamlined Instant Replay cards (7 clean, scannable cards).
    pub(super) fn alcor_replay_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let rep = self.held.settings.alcor.replay.clone();
        let admission = alcor_runtime::probe_replay_admission_cached(false);
        let is_active = alcor_runtime::is_replay_active();

        let (hw_supported, status_desc, pill_text, pill_tone) = match &admission {
            AdmissionResult::Supported {
                target,
                backend_label,
                ..
            } => (
                true,
                format!("{} ({})", target.adapter_name, backend_label),
                if is_active {
                    label("components.alcor.replay.running")
                } else {
                    label("components.alcor.replay.ready")
                },
                if is_active { "ok" } else { "neutral" },
            ),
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
                label("components.alcor.replay.unsupported"),
                "bad",
            ),
        };
        let replay_off = !hw_supported;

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
                label("components.alcor.replay.save"),
                None,
                Tone::Plain,
            )
            .inert_dimmed(!is_active)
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
                Some(status_desc.clone().into_any_element()),
                None,
                vec![self.state_pill(pill_text, pill_tone), toggle_btn, save_btn],
            ),
            [replay_title, status_desc],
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
            replay_off,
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
            replay_off,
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

        const BR_PRESETS: &[u32] = &[8, 12, 18, 28, 42, 60, 90];
        let is_custom_val = rep.bitrate_mbps > 0 && !BR_PRESETS.contains(&rep.bitrate_mbps);
        let show_custom_input = self.overlay.alcor_custom_bitrate || is_custom_val;
        let custom_idx = 1 + BR_PRESETS.len();
        let mut br_labels: Vec<String> = Vec::with_capacity(custom_idx + 1);
        br_labels.push(tr!("components.alcor.replay.recommended", mbps = rec_mbps));
        for &b in BR_PRESETS {
            br_labels.push(format!("{b} Mbps"));
        }
        let custom_lbl = label("components.alcor.replay.custom");
        br_labels.push(custom_lbl.clone());
        let br_sel = if show_custom_input {
            Some(custom_idx)
        } else if rep.bitrate_mbps == 0 {
            Some(0)
        } else {
            BR_PRESETS
                .iter()
                .position(|&v| v == rep.bitrate_mbps)
                .map(|i| i + 1)
                .or(Some(0))
        };
        let br_lbl = label("components.alcor.replay.bitrate");
        let br_ctrl = self.select(
            "alcor-replay-bitrate",
            br_lbl.clone(),
            br_labels,
            br_sel,
            replay_off,
            move |this, idx, window, cx| {
                if idx == 0 {
                    this.overlay.alcor_custom_bitrate = false;
                    this.send_alcor_update(|a| a.replay.bitrate_mbps = 0, window, cx);
                } else if idx <= BR_PRESETS.len() {
                    this.overlay.alcor_custom_bitrate = false;
                    let b = BR_PRESETS[idx - 1];
                    this.send_alcor_update(|a| a.replay.bitrate_mbps = b, window, cx);
                } else {
                    this.overlay.alcor_custom_bitrate = true;
                    let seed = if this.held.settings.alcor.replay.bitrate_mbps > 0 {
                        this.held.settings.alcor.replay.bitrate_mbps
                    } else {
                        eff_mbps
                    };
                    if let Some(inp) = this
                        .overlay
                        .inputs
                        .get("alcor-replay-bitrate-custom")
                        .cloned()
                    {
                        inp.update(cx, |s, cx| s.set_value(seed.to_string(), window, cx));
                    }
                    if this.held.settings.alcor.replay.bitrate_mbps == 0 {
                        this.send_alcor_update(|a| a.replay.bitrate_mbps = seed, window, cx);
                    } else {
                        cx.notify();
                    }
                }
            },
            cx,
        );
        let apply_lbl = label("components.alcor.replay.apply");
        let mut quality_ctrls = vec![res_ctrl, fps_ctrl, br_ctrl];
        if show_custom_input {
            let br_input = self.inline_input(
                "alcor-replay-bitrate-custom",
                &eff_mbps.to_string(),
                Self::commit_alcor_bitrate,
                window,
                cx,
            );
            let br_apply = self
                .btn_small(
                    "alcor-replay-br-apply",
                    apply_lbl.clone(),
                    None,
                    Tone::Plain,
                )
                .inert_dimmed(replay_off)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.commit_alcor_bitrate(window, cx);
                }))
                .into_any_element();
            quality_ctrls.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(div().w(px(68.)).child(self.text_field(
                        &br_input,
                        widgets::input(&br_input),
                        Field::Boxed,
                        eff_mbps.to_string().into(),
                        hw_supported,
                        window,
                        cx,
                    )))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(self.nav.palette.muted)
                            .child("Mbps"),
                    )
                    .child(br_apply)
                    .into_any_element(),
            );
        }
        let p_rep = self.nav.palette;
        let mic_lbl = label("components.alcor.replay.mixMic");
        let mic_desc = label("components.alcor.replay.mixMicDesc");
        let mic_toggle = self.toggle(
            "alcor-replay-mic",
            mic_lbl.clone(),
            rep.capture_mic,
            replay_off,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.replay.capture_mic = v, window, cx);
            },
            window,
            cx,
        );
        let mic_row = div()
            .pt(px(10.))
            .border_t_1()
            .border_color(p_rep.stroke)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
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
                            .text_color(if replay_off { p_rep.muted } else { p_rep.ink })
                            .child(mic_lbl.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .line_height(px(17.))
                            .text_color(p_rep.muted)
                            .child(mic_desc.clone()),
                    ),
            )
            .child(div().flex_shrink_0().child(mic_toggle))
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
                Some(mic_row),
            ),
            [quality_title, res_lbl, br_lbl, custom_lbl, mic_lbl, mic_desc],
        )
        .disabled(replay_off);

        let est_mb = estimate_buffer_mb(rep.duration_secs, eff_mbps);
        let est_str = if est_mb >= 1024 {
            format!("{:.2} GB", est_mb as f64 / 1024.0)
        } else {
            format!("{est_mb} MB")
        };
        let dur_input = self.inline_input(
            "alcor-replay-duration",
            &rep.duration_secs.to_string(),
            Self::commit_alcor_duration,
            window,
            cx,
        );
        let dur_apply_btn = self
            .btn_small("alcor-replay-dur-apply", apply_lbl, None, Tone::Plain)
            .inert_dimmed(replay_off)
            .on_click(cx.listener(|this, _, window, cx| {
                this.commit_alcor_duration(window, cx);
            }))
            .into_any_element();
        let dur_box = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(92.)).child(self.text_field(
                &dur_input,
                widgets::input(&dur_input),
                Field::Boxed,
                "300".into(),
                hw_supported,
                window,
                cx,
            )))
            .child(
                div()
                    .text_size(theme::font(13.))
                    .text_color(self.nav.palette.muted)
                    .child(label("components.alcor.replay.secondsUnit")),
            )
            .child(dur_apply_btn)
            .into_any_element();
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
        .disabled(replay_off);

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
        let budget_vals: &[u32] = &[512, 1024, 2048, 4096];
        let budget_labels = vec![
            label("components.alcor.replay.ramLimit512"),
            label("components.alcor.replay.ramLimit1g"),
            label("components.alcor.replay.ramLimit2g"),
            label("components.alcor.replay.ramLimit4g"),
        ];
        let budget_sel = budget_vals
            .iter()
            .position(|v| *v == rep.memory_budget_mb)
            .or(Some(1));
        let budget_ctrl = self.select(
            "alcor-replay-ram-budget",
            label("components.alcor.replay.ramLimit"),
            budget_labels,
            budget_sel,
            replay_off || rep.buffer_mode != "auto",
            move |this, idx, window, cx| {
                let mb = budget_vals[idx];
                this.send_alcor_update(|a| a.replay.memory_budget_mb = mb, window, cx);
            },
            cx,
        );
        let buf_card = SectionCard::new(
            self.setting(
                "alcor-replay-buffer-card",
                self.glyph("DiskIcon"),
                buf_title.clone(),
                Some(auto_hint.clone().into_any_element()),
                None,
                vec![buf_ctrl, budget_ctrl],
            ),
            [buf_title, auto_hint],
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
            replay_off,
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
        .disabled(replay_off);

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
            Some(rep.toast_click_mode),
            replay_off,
            |a, pos| a.replay.toast_position = pos,
            |a, ms| a.replay.toast_duration_ms = ms,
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
        let hk_toggle_lbl = label("components.alcor.replay.hkToggle");
        let hk_save_lbl = label("components.alcor.replay.hkSave");
        let replay_hk_err = self
            .alcor_hotkey_conflict(AlcorHotkeySlot::ReplayToggle, &rep.hotkey_toggle)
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
                        .child(hk_row(hk_toggle_lbl.clone(), hk_toggle_ctrls))
                        .child(hk_row(hk_save_lbl.clone(), hk_save_ctrls))
                        .into_any_element(),
                ),
            ),
            [hotkeys_title, hk_toggle_lbl, hk_save_lbl],
        )
        .disabled(replay_off);

        vec![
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
        let displays = alcor_screenshot::list_connected_displays();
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
            Some(shot.toast_click_mode),
            shot_off,
            |a, pos| a.screenshot.toast_position = pos,
            |a, ms| a.screenshot.toast_duration_ms = ms,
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
