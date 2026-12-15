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
use crate::settings::{AlcorSettings, ChartDock, POPUP_DURATIONS_MS, PopupPosition, ToastClickMode};
use crate::shell::{alcor_rtss, alcor_runtime, alcor_screenshot};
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
                .disabled(disabled)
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

    /// Streamlined Desktop Monitor cards (chart, appearance & transparency, sizing, behavior, hotkey).
    pub(super) fn alcor_desktop_extra_cards(
        &mut self,
        opacity_ctrl: AnyElement,
        behavior_card: SectionCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let desk_off = !self.held.settings.desktop_monitor.enabled;
        let alcor = self.held.settings.alcor.clone();

        // 1. Right-side Curve Chart (dynamically populated from currently checked Desktop Monitor metrics)
        let gpu_list: Vec<String> = self
            .snapshot
            .as_deref()
            .map(|s| devices(Some(s), "gpu").into_iter().map(|d| d.key).collect())
            .unwrap_or_default();
        let multi_gpu = gpu_list.len() > 1;
        let main_gpu_key = self
            .snapshot
            .as_deref()
            .and_then(|s| alcor_view_logic::monitor_projection::main_gpu(&s.hardware))
            .map(|g| g.info.id.clone())
            .unwrap_or_default();
        let gpu_label_prefix = |dev: Option<&str>| -> String {
            if !multi_gpu {
                return "GPU".into();
            }
            let target = dev.unwrap_or(main_gpu_key.as_str());
            let idx = gpu_list.iter().position(|k| k == target).unwrap_or(0);
            format!("GPU {idx}")
        };
        let mut featured_opts: Vec<(String, String)> = Vec::new();
        let l_disk = label("components.alcor.desk.catDisk");
        let l_net = label("components.alcor.desk.catNetwork");
        let l_mem = label("components.alcor.desk.catMemory");
        let l_sys = label("components.alcor.desk.catSystem");
        let l_fps = label("components.alcor.desk.catFps");
        let l_usage = label("components.alcor.desk.usage");
        let l_temp = label("components.alcor.desk.temp");
        let l_clock = label("components.alcor.desk.clock");
        let l_power = label("components.alcor.desk.power");
        let l_vram = label("components.alcor.desk.vram");
        let l_fan = label("components.alcor.desk.fan");
        let l_used = label("components.alcor.desk.used");
        let l_read = label("components.alcor.desk.read");
        let l_write = label("components.alcor.desk.write");
        let l_down = label("components.alcor.desk.download");
        let l_up = label("components.alcor.desk.upload");
        let l_active = label("components.alcor.desk.activeTime");
        let l_batt = label("components.alcor.desk.battery");
        let l_uptime = label("components.alcor.desk.uptime");

        for reading in &self.held.settings.desktop_monitor.metrics {
            let base = reading.text();
            let dev = reading.device.as_deref();
            match reading.metric {
                Metric::Disk => {
                    featured_opts.push((format!("{base}:read"), format!("{l_disk} {l_read}")));
                    featured_opts.push((format!("{base}:write"), format!("{l_disk} {l_write}")));
                }
                Metric::Network => {
                    featured_opts.push((format!("{base}:rx"), format!("{l_net} {l_down}")));
                    featured_opts.push((format!("{base}:tx"), format!("{l_net} {l_up}")));
                }
                Metric::Cpu => featured_opts.push((base, format!("CPU {l_usage}"))),
                Metric::CpuTemperature => featured_opts.push((base, format!("CPU {l_temp}"))),
                Metric::CpuClock => featured_opts.push((base, format!("CPU {l_clock}"))),
                Metric::CpuPower => featured_opts.push((base, format!("CPU {l_power}"))),
                Metric::Gpu => {
                    featured_opts.push((base, format!("{} {l_usage}", gpu_label_prefix(dev))))
                }
                Metric::GpuTemperature => {
                    featured_opts.push((base, format!("{} {l_temp}", gpu_label_prefix(dev))))
                }
                Metric::GpuMemory => {
                    featured_opts.push((base, format!("{} {l_vram}", gpu_label_prefix(dev))))
                }
                Metric::GpuClock => {
                    featured_opts.push((base, format!("{} {l_clock}", gpu_label_prefix(dev))))
                }
                Metric::GpuPower => {
                    featured_opts.push((base, format!("{} {l_power}", gpu_label_prefix(dev))))
                }
                Metric::GpuFan => {
                    featured_opts.push((base, format!("{} {l_fan}", gpu_label_prefix(dev))))
                }
                Metric::Memory => featured_opts.push((base, format!("{l_mem} {l_usage}"))),
                Metric::MemoryUsed => featured_opts.push((base, format!("{l_mem} {l_used}"))),
                Metric::DiskActive => featured_opts.push((base, format!("{l_disk} {l_active}"))),
                Metric::DiskTemperature => featured_opts.push((base, format!("{l_disk} {l_temp}"))),
                Metric::Battery => featured_opts.push((base, format!("{l_sys} {l_batt}"))),
                Metric::Uptime => featured_opts.push((base, format!("{l_sys} {l_uptime}"))),
            }
        }
        if alcor.gamebar_show_fps {
            featured_opts.push(("fps".into(), format!("{l_fps} FPS")));
        }
        if alcor.gamebar_show_low_fps {
            featured_opts.push(("fps_low".into(), format!("{l_fps} 1% Low")));
        }
        let rtss_status = alcor_rtss::status(&alcor.rtss);
        let rtss_live = alcor.rtss.enabled && rtss_status.is_connected();
        if rtss_live {
            if alcor.rtss.show_frametime {
                featured_opts.push((
                    "fps_frametime".into(),
                    format!("{l_fps} {}", label("components.metrics.fpsFrametime")),
                ));
            }
            if alcor.rtss.show_low_01_fps {
                featured_opts.push(("fps_low_01".into(), format!("{l_fps} 0.1% Low")));
            }
            if alcor.rtss.show_avg_fps {
                featured_opts.push((
                    "fps_avg".into(),
                    format!("{l_fps} {}", label("components.metrics.fpsAvg")),
                ));
            }
        }
        if featured_opts.is_empty() {
            featured_opts.push(("cpu".into(), format!("CPU {l_usage}")));
        }

        let p = self.nav.palette;
        let dock = alcor.desktop_chart_dock;
        let dock_enabled = dock.is_enabled();

        // 1. Modular Zones & Layout card (Curve Dock + Numbers Columns + Ratio + Gap + Size Preset + Font Scale + Reset)
        let dock_opts = ChartDock::ALL;
        let dock_labels = vec![
            label("components.alcor.desk.dockOff"),
            label("components.alcor.desk.dockRight"),
            label("components.alcor.desk.dockLeft"),
            label("components.alcor.desk.dockTop"),
            label("components.alcor.desk.dockBottom"),
        ];
        let dock_sel = dock_opts.iter().position(|d| *d == dock).or(Some(1));
        let dock_ctrl = self.select(
            "alcor-desk-dock",
            label("components.alcor.desk.dockLabel"),
            dock_labels.clone(),
            dock_sel,
            desk_off,
            move |this, idx, window, cx| {
                let next_dock = dock_opts[idx];
                this.send_alcor_update(
                    |a| {
                        a.desktop_chart_dock = next_dock;
                        a.desktop_show_chart = next_dock.is_enabled();
                    },
                    window,
                    cx,
                );
            },
            cx,
        );

        let col_vals: &[u8] = &[0, 1, 2, 3, 4];
        let col_labels = vec![
            label("components.alcor.desk.colsAuto"),
            tr!("components.alcor.desk.colsN", n = 1),
            tr!("components.alcor.desk.colsN", n = 2),
            tr!("components.alcor.desk.colsN", n = 3),
            tr!("components.alcor.desk.colsN", n = 4),
        ];
        let col_sel = col_vals
            .iter()
            .position(|v| *v == alcor.desktop_metrics_cols)
            .or(Some(0));
        let col_ctrl = self.select(
            "alcor-desk-cols",
            label("components.alcor.desk.colsLabel"),
            col_labels.clone(),
            col_sel,
            desk_off,
            move |this, idx, window, cx| {
                let c = col_vals[idx];
                this.send_alcor_update(|a| a.desktop_metrics_cols = c, window, cx);
            },
            cx,
        );

        let gap_vals: &[u8] = &[0, 4, 8, 12, 16, 24];
        let gap_labels: Vec<String> = gap_vals
            .iter()
            .map(|&g| tr!("components.alcor.desk.gapPx", px = g))
            .collect();
        let gap_sel = gap_vals
            .iter()
            .position(|v| *v == alcor.desktop_section_gap)
            .or(Some(2));
        let gap_ctrl = self.select(
            "alcor-desk-gap",
            label("components.alcor.desk.gapLabel"),
            gap_labels,
            gap_sel,
            desk_off || !dock_enabled,
            move |this, idx, window, cx| {
                let g = gap_vals[idx];
                this.send_alcor_update(|a| a.desktop_section_gap = g, window, cx);
            },
            cx,
        );

        let cur_ratio = alcor.desktop_left_ratio_pct.clamp(30, 70);
        let ratio_disabled = desk_off || !dock_enabled;
        let ratio_stepper = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .when(ratio_disabled, |d| d.opacity(0.45))
            .child(
                self.btn_small("alcor-desk-ratio-dec", "−", None, Tone::Plain)
                    .disabled(ratio_disabled || cur_ratio <= 30)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let next = cur_ratio.saturating_sub(5).max(30);
                        this.send_alcor_update(|a| a.desktop_left_ratio_pct = next, window, cx);
                    })),
            )
            .child(
                div()
                    .min_w(px(96.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(p.stroke_strong)
                    .bg(p.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(theme::font(12.5))
                    .text_color(if ratio_disabled { p.muted } else { p.ink })
                    .child(tr!(
                        "components.alcor.desk.ratio",
                        left = cur_ratio,
                        right = 100u8.saturating_sub(cur_ratio)
                    )),
            )
            .child(
                self.btn_small("alcor-desk-ratio-inc", "+", None, Tone::Plain)
                    .disabled(ratio_disabled || cur_ratio >= 70)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let next = (cur_ratio + 5).min(70);
                        this.send_alcor_update(|a| a.desktop_left_ratio_pct = next, window, cx);
                    })),
            );

        let scale_vals: &[u8] = &[85, 100, 115, 130];
        let scale_labels: Vec<String> = scale_vals
            .iter()
            .map(|&pct| tr!("components.alcor.desk.fontScale", pct = pct))
            .collect();
        let scale_sel = scale_vals
            .iter()
            .position(|v| *v == alcor.desktop_font_scale_pct)
            .or(Some(1));
        let scale_ctrl = self.select(
            "alcor-desk-font-scale",
            label("components.alcor.desk.fontScaleLabel"),
            scale_labels,
            scale_sel,
            desk_off,
            move |this, idx, window, cx| {
                let fs = scale_vals[idx];
                this.send_alcor_update(|a| a.desktop_font_scale_pct = fs, window, cx);
            },
            cx,
        );

        let size_presets: &[(Option<f32>, &str)] = &[
            (None, "components.alcor.desk.sizeAuto"),
            (Some(380.0), "components.alcor.desk.sizeCompact"),
            (Some(540.0), "components.alcor.desk.sizeStandard"),
            (Some(720.0), "components.alcor.desk.sizeWide"),
        ];
        let size_labels: Vec<String> = size_presets.iter().map(|(_, k)| label(k)).collect();
        let size_sel = match alcor.desktop_custom_width {
            None if alcor.desktop_custom_height.is_none() => Some(0),
            Some(w) if (w - 380.0).abs() <= 20.0 && alcor.desktop_custom_height.is_none() => {
                Some(1)
            }
            Some(w) if (w - 540.0).abs() <= 20.0 && alcor.desktop_custom_height.is_none() => {
                Some(2)
            }
            Some(w) if (w - 720.0).abs() <= 20.0 && alcor.desktop_custom_height.is_none() => {
                Some(3)
            }
            _ => None,
        };
        let size_placeholder = size_sel
            .map(|i| size_labels[i].clone())
            .unwrap_or_else(|| {
                let w = alcor.desktop_custom_width.unwrap_or(480.0).round() as i32;
                match alcor.desktop_custom_height {
                    Some(h) => format!("{w}×{} px", h.round() as i32),
                    None => format!("{w} px"),
                }
            });
        let size_ctrl = self.select(
            "alcor-desk-size-preset",
            size_placeholder,
            size_labels,
            size_sel,
            desk_off,
            move |this, idx, window, cx| {
                let w = size_presets[idx].0;
                this.send_alcor_update(
                    |a| {
                        a.desktop_custom_width = w;
                        a.desktop_custom_height = None;
                    },
                    window,
                    cx,
                );
            },
            cx,
        );

        let is_layout_default = dock == ChartDock::Right
            && alcor.desktop_metrics_cols == 0
            && alcor.desktop_left_ratio_pct == 42
            && alcor.desktop_section_gap == 8
            && alcor.desktop_font_scale_pct == 100
            && alcor.desktop_custom_width.is_none()
            && alcor.desktop_custom_height.is_none();
        let reset_btn = self
            .btn_small(
                "alcor-desk-size-reset",
                label("components.alcor.desk.resetDefault"),
                None,
                Tone::Plain,
            )
            .disabled(desk_off || is_layout_default)
            .on_click(cx.listener(|this, _, window, cx| {
                this.send_alcor_update(
                    |a| {
                        a.desktop_chart_dock = ChartDock::Right;
                        a.desktop_show_chart = true;
                        a.desktop_metrics_cols = 0;
                        a.desktop_left_ratio_pct = 42;
                        a.desktop_section_gap = 8;
                        a.desktop_font_scale_pct = 100;
                        a.desktop_custom_width = None;
                        a.desktop_custom_height = None;
                    },
                    window,
                    cx,
                );
            }))
            .into_any_element();

        let layout_body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(dock_ctrl)
                    .child(col_ctrl)
                    .child(gap_ctrl),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(ratio_stepper)
                    .child(size_ctrl)
                    .child(scale_ctrl)
                    .child(reset_btn),
            )
            .into_any_element();
        let layout_title = label("components.alcor.desk.layoutTitle");
        let layout_desc = label("components.alcor.desk.layoutDesc");
        let mut layout_terms = vec![layout_title.clone(), layout_desc.clone()];
        layout_terms.extend(dock_labels);
        layout_terms.extend(col_labels);
        let layout_card = SectionCard::new(
            self.setting_card(
                "alcor-desk-layout-card",
                self.glyph("PanelIcon"),
                layout_title,
                Some(layout_desc.into_any_element()),
                None,
                Vec::new(),
                Some(layout_body),
            ),
            layout_terms,
        )
        .disabled(desk_off);

        // 2. Curve Zone Metrics multi-select card (1..=4 simultaneous curves)
        let active_charts: Vec<String> = if alcor.desktop_featured_charts.is_empty() {
            vec![alcor.gamebar_featured.clone()]
        } else {
            alcor.desktop_featured_charts.clone()
        };
        let chart_disabled = desk_off || !dock_enabled;
        let at_max_charts = active_charts.len() >= 4;
        let chart_chips: Vec<AnyElement> = featured_opts
            .iter()
            .enumerate()
            .map(|(idx, (key, lbl))| {
                let checked = active_charts
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(key));
                let cannot_uncheck = checked && active_charts.len() <= 1;
                let cannot_check = !checked && at_max_charts;
                let chip_disabled = chart_disabled || cannot_uncheck || cannot_check;
                let key_owned = key.clone();
                Button::new(SharedString::from(format!("alcor-desk-chart-chip-{idx}")))
                    .h(px(OPTION))
                    .px(px(8.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_start()
                    .gap(px(8.))
                    .text_size(theme::font(13.))
                    .text_color(if chip_disabled { p.muted } else { p.ink })
                    .when(chip_disabled, |b| b.opacity(0.55))
                    .role(Role::CheckBox)
                    .aria_toggled(if checked {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .when(!chip_disabled, |b| {
                        b.hover(move |s| s.bg(p.hover))
                            .active(move |s| s.bg(p.press))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let k = key_owned.clone();
                                this.send_alcor_update(
                                    |a| {
                                        if a.desktop_featured_charts.is_empty() {
                                            a.desktop_featured_charts
                                                .push(a.gamebar_featured.clone());
                                        }
                                        if let Some(pos) = a
                                            .desktop_featured_charts
                                            .iter()
                                            .position(|x| x.eq_ignore_ascii_case(&k))
                                        {
                                            if a.desktop_featured_charts.len() > 1 {
                                                a.desktop_featured_charts.remove(pos);
                                            }
                                        } else if a.desktop_featured_charts.len() < 4 {
                                            a.desktop_featured_charts.push(k);
                                        }
                                        if let Some(first) = a.desktop_featured_charts.first() {
                                            a.gamebar_featured = first.clone();
                                        }
                                    },
                                    window,
                                    cx,
                                );
                            }))
                    })
                    .child(self.check_box(checked, chip_disabled))
                    .child(lbl.clone())
                    .into_any_element()
            })
            .collect();
        let charts_title = label("components.alcor.desk.chartsTitle");
        let charts_desc = tr!(
            "components.alcor.desk.chartsDesc",
            count = active_charts.len()
        );
        let chart_card = SectionCard::new(
            self.setting_card(
                "alcor-desk-chart-card",
                self.glyph("ChartLineIcon"),
                charts_title.clone(),
                Some(charts_desc.clone().into_any_element()),
                None,
                Vec::new(),
                Some(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(12.))
                        .gap_y(px(4.))
                        .children(chart_chips)
                        .into_any_element(),
                ),
            ),
            [charts_title, charts_desc],
        )
        .disabled(chart_disabled);

        // 3. Appearance & Transparency (theme + opacity + pure transparent in one card)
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
        let pure_cb = self.alcor_check_item(
            "alcor-desk-pure-transparent",
            pure_lbl.clone(),
            alcor.desktop_transparent,
            desk_off,
            |a, v| a.desktop_transparent = v,
            cx,
        );
        let appearance_lbl = label("components.alcor.desk.appearance");
        let appearance_card = SectionCard::new(
            self.setting(
                "alcor-desk-appearance",
                self.glyph("ThemeIcon"),
                appearance_lbl.clone(),
                None,
                None,
                vec![bg_ctrl, opacity_ctrl, pure_cb],
            ),
            [
                appearance_lbl,
                pure_lbl,
                label("components.alcor.desk.theme"),
            ],
        )
        .disabled(desk_off);

        // 4. Desktop Monitor toggle toast popup (position + stay duration)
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

        // 5. Hotkey (always stays enabled so user can toggle Desktop Monitor back on with hotkey)
        let toggle_hk_lbl = label("components.alcor.desk.toggleHotkey");
        let hk_card = SectionCard::new(
            self.setting(
                "alcor-desk-hotkey-card",
                self.glyph("KeyboardIcon"),
                toggle_hk_lbl.clone(),
                None,
                None,
                self.alcor_hotkey_controls(
                    "alcor-hk-desk",
                    AlcorHotkeySlot::DesktopToggle,
                    &alcor.gamebar_hotkey,
                    false,
                    window,
                    cx,
                ),
            ),
            [toggle_hk_lbl],
        );

        vec![
            layout_card,
            chart_card,
            appearance_card,
            behavior_card,
            desk_toast_card,
            hk_card,
        ]
    }

    /// Adaptive live layout & ordering preview bar for Desktop Monitor (mirrors dock, ratio,
    /// columns, and multi-curve slots) and Taskbar Monitor (horizontal reading strip).
    pub(super) fn alcor_order_preview_bar(
        &self,
        monitor: Monitor,
        kind_keys: &[String],
        chosen: &[Reading],
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.nav.palette;
        let alcor = &self.held.settings.alcor;
        let rtss_live =
            alcor.rtss.enabled && alcor_rtss::status(&alcor.rtss).is_connected();

        let cat_name = |k: &str| -> String {
            match k {
                "fps" => label("components.metrics.fpsGroup"),
                other => label(&format!("components.metrics.group.{other}")),
            }
        };

        let reset_btn = self
            .btn_small(
                SharedString::from(format!(
                    "alcor-order-reset-{}",
                    if monitor == Monitor::Desktop { "desk" } else { "tb" }
                )),
                label("components.alcor.order.resetOrder"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if monitor == Monitor::Desktop {
                    let def = AlcorSettings::default();
                    this.send_alcor_update(
                        |a| {
                            a.desktop_cat_order = def.desktop_cat_order;
                            a.desktop_fps_order = def.desktop_fps_order;
                        },
                        window,
                        cx,
                    );
                }
                this.arrange_readings(monitor, Vec::new(), window, cx);
            }))
            .into_any_element();

        if monitor == Monitor::Taskbar {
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
            return div()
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
                .into_any_element();
        }

        // Desktop Monitor proportional & dock-aware miniature layout preview!
        let kinds = arranged(&self.held.settings.desktop_monitor.order);
        let mut active_cats: Vec<(usize, String)> = Vec::new();
        for key_str in kind_keys {
            let active = if key_str == "fps" {
                alcor.gamebar_show_fps
                    || alcor.gamebar_show_low_fps
                    || (rtss_live
                        && (alcor.rtss.show_frametime
                            || alcor.rtss.show_low_01_fps
                            || alcor.rtss.show_avg_fps
                            || alcor.rtss.show_api))
            } else if let Some(kind) = kinds.iter().find(|k| k.key == key_str.as_str()) {
                chosen.iter().any(|r| kind.metrics.contains(&r.metric))
            } else {
                false
            };
            if active {
                active_cats.push((active_cats.len() + 1, cat_name(key_str)));
            }
        }

        let dock = alcor.desktop_chart_dock;
        let ratio = alcor.desktop_left_ratio_pct.clamp(30, 70);
        let cols_preview = match alcor.desktop_metrics_cols {
            0 => if !dock.is_enabled() || dock.is_vertical_split() { 2 } else { 1 },
            n => (n as usize).clamp(1, 4),
        };
        let chart_names: Vec<String> = {
            let src = if alcor.desktop_featured_charts.is_empty() {
                vec![alcor.gamebar_featured.clone()]
            } else {
                alcor.desktop_featured_charts.clone()
            };
            src.into_iter()
                .take(4)
                .map(|k| {
                    let base = k.split(['@', ':']).next().unwrap_or(&k);
                    match base {
                        "fps" => "FPS".into(),
                        "fps_low" => "1% Low".into(),
                        "fps_frametime" => label("components.metrics.fpsFrametime"),
                        "fps_low_01" => "0.1% Low".into(),
                        "fps_avg" => label("components.metrics.fpsAvg"),
                        "cpu" => "CPU".into(),
                        "gpu" => "GPU".into(),
                        "memory" => label("components.alcor.desk.catMemory"),
                        "disk" => label("components.alcor.desk.catDisk"),
                        "network" => label("components.alcor.desk.catNetwork"),
                        _ => base.to_uppercase(),
                    }
                })
                .collect()
        };

        let num_box = div()
            .p(px(6.))
            .rounded(px(5.))
            .border_1()
            .border_color(p.stroke_strong)
            .bg(p.control)
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(tr!(
                        "components.alcor.order.numbersZone",
                        cols = cols_preview
                    )),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(cols_preview as u16)
                    .gap(px(4.))
                    .children(if active_cats.is_empty() {
                        vec![
                            div()
                                .text_size(theme::font(11.))
                                .text_color(p.muted)
                                .child(label("components.alcor.order.empty"))
                                .into_any_element(),
                        ]
                    } else {
                        active_cats
                            .into_iter()
                            .map(|(n, name)| {
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(p.accent.opacity(0.13))
                                    .text_size(theme::font(11.))
                                    .text_color(p.ink)
                                    .truncate()
                                    .child(format!("{n} {name}"))
                                    .into_any_element()
                            })
                            .collect()
                    }),
            );

        let curve_box = div()
            .p(px(6.))
            .rounded(px(5.))
            .border_1()
            .border_color(p.accent.opacity(0.45))
            .bg(p.accent.opacity(0.08))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.accent)
                    .child(tr!(
                        "components.alcor.order.curvesZone",
                        count = chart_names.len()
                    )),
            )
            .child(
                div()
                    .flex()
                    .when(dock.is_horizontal_split() && chart_names.len() < 4, |d| {
                        d.flex_col()
                    })
                    .flex_wrap()
                    .gap(px(4.))
                    .children(chart_names.into_iter().map(|name| {
                        div()
                            .flex_1()
                            .min_w(px(56.))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(p.accent.opacity(0.16))
                            .text_size(theme::font(11.))
                            .text_color(p.ink)
                            .truncate()
                            .child(format!("∿ {name}"))
                    })),
            );

        let left_frac = ratio as f32 / 100.0;
        let right_frac = (100 - ratio) as f32 / 100.0;
        let diagram = match dock {
            ChartDock::Off => div().w_full().child(num_box),
            ChartDock::Right => div()
                .w_full()
                .flex()
                .items_stretch()
                .gap(px(6.))
                .child(div().w(gpui::relative(left_frac)).min_w_0().child(num_box))
                .child(div().w(gpui::relative(right_frac)).min_w_0().child(curve_box)),
            ChartDock::Left => div()
                .w_full()
                .flex()
                .items_stretch()
                .gap(px(6.))
                .child(div().w(gpui::relative(right_frac)).min_w_0().child(curve_box))
                .child(div().w(gpui::relative(left_frac)).min_w_0().child(num_box)),
            ChartDock::Bottom => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(num_box)
                .child(curve_box),
            ChartDock::Top => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(curve_box)
                .child(num_box),
        };

        div()
            .p(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .flex()
            .flex_col()
            .gap(px(8.))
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
                            .child(label("components.alcor.order.desktopPreview")),
                    )
                    .child(reset_btn),
            )
            .child(diagram)
            .into_any_element()
    }

    fn popup_position_select(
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

    fn popup_duration_select(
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

        let mut ctrls = vec![pos_ctrl, dur_ctrl];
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
            ctrls.push(self.select(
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
            ));
        }

        SectionCard::new(
            self.setting(
                id,
                self.glyph("BellIcon"),
                title,
                Some(desc.into_any_element()),
                None,
                ctrls,
            ),
            terms,
        )
        .disabled(disabled)
    }

    /// Taskbar Monitor mouse interaction controls (merged into one compact card).
    pub(super) fn alcor_taskbar_interaction_cards(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let alcor = self.held.settings.alcor.clone();
        let disabled = !self.held.settings.taskbar_monitor.enabled;
        vec![self.alcor_checkbox_card(
            "alcor-tb-interactions",
            "PointerIcon",
            label("components.alcor.interaction.title"),
            None,
            Vec::new(),
            vec![
                self.alcor_check_item(
                    "alcor-tb-disable-hover",
                    label("components.alcor.interaction.disableHover"),
                    alcor.taskbar_disable_hover_panel,
                    disabled,
                    |a, v| a.taskbar_disable_hover_panel = v,
                    cx,
                ),
                self.alcor_check_item(
                    "alcor-tb-disable-left",
                    label("components.alcor.interaction.disableLeft"),
                    alcor.taskbar_disable_left_click,
                    disabled,
                    |a, v| a.taskbar_disable_left_click = v,
                    cx,
                ),
                self.alcor_check_item(
                    "alcor-tb-disable-right",
                    label("components.alcor.interaction.disableRight"),
                    alcor.taskbar_disable_right_click,
                    disabled,
                    |a, v| a.taskbar_disable_right_click = v,
                    cx,
                ),
            ],
        )]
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
            self.alcor_checkbox_card(
                "alcor-media-interactions",
                "PointerIcon",
                label("components.alcor.interaction.title"),
                None,
                Vec::new(),
                vec![
                    self.alcor_check_item(
                        "alcor-media-disable-hover",
                        label("components.alcor.interaction.disableHover"),
                        m.disable_hover_flyout,
                        !m.enabled,
                        |a, v| a.media.disable_hover_flyout = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-disable-left",
                        label("components.alcor.interaction.disableLeftMedia"),
                        m.disable_left_click_switch,
                        !m.enabled,
                        |a, v| a.media.disable_left_click_switch = v,
                        cx,
                    ),
                    self.alcor_check_item(
                        "alcor-media-disable-right",
                        label("components.alcor.interaction.disableRight"),
                        m.disable_right_click_panel,
                        !m.enabled,
                        |a, v| a.media.disable_right_click_panel = v,
                        cx,
                    ),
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
                vec![pos_ctrl, dur_ctrl],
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
            .disabled(!hw_supported)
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
            .disabled(!is_active)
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
                .disabled(replay_off)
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
        let quality_title = label("components.alcor.replay.quality");
        let quality_card = SectionCard::new(
            self.setting(
                "alcor-replay-quality-card",
                self.glyph("GaugeIcon"),
                quality_title.clone(),
                None,
                None,
                quality_ctrls,
            ),
            [quality_title, res_lbl, br_lbl, custom_lbl],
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
            .disabled(replay_off)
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
        let mic_lbl = label("components.alcor.replay.mixMic");
        let mic_cb = self.alcor_check_item(
            "alcor-replay-mic",
            mic_lbl.clone(),
            rep.capture_mic,
            replay_off,
            |a, v| a.replay.capture_mic = v,
            cx,
        );
        let color_audio_title = label("components.alcor.replay.colorAudio");
        let color_audio_card = SectionCard::new(
            self.setting(
                "alcor-replay-color-audio",
                self.glyph("SoundIcon"),
                color_audio_title.clone(),
                Some(label("components.alcor.replay.colorAudioDesc").into_any_element()),
                None,
                vec![hdr_ctrl, mic_cb],
            ),
            [color_audio_title, "HDR".into(), mic_lbl],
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
        let export_btn = self
            .btn_small(
                "alcor-replay-export-dir",
                change_lbl.clone(),
                None,
                Tone::Plain,
            )
            .disabled(replay_off)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorPickReplayDir { is_temp: false },
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();
        let temp_btn = self
            .btn_small("alcor-replay-temp-dir", change_lbl, None, Tone::Plain)
            .disabled(temp_disabled)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorPickReplayDir { is_temp: true },
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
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
        let hotkeys_card = SectionCard::new(
            self.setting_card(
                "alcor-replay-hotkeys",
                self.glyph("KeyboardIcon"),
                hotkeys_title.clone(),
                None,
                None,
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
            quality_card,
            dur_card,
            buf_card,
            color_audio_card,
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
        let hk_card = SectionCard::new(
            self.setting(
                "alcor-shot-hotkey",
                self.glyph("KeyboardIcon"),
                hk_title.clone(),
                Some(hk_desc.clone().into_any_element()),
                None,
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
        let pick_dir_btn = self
            .btn_small(
                "alcor-shot-pick-dir",
                label("components.alcor.replay.change"),
                None,
                Tone::Plain,
            )
            .disabled(shot_off)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorPickScreenshotDir,
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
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
            .child(pick_dir_btn);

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
        // Enable -> Capture Params -> Storage & Actions -> Toast Popup -> Hotkey
        vec![enable_card, capture_card, output_card, toast_card, hk_card]
    }
}
