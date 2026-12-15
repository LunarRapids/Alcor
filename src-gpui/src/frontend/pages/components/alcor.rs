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
use crate::settings::{AlcorSettings, ToastClickMode};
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

    pub(super) fn alcor_check_item(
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
        let cur_featured = alcor.gamebar_featured.as_str();
        let featured_sel = featured_opts
            .iter()
            .position(|(k, _)| k.eq_ignore_ascii_case(cur_featured))
            .or_else(|| {
                featured_opts.iter().position(|(k, _)| {
                    if let Some((metric_part, suffix)) = cur_featured.split_once(':') {
                        k.starts_with(metric_part)
                            && k.as_bytes().get(metric_part.len()) == Some(&b'@')
                            && k.ends_with(&format!(":{suffix}"))
                    } else {
                        k.starts_with(cur_featured)
                            && matches!(k.as_bytes().get(cur_featured.len()), Some(b'@' | b':'))
                    }
                })
            })
            .or(Some(0));
        let featured_keys: Vec<String> = featured_opts.iter().map(|(k, _)| k.clone()).collect();
        let chart_metric_lbl = label("components.alcor.desk.chartMetric");
        let featured_ctrl = self.select(
            "alcor-desk-featured",
            chart_metric_lbl.clone(),
            featured_opts.into_iter().map(|(_, l)| l).collect(),
            featured_sel,
            desk_off || !alcor.desktop_show_chart,
            move |this, idx, window, cx| {
                if let Some(key) = featured_keys.get(idx).cloned() {
                    this.send_alcor_update(|a| a.gamebar_featured = key, window, cx);
                }
            },
            cx,
        );
        let right_chart_lbl = label("components.alcor.desk.rightChart");
        let chart_toggle = self.toggle(
            "alcor-desk-show-chart",
            right_chart_lbl.clone(),
            alcor.desktop_show_chart,
            desk_off,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.desktop_show_chart = v, window, cx);
            },
            window,
            cx,
        );
        let chart_card = SectionCard::new(
            self.setting(
                "alcor-desk-chart-card",
                self.glyph("ChartIcon"),
                right_chart_lbl.clone(),
                Some(label("components.alcor.desk.rightChartDesc").into_any_element()),
                None,
                vec![featured_ctrl, chart_toggle],
            ),
            [right_chart_lbl, chart_metric_lbl],
        )
        .disabled(desk_off);

        // 2. Appearance & Transparency (theme + opacity + pure transparent in one card)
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

        // 3. Layout Ratio & Font Scale
        let ratio_vals: &[u8] = &[36, 42, 48, 54, 60];
        let ratio_labels: Vec<String> = ratio_vals
            .iter()
            .map(|&l| {
                tr!(
                    "components.alcor.desk.ratio",
                    left = l,
                    right = 100u8.saturating_sub(l)
                )
            })
            .collect();
        let ratio_sel = ratio_vals
            .iter()
            .position(|v| *v == alcor.desktop_left_ratio_pct);
        let ratio_placeholder = ratio_sel
            .map(|i| ratio_labels[i].clone())
            .unwrap_or_else(|| {
                let l = alcor.desktop_left_ratio_pct;
                tr!(
                    "components.alcor.desk.ratio",
                    left = l,
                    right = 100u8.saturating_sub(l)
                )
            });
        let ratio_ctrl = self.select(
            "alcor-desk-ratio",
            ratio_placeholder,
            ratio_labels,
            ratio_sel,
            desk_off || !alcor.desktop_show_chart,
            move |this, idx, window, cx| {
                let r = ratio_vals[idx];
                this.send_alcor_update(|a| a.desktop_left_ratio_pct = r, window, cx);
            },
            cx,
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
        let has_custom_size =
            alcor.desktop_custom_width.is_some() || alcor.desktop_custom_height.is_some();
        let mut size_ctrls = vec![ratio_ctrl, scale_ctrl];
        if has_custom_size {
            size_ctrls.push(
                self.btn_small(
                    "alcor-desk-size-reset",
                    label("components.alcor.desk.resetDefault"),
                    None,
                    Tone::Plain,
                )
                .disabled(desk_off)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.send_alcor_update(
                        |a| {
                            a.desktop_custom_width = None;
                            a.desktop_custom_height = None;
                            a.desktop_left_ratio_pct = 42;
                        },
                        window,
                        cx,
                    );
                }))
                .into_any_element(),
            );
        }
        let ratio_scale_lbl = label("components.alcor.desk.ratioScale");
        let size_card = SectionCard::new(
            self.setting(
                "alcor-desk-size-card",
                self.glyph("PanelIcon"),
                ratio_scale_lbl.clone(),
                Some(label("components.alcor.desk.ratioScaleDesc").into_any_element()),
                None,
                size_ctrls,
            ),
            [ratio_scale_lbl],
        )
        .disabled(desk_off);

        // 4. RTSS High-Precision Frame Rate Sampling (pure data reader; native Alcor UI)
        let rtss_card = self.alcor_rtss_card(&alcor.rtss, rtss_status, window, cx);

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
            chart_card,
            rtss_card,
            appearance_card,
            size_card,
            behavior_card,
            hk_card,
        ]
    }

    fn alcor_rtss_card(
        &self,
        rtss: &crate::settings::AlcorRtssSettings,
        status: alcor_rtss::RtssStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let p = self.nav.palette;
        let (pill_text, pill_tone) = if !rtss.enabled {
            (label("components.alcor.rtss.statusDisabled"), "neutral")
        } else {
            match status {
                alcor_rtss::RtssStatus::Connected { .. } => {
                    (label("components.alcor.rtss.statusConnected"), "ok")
                }
                alcor_rtss::RtssStatus::PausedByPower => {
                    (label("components.alcor.rtss.statusPausedDc"), "warn")
                }
                alcor_rtss::RtssStatus::UacCancelled => {
                    (label("components.alcor.rtss.statusUacCancelled"), "warn")
                }
                alcor_rtss::RtssStatus::NotRunning { .. } => {
                    (label("components.alcor.rtss.statusNotRunning"), "neutral")
                }
                alcor_rtss::RtssStatus::NotInstalled => {
                    (label("components.alcor.rtss.statusNotInstalled"), "neutral")
                }
            }
        };

        let title = label("components.alcor.rtss.title");
        let desc = label("components.alcor.rtss.desc");
        let enabled_toggle = self.toggle(
            "alcor-rtss-enabled",
            title.clone(),
            rtss.enabled,
            false,
            |this, v, window, cx| {
                if v {
                    alcor_rtss::reset_uac_cancelled();
                }
                this.send_alcor_update(|a| a.rtss.enabled = v, window, cx);
            },
            window,
            cx,
        );

        let sub_disabled = !rtss.enabled;
        let auto_cb = self.alcor_check_item(
            "alcor-rtss-auto-manage",
            label("components.alcor.rtss.autoManage"),
            rtss.auto_manage,
            sub_disabled,
            |a, v| {
                if v {
                    alcor_rtss::reset_uac_cancelled();
                }
                a.rtss.auto_manage = v;
            },
            cx,
        );
        let hide_tray_cb = self.alcor_check_item(
            "alcor-rtss-hide-tray",
            label("components.alcor.rtss.hideTray"),
            rtss.hide_tray_icon,
            sub_disabled || !rtss.auto_manage,
            |a, v| a.rtss.hide_tray_icon = v,
            cx,
        );

        let detected_path = alcor_rtss::detect_rtss_exe(&rtss.exe_path)
            .map(|pb| pb.to_string_lossy().into_owned())
            .unwrap_or_else(|| label("components.alcor.rtss.pathNotFound"));
        let path_lbl = label("components.alcor.rtss.pathLabel");
        let pick_btn = self
            .btn_small(
                "alcor-rtss-pick-exe",
                label("components.alcor.replay.change"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    AppCommand::AlcorPickRtssExe,
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();
        let mut path_btns = vec![pick_btn];
        if !rtss.exe_path.trim().is_empty() {
            path_btns.push(
                self.btn_small(
                    "alcor-rtss-reset-exe",
                    label("components.alcor.desk.resetDefault"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    alcor_rtss::reset_uac_cancelled();
                    this.send_alcor_update(|a| a.rtss.exe_path.clear(), window, cx);
                }))
                .into_any_element(),
            );
        }

        let path_row = div()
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
                            .text_color(p.ink)
                            .child(path_lbl.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(detected_path),
                    ),
            )
            .child(div().flex().items_center().gap(px(6.)).children(path_btns));

        let tip_txt = label("components.alcor.rtss.tip");
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(12.))
                    .gap_y(px(4.))
                    .when(sub_disabled, |d| d.opacity(0.55))
                    .child(auto_cb)
                    .child(hide_tray_cb),
            )
            .child(path_row)
            .child(
                div()
                    .text_size(theme::font(11.5))
                    .text_color(p.muted)
                    .child(tip_txt.clone()),
            )
            .into_any_element();

        SectionCard::new(
            self.setting_card(
                "alcor-desk-rtss-card",
                self.glyph("GaugeIcon"),
                title.clone(),
                Some(desc.clone().into_any_element()),
                None,
                vec![self.state_pill(pill_text, pill_tone), enabled_toggle],
                Some(body),
            ),
            [title, desc, path_lbl, tip_txt, "RTSS".into()],
        )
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

    /// Streamlined Lock Keys cards (2 clean cards, zero jargon).
    pub(super) fn alcor_lock_keys_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<SectionCard> {
        let lk = self.held.settings.alcor.lock_keys.clone();
        let dur_vals: &[u32] = &[1500, 2000, 3000];
        let dur_labels = vec![
            label("components.alcor.lockkeys.sec15"),
            label("components.alcor.lockkeys.sec20"),
            label("components.alcor.lockkeys.sec30"),
        ];
        let dur_sel = dur_vals
            .iter()
            .position(|ms| *ms == lk.duration_ms)
            .or(Some(1));
        let dur_ctrl = self.select(
            "alcor-lockkeys-duration",
            label("components.alcor.lockkeys.duration"),
            dur_labels,
            dur_sel,
            !lk.enabled,
            move |this, idx, window, cx| {
                let ms = dur_vals[idx];
                this.send_alcor_update(|a| a.lock_keys.duration_ms = ms, window, cx);
            },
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
                vec![dur_ctrl],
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
                        .child(org_app_cb)
                        .into_any_element(),
                ),
            ),
            [folders_title, export_dir_lbl, cache_dir_lbl, org_app_lbl],
        )
        .disabled(replay_off);

        let toast_opts = [
            ToastClickMode::DesktopOnly,
            ToastClickMode::Always,
            ToastClickMode::Off,
        ];
        let toast_labels = vec![
            label("components.alcor.toastClick.desktopOnly"),
            label("components.alcor.toastClick.always"),
            label("components.alcor.toastClick.off"),
        ];
        let toast_sel = toast_opts
            .iter()
            .position(|m| *m == rep.toast_click_mode)
            .or(Some(0));
        let toast_title = label("components.alcor.toastClick.title");
        let toast_desc = label("components.alcor.toastClick.desc");
        let toast_ctrl = self.select(
            "alcor-replay-toast-click",
            toast_title.clone(),
            toast_labels.clone(),
            toast_sel,
            replay_off,
            move |this, idx, window, cx| {
                let mode = toast_opts[idx];
                this.send_alcor_update(|a| a.replay.toast_click_mode = mode, window, cx);
            },
            cx,
        );
        let mut toast_terms = vec![toast_title.clone(), toast_desc.clone()];
        toast_terms.extend(toast_labels);
        let toast_card = SectionCard::new(
            self.setting(
                "alcor-replay-toast-card",
                self.glyph("BellIcon"),
                toast_title,
                Some(toast_desc.into_any_element()),
                None,
                vec![toast_ctrl],
            ),
            toast_terms,
        )
        .disabled(replay_off);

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

        // 5. Toast Click-to-Reveal (Off / DesktopOnly / Always)
        let toast_opts = [
            ToastClickMode::DesktopOnly,
            ToastClickMode::Always,
            ToastClickMode::Off,
        ];
        let toast_labels = vec![
            label("components.alcor.toastClick.desktopOnly"),
            label("components.alcor.toastClick.always"),
            label("components.alcor.toastClick.off"),
        ];
        let toast_sel = toast_opts
            .iter()
            .position(|m| *m == shot.toast_click_mode)
            .or(Some(0));
        let toast_title = label("components.alcor.toastClick.title");
        let toast_desc = label("components.alcor.toastClick.desc");
        let toast_ctrl = self.select(
            "alcor-shot-toast-click",
            toast_title.clone(),
            toast_labels.clone(),
            toast_sel,
            shot_off,
            move |this, idx, window, cx| {
                let mode = toast_opts[idx];
                this.send_alcor_update(|a| a.screenshot.toast_click_mode = mode, window, cx);
            },
            cx,
        );
        let mut toast_terms = vec![toast_title.clone(), toast_desc.clone()];
        toast_terms.extend(toast_labels);
        let toast_card = SectionCard::new(
            self.setting(
                "alcor-shot-toast-card",
                self.glyph("BellIcon"),
                toast_title,
                Some(toast_desc.into_any_element()),
                None,
                vec![toast_ctrl],
            ),
            toast_terms,
        )
        .disabled(shot_off);

        vec![enable_card, hk_card, capture_card, output_card, toast_card]
    }
}
