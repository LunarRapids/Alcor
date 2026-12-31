//! Right-click control panel for the Taskbar Media Player widget (`Kind::Media`),
//! styled identically to the left Taskbar Monitor control panel (`monitor.rs`):
//! rounded Win11 `p.flyout` surface, segmented opacity picker, colored-dot pill
//! checkboxes that update immediately without closing the panel, and matching
//! footer (`组件设置...` + `关闭播放器组件`).

use super::*;
use crate::app_command::{AppCommand, RequestMeta};
use alcor_app::settings::AlcorMediaSettings;

const KIND_COLUMN: f32 = 64.;
const CHIP_GAP: f32 = 6.;

#[derive(Clone, Debug)]
pub(in crate::frontend) enum MediaChoice {
    Toggle(&'static str),
    Place(crate::settings::TaskbarPlace),
    Settings,
    Hide,
}

impl Flyout {
    pub(super) fn set_media_cfg(&mut self, cfg: AlcorMediaSettings, cx: &mut Context<Self>) {
        if self.media_cfg == cfg {
            return;
        }
        self.media_cfg = cfg;
        cx.notify();
    }

    pub(super) fn media_panel(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let m = &self.media_cfg;
        let caption = |text: String| {
            div()
                .text_size(theme::font(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.muted)
                .child(text)
        };

        let place_opts = [
            (
                crate::settings::TaskbarPlace::Start,
                label("components.taskbar.place.start"),
            ),
            (
                crate::settings::TaskbarPlace::Tray,
                label("components.taskbar.place.tray"),
            ),
        ];
        let place_seg = div()
            .flex()
            .items_center()
            .p(px(2.))
            .rounded(px(7.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.control_face)
            .children(place_opts.into_iter().map(|(val, name)| {
                let on = m.place == val;
                let mut item = self
                    .pressable(
                        SharedString::from(format!("media-place-{val:?}")),
                        name.clone(),
                        Ask::Media(MediaChoice::Place(val)),
                        if on { p.raised } else { p.hover },
                        cx,
                    )
                    .h(px(26.))
                    .px(px(12.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .text_size(theme::font(12.5))
                    .child(name);
                if on {
                    item = item
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.stroke)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink);
                } else {
                    item = item.text_color(p.muted);
                }
                item
            }));

        let taskbar_items: Vec<(&'static str, String, bool)> = vec![
            ("show_artwork", label("components.alcor.media.artwork"), m.show_artwork),
            ("show_title", label("components.alcor.media.songTitle"), m.show_title),
            ("show_artist", label("components.alcor.media.artist"), m.show_artist),
            ("controls_enabled", label("components.alcor.media.controls"), m.controls_enabled),
            ("show_prev_next", label("components.alcor.media.prevNext"), m.show_prev_next),
            ("show_pause_overlay", label("components.alcor.media.pauseDimShort"), m.show_pause_overlay),
            ("hide_when_idle", label("components.alcor.media.hideIdleShort"), m.hide_when_idle),
        ];

        let flyout_items: Vec<(&'static str, String, bool)> = vec![
            ("seekbar_enabled", label("components.alcor.media.seekbar"), m.seekbar_enabled),
            ("repeat_enabled", label("components.alcor.media.repeat"), m.repeat_enabled),
            ("shuffle_enabled", label("components.alcor.media.shuffle"), m.shuffle_enabled),
            ("player_info_enabled", label("components.alcor.media.sourceTag"), m.player_info_enabled),
        ];

        let group_row = |dot_color: Hsla,
                         title: String,
                         items: Vec<(&'static str, String, bool)>,
                         cx: &mut Context<Self>| {
            let chips = items
                .into_iter()
                .map(|(key, label_text, on)| self.media_chip(key, label_text, on, dot_color, p, cx))
                .collect::<Vec<_>>();
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(KIND_COLUMN))
                        .flex_shrink_0()
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(div().size(px(7.)).flex_shrink_0().rounded_full().bg(dot_color))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap(px(CHIP_GAP))
                        .children(chips),
                )
        };

        let row_taskbar = group_row(
            p.accent,
            label("components.alcor.media.panelTaskbar"),
            taskbar_items,
            cx,
        );
        let row_flyout = group_row(
            p.memory,
            label("components.alcor.media.panelFlyout"),
            flyout_items,
            cx,
        );

        let mut footer_button =
            |id: &'static str, glyph: &'static str, name: String, choice: MediaChoice| {
                self.pressable(id, name.clone(), Ask::Media(choice), p.hover, cx)
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(theme::font(12.5))
                    .child(icon(glyph, p.muted).size(px(15.)))
                    .child(name)
            };

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px(px(14.))
                    .pt(px(12.))
                    .pb(px(12.))
                    .child(caption(label("components.alcor.media.panelPlace")).mb(px(8.)))
                    .child(div().flex().child(place_seg))
                    .child(
                        caption(label("components.alcor.media.panelDisplay"))
                            .mt(px(14.))
                            .mb(px(8.)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(row_taskbar)
                            .child(row_flyout),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(p.stroke)
                    .bg(p.layer)
                    .child(footer_button(
                        "media-panel-settings",
                        "SettingsIcon",
                        label("components.alcor.media.panelSettings"),
                        MediaChoice::Settings,
                    ))
                    .child(footer_button(
                        "media-panel-hide",
                        "PowerIcon",
                        label("components.alcor.media.panelHide"),
                        MediaChoice::Hide,
                    )),
            )
    }

    fn media_chip(
        &self,
        key: &'static str,
        text: String,
        on: bool,
        tone: Hsla,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let check = div()
            .size(px(14.))
            .flex_shrink_0()
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .map(|check| {
                if on {
                    check
                        .bg(tone)
                        .child(icon("CheckIcon", widgets::solid(p.flyout)).size(px(11.)))
                } else {
                    check.border_1().border_color(p.stroke_strong)
                }
            });
        self.pressable(
            SharedString::from(format!("media-chip-{key}")),
            text.clone(),
            Ask::Media(MediaChoice::Toggle(key)),
            if on { tone.opacity(0.24) } else { p.hover },
            cx,
        )
        .role(Role::CheckBox)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .h(px(28.))
        .pl(px(7.))
        .pr(px(9.))
        .rounded(px(6.))
        .border_1()
        .border_color(if on { tone.opacity(0.5) } else { p.stroke_strong })
        .when(on, |chip| chip.bg(tone.opacity(0.15)))
        .when(!on, |chip| chip.bg(p.control_face))
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(theme::font(12.5))
        .child(check)
        .child(text)
        .into_any_element()
    }
}

impl Desktop {
    pub(in crate::frontend) fn media_choice(
        &mut self,
        choice: MediaChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match choice {
            MediaChoice::Settings => {
                super::super::dialogs::toasts::mark_opening_components_settings();
                self.open_components("media", window, cx);
                crate::shell::show_main(&self.host);
                return;
            }
            MediaChoice::Hide => {
                let mut next = self.held.settings.alcor.clone();
                next.media.enabled = false;
                self.held.settings.settings.alcor = next.clone();
                self.request(
                    AppCommand::SetAlcorSettings(next),
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
                cx.notify();
                return;
            }
            MediaChoice::Place(place) => {
                let mut next = self.held.settings.alcor.clone();
                next.media.place = place;
                self.held.settings.settings.alcor = next.clone();
                self.held.settings.settings.taskbar_monitor.place =
                    Some(alcor_app::settings::opposite_taskbar_place(place));
                self.request(
                    AppCommand::SetAlcorSettings(next),
                    Some(Answer::Settings),
                    RequestMeta::default(),
                    window,
                    cx,
                );
                cx.notify();
                return;
            }
            MediaChoice::Toggle(key) => {
                let mut next = self.held.settings.alcor.clone();
                match key {
                    "show_artwork" => next.media.show_artwork = !next.media.show_artwork,
                    "show_title" => next.media.show_title = !next.media.show_title,
                    "show_artist" => next.media.show_artist = !next.media.show_artist,
                    "controls_enabled" => next.media.controls_enabled = !next.media.controls_enabled,
                    "show_prev_next" => next.media.show_prev_next = !next.media.show_prev_next,
                    "show_pause_overlay" => {
                        next.media.show_pause_overlay = !next.media.show_pause_overlay
                    }
                    "hide_when_idle" => next.media.hide_when_idle = !next.media.hide_when_idle,
                    "seekbar_enabled" => next.media.seekbar_enabled = !next.media.seekbar_enabled,
                    "repeat_enabled" => next.media.repeat_enabled = !next.media.repeat_enabled,
                    "shuffle_enabled" => next.media.shuffle_enabled = !next.media.shuffle_enabled,
                    "player_info_enabled" => {
                        next.media.player_info_enabled = !next.media.player_info_enabled
                    }
                    _ => {}
                }
                self.held.settings.settings.alcor = next.clone();
                self.request(
                    AppCommand::SetAlcorSettings(next),
                    None,
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }
        }
        self.refresh_tray(cx);
        cx.notify();
    }
}
