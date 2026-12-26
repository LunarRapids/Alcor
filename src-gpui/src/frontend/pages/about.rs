//! About page (Alcor-inspired): Alcor brand header with live hundred-dot CPU pulse,
//! GitHub Releases update sniffing status & controls, onboarding guide trigger,
//! GitHub project & support links, logs folder, license, third-party notices,
//! upstream acknowledgments, and Quit action.
use super::*;
use crate::app_command::{AppCommand, RequestMeta};
use crate::frontend::widgets::{Tone, service_connected};

const CONTENT: f32 = 760.;

impl Desktop {
    pub(in crate::frontend) fn poll_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.nav.page_epoch;
        if self.nav.about_epoch != Some(epoch) {
            self.nav.about_epoch = Some(epoch);
            if !self.held.privilege.came() {
                self.request(
                    AppCommand::PrivilegedServiceStatus,
                    Some(Answer::Privilege),
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }
            if !self.held.administrator.came() {
                self.request(
                    AppCommand::AdministratorStatus,
                    Some(Answer::Administrator),
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }
            if self.held.updates.get().is_none() {
                self.request(
                    AppCommand::UpdateStatus,
                    Some(Answer::Updates),
                    RequestMeta::default(),
                    window,
                    cx,
                );
            }
        }
    }

    pub(in crate::frontend) fn about_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side_width = if self.navigation_at_top(window) {
            0.
        } else {
            self.visible_side_nav_width(window)
        };
        let narrow = f32::from(window.viewport_size().width) - side_width < 600.;
        let p = self.nav.palette;

        let elevated = self.held.info.elevated;
        let service_ready = self.held.privilege.get().is_some_and(service_connected);
        let (perm_label, perm_tone) = if elevated {
            (label("shell.elevation.admin"), "ok")
        } else if service_ready {
            (label("shell.elevation.service"), "ok")
        } else {
            (label("shell.elevation.standard"), "off")
        };

        let renderer_label = match window.gpu_specs() {
            Some(specs) if specs.is_software_emulated => {
                label("settings.about.hero.rendererWarp")
            }
            Some(specs) if !specs.device_name.trim().is_empty() => {
                format!("Direct3D 11 ({})", specs.device_name.trim())
            }
            _ => "Direct3D 11".to_string(),
        };
        let version_pill = div()
            .px(px(8.))
            .py(px(2.))
            .rounded(px(999.))
            .bg(p.accent.opacity(if p.dark { 0.20 } else { 0.12 }))
            .text_size(theme::font(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.accent)
            .child(format!("v{}", env!("CARGO_PKG_VERSION")));

        // 1. Compact elevated Hero banner: Alcor + version/privilege pills, inline graphics renderer
        //    on the subtitle line, and live 100-dot CPU pulse matrix.
        let hero = div()
            .border_1()
            .border_color(p.accent.opacity(if p.dark { 0.24 } else { 0.20 }))
            .rounded(px(10.))
            .bg(p.layer)
            .overflow_hidden()
            .child(
                div()
                    .px(px(20.))
                    .py(px(18.))
                    .bg(p.accent.opacity(if p.dark { 0.06 } else { 0.035 }))
                    .flex()
                    .when(narrow, |d| d.flex_col().items_start())
                    .when(!narrow, |d| d.items_center().justify_between())
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(widgets::logo(56.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(theme::font(22.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.ink)
                                                    .child("Alcor"),
                                            )
                                            .child(version_pill)
                                            .child(self.state_pill(perm_label, perm_tone)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .min_w_0()
                                            .child(
                                                icon("GpuIcon", p.muted)
                                                    .size(px(13.))
                                                    .flex_shrink_0(),
                                            )
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.5))
                                                    .text_color(p.muted)
                                                    .flex_shrink_0()
                                                    .child(label("settings.about.hero.renderer")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(theme::font(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.ink)
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(renderer_label),
                                            ),
                                    ),
                            ),
                    )
                    .when(!narrow, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .child(hundred::hundred("about-hundred", 64., self, window, cx)),
                        )
                    }),
            );

        // 2. Updates card (sniffs GitHub Releases at https://github.com/LunarRapids/Alcor).
        let update_card = self.update_status_card(window, cx).element;

        // 2b. What's New entry + post-update popup preference.
        let whats_new_card = self.setting(
            "about-whats-new",
            self.glyph("NotesIcon"),
            label("settings.update.whatsNew.title"),
            Some(
                div()
                    .child(label("settings.update.whatsNew.desc"))
                    .into_any_element(),
            ),
            None,
            vec![
                self.btn(
                    "about-open-whats-new",
                    label("settings.update.whatsNew.view"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_dialog("whatsnew", json!({}), window, cx)
                }))
                .into_any_element(),
                self.setting_toggle(
                    "aboutWhatsNewToggle",
                    "settings.update.whatsNew.title",
                    self.held.settings.whats_new,
                    |enabled| AppCommand::SetWhatsNew { enabled },
                    window,
                    cx,
                ),
            ],
        );

        // 3. First-run onboarding guide re-entry + App Log directory.
        let onboarding_card = self.setting(
            "about-onboarding",
            self.glyph("SparkleIcon"),
            label("settings.about.onboarding.title"),
            Some(
                div()
                    .child(label("settings.about.onboarding.desc"))
                    .into_any_element(),
            ),
            None,
            vec![
                self.btn(
                    "about-open-onboarding",
                    label("settings.about.onboarding.open"),
                    Some("GoToIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_dialog("onboarding", json!({ "step": 0, "dir": 0 }), window, cx)
                }))
                .into_any_element(),
            ],
        );

        let log_card = self.setting(
            "about-logs",
            self.glyph("FolderIcon"),
            label("settings.about.log.title"),
            Some(
                div()
                    .child(label("settings.about.log.desc"))
                    .into_any_element(),
            ),
            None,
            vec![
                self.btn(
                    "about-open-logs",
                    label("settings.about.log.open"),
                    Some("FolderIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request(
                        AppCommand::OpenLogDir,
                        None,
                        RequestMeta::default(),
                        window,
                        cx,
                    )
                }))
                .into_any_element(),
            ],
        );

        // 4. GitHub repository, releases, issues & upstream open-source acknowledgments.
        let repo_card = self.setting(
            "about-repo",
            self.glyph("GlobeIcon"),
            label("settings.about.links.repository.title"),
            Some(
                div()
                    .child("https://github.com/LunarRapids/Alcor")
                    .into_any_element(),
            ),
            None,
            vec![
                self.btn(
                    "about-open-repo",
                    label("settings.about.openRepo"),
                    Some("ExternalIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request(
                        AppCommand::OpenRepository,
                        None,
                        RequestMeta::default(),
                        window,
                        cx,
                    )
                }))
                .into_any_element(),
                self.btn(
                    "about-open-releases",
                    label("settings.about.links.repository.releases"),
                    Some("ReleaseIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request(
                        AppCommand::OpenProjectPage {
                            page: "releases".into(),
                        },
                        None,
                        RequestMeta::default(),
                        window,
                        cx,
                    )
                }))
                .into_any_element(),
                self.btn(
                    "about-open-issues",
                    label("settings.about.links.repository.issues"),
                    Some("IssueIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request(
                        AppCommand::OpenProjectPage {
                            page: "issues".into(),
                        },
                        None,
                        RequestMeta::default(),
                        window,
                        cx,
                    )
                }))
                .into_any_element(),
            ],
        );

        // 5. Open-source acknowledgments & License + Third-Party Notices.
        let credits_card = self.setting(
            "about-credits",
            self.glyph("DocumentIcon"),
            label("settings.about.credits.title"),
            Some(
                div()
                    .child(label("settings.about.credits.desc"))
                    .into_any_element(),
            ),
            None,
            vec![
                self.btn(
                    "about-license",
                    label("settings.about.license.view"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_dialog("license", json!({}), window, cx)
                }))
                .into_any_element(),
                self.btn(
                    "about-notices",
                    label("settings.about.notices.view"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_dialog("notices", json!({}), window, cx)
                }))
                .into_any_element(),
            ],
        );

        let quit_row = div()
            .flex()
            .items_center()
            .justify_end()
            .pt(px(4.))
            .child(
                self.btn(
                    "about-quit",
                    label("settings.about.quit"),
                    Some("PowerIcon"),
                    Tone::Danger,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request(AppCommand::Quit, None, RequestMeta::default(), window, cx)
                })),
            );

        let body = div()
            .w_full()
            .max_w(px(CONTENT))
            .min_w_0()
            .pt(px(8.))
            .pb(px(32.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(hero)
            .child(update_card)
            .child(whats_new_card)
            .child(onboarding_card)
            .child(repo_card)
            .child(log_card)
            .child(credits_card)
            .child(quit_row);

        let stretch = bounce::Stretch::inside();
        let scroll = self.nav.about_scroll.clone();
        div()
            .size_full()
            .min_h_0()
            .px(px(12.))
            .child(bounce::bouncing(
                "about-bounce",
                &scroll,
                div()
                    .id("about-content")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .flex()
                    .items_start()
                    .justify_center()
                    .pr(px(scrollbar::SIZE))
                    .child(body)
                    .child(
                        scrollbar::scrollbar("about-scrollbar", &scroll, p.dark)
                            .stretch(stretch.clone()),
                    ),
                &stretch,
            ))
            .into_any_element()
    }
}
