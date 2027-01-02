//! Privileges: running as administrator, the privileged service, the kernel
//! sensors and the task manager replacement, with what each card offers.
use alcor_service::taskmgr::TaskmgrState;
use alcor_service::{ManageServiceAction, RepairAction, ServiceState};

use super::super::section_rail::SectionCard;
use super::*;
use crate::frontend::widgets::{ButtonExt, ToastKind, Tone, service_connected, service_state};

/// What the administrator card shows: locale keys for its state and notes,
/// the state's tone and its controls.
#[derive(Debug, PartialEq)]
pub(in crate::frontend) struct AdministratorView {
    pub state: &'static str,
    pub tone: &'static str,
    pub notes: Vec<&'static str>,
    /// Whether "Repair authorization" is offered.
    pub repair: bool,
    pub checked: bool,
    pub disabled: bool,
}

/// `status` is the host's `admin::Status` (none before it arrives or after it
/// failed); `loading` while it is being read, `busy` while a change runs.
pub(in crate::frontend) fn administrator_view(
    status: Option<&alcor_service::admin::Status>,
    loading: bool,
    busy: bool,
    onboarding: bool,
) -> AdministratorView {
    let flag = |of: fn(&alcor_service::admin::Status) -> bool| status.is_some_and(of);
    let (supported, enabled, ready, eligible) = (
        flag(|s| s.supported),
        flag(|s| s.enabled),
        flag(|s| s.ready),
        flag(|s| s.eligible),
    );
    let failed = status.is_some_and(|s| s.error.is_some());
    let working = busy || loading;
    let state = if working {
        "settings.administrator.busy"
    } else if enabled && ready {
        "settings.administrator.authorized"
    } else if enabled {
        "settings.administrator.repair"
    } else {
        "settings.administrator.off"
    };
    let tone = if working {
        "busy"
    } else if ready {
        "ok"
    } else if enabled {
        "warn"
    } else {
        "off"
    };
    let mut notes = vec![
        if flag(|s| s.elevated) {
            "settings.administrator.currentAdmin"
        } else {
            "settings.administrator.currentStandard"
        },
        if onboarding {
            "settings.administrator.afterOnboarding"
        } else {
            "settings.administrator.restart"
        },
    ];
    if status.is_some() && !supported {
        notes.push("settings.administrator.development");
    }
    if supported && !eligible {
        notes.push("settings.administrator.standardAccount");
    }
    AdministratorView {
        state,
        tone,
        notes,
        repair: supported && enabled && (!ready || failed),
        checked: enabled,
        disabled: working || !eligible || (!supported && !enabled),
    }
}

impl Desktop {
    // ---- Privileges -----------------------------------------------------------

    pub(super) fn service_card(&self, cx: &mut Context<Self>) -> SectionCard {
        // Nothing once the status could not be read: the card waits no longer.
        let status = self.held.privilege.get();
        let busy = self.overlay.busy.contains("privilege");
        let checking = !self.held.privilege.came();
        let state = if busy {
            label("settings.privilege.state.busy")
        } else if checking {
            label("settings.privilege.state.checking")
        } else {
            service_state(status)
        };
        let tone = if busy || checking {
            "busy"
        } else {
            match status {
                Some(status) if status.state == ServiceState::NotInstalled => "off",
                Some(status) if service_connected(status) => "ok",
                Some(_) | None => "warn",
            }
        };
        let app = self.held.info.version.as_str();
        let outdated = status
            .and_then(|status| status.version.as_deref())
            .filter(|v| !app.is_empty() && *v != app)
            .map(|v| tr!("settings.privilege.outdated", service = v, app = app));
        let service_error = match status {
            Some(status) if status.incompatible => Some(label("settings.privilege.incompatible")),
            Some(status) => status
                .error
                .as_ref()
                .map(crate::errors::format_service_issue),
            None => None,
        };
        let error = self
            .overlay
            .errors
            .get("privilege")
            .cloned()
            .or(service_error)
            .or(outdated)
            // The state could not be read at all.
            .or_else(|| self.overlay.errors.get("privilegeStatus").cloned());
        // What brings a damaged installation back, where this account may:
        // an update, or a repair that authorizes anew and asks first.
        let repair = status
            .filter(|status| status.state == ServiceState::Broken)
            .and_then(|status| status.repair)
            .map(|repair| match repair {
                RepairAction::Update => ManageServiceAction::Update,
                RepairAction::Repair => ManageServiceAction::Repair,
            });
        let note = label(match status.map(|status| status.state) {
            Some(ServiceState::Broken) if repair.is_some() => "settings.privilege.broken.repair",
            Some(ServiceState::Broken) => "settings.privilege.broken.remove",
            Some(ServiceState::DeletePending) => "settings.privilege.deletePending",
            Some(
                ServiceState::NotInstalled
                | ServiceState::Running
                | ServiceState::Stopped
                | ServiceState::StartPending
                | ServiceState::StopPending
                | ServiceState::Unavailable,
            )
            | None => "settings.privilege.statusDesc",
        });
        let action = |this: &Desktop,
                      id: &str,
                      key: &str,
                      act: ManageServiceAction,
                      cx: &mut Context<Desktop>| {
            this.btn(format!("privilege-{id}"), label(key), None, Tone::Plain)
                .inert(busy || checking)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.manage_service(act, window, cx);
                }))
                .into_any_element()
        };
        let mut controls = vec![
            self.btn(
                "privilege-refresh",
                label("settings.refreshStatus"),
                None,
                Tone::Plain,
            )
            .inert(busy || checking)
            .on_click(cx.listener(|this, _, window, cx| {
                this.overlay.errors.remove("privilege");
                this.overlay.errors.remove("privilegeStatus");
                this.held.forget(&Answer::Privilege);
                this.request(
                    crate::app_command::AppCommand::PrivilegedServiceStatus,
                    Some(Answer::Privilege),
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element(),
        ];
        if let Some(status) = status {
            match status.state {
                ServiceState::NotInstalled => controls.push(action(
                    self,
                    "install",
                    "settings.privilege.install.action",
                    ManageServiceAction::Install,
                    cx,
                )),
                ServiceState::Broken => {
                    // Starting or updating cannot work on what is left;
                    // removing the registration always can.
                    if let Some(repair) = repair {
                        controls.push(action(
                            self,
                            "repair",
                            "settings.privilege.repair.action",
                            repair,
                            cx,
                        ));
                    }
                    controls.push(action(
                        self,
                        "uninstall",
                        "settings.privilege.uninstall.action",
                        ManageServiceAction::Uninstall,
                        cx,
                    ));
                }
                ServiceState::DeletePending => {}
                ServiceState::Running
                | ServiceState::Stopped
                | ServiceState::StartPending
                | ServiceState::StopPending
                | ServiceState::Unavailable => {
                    if status.authorized && status.state == ServiceState::Stopped {
                        controls.push(action(
                            self,
                            "start",
                            "settings.privilege.start",
                            ManageServiceAction::Start,
                            cx,
                        ));
                    }
                    if status.authorized {
                        controls.push(action(
                            self,
                            "update",
                            "settings.privilege.update",
                            ManageServiceAction::Update,
                            cx,
                        ));
                    }
                    controls.push(action(
                        self,
                        "uninstall",
                        "settings.privilege.uninstall.action",
                        ManageServiceAction::Uninstall,
                        cx,
                    ));
                }
            }
        }
        self.feature(
            "privilegedService",
            "ShieldIcon",
            label("common.privilegedService"),
            label("settings.privilege.desc"),
            state,
            tone,
            note.into_any_element(),
            error,
            controls,
            None,
        )
    }

    /// Installs, starts, updates, repairs or removes the service. Installing
    /// and removing ask first, and so does a repair: it authorizes this
    /// account anew, which is confirmed with what an installation grants.
    pub(in crate::frontend) fn manage_service(
        &mut self,
        action: alcor_service::ManageServiceAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.busy.contains("privilege") {
            return;
        }
        let (title, body, confirm) = match action {
            alcor_service::ManageServiceAction::Install => (
                label("settings.privilege.install.title"),
                label("settings.privilege.install.body"),
                "settings.privilege.install.action",
            ),
            alcor_service::ManageServiceAction::Repair => (
                label("settings.privilege.repair.title"),
                format!(
                    "{}\n\n{}",
                    label("settings.privilege.repair.body"),
                    label("settings.privilege.install.body")
                ),
                "settings.privilege.repair.confirm",
            ),
            alcor_service::ManageServiceAction::Uninstall => (
                label("settings.privilege.uninstall.title"),
                label(uninstall_body(
                    self.held.taskmgr.get().map(|status| status.state),
                )),
                "settings.privilege.uninstall.confirm",
            ),
            alcor_service::ManageServiceAction::Update
            | alcor_service::ManageServiceAction::Start => {
                self.service_action(action, window, cx);
                return;
            }
        };
        let danger = action == alcor_service::ManageServiceAction::Uninstall;
        let run = move |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
            this.service_action(action, window, cx)
        };
        self.ask(title, body, label(confirm), danger, run, window, cx);
    }

    /// Says once per run that the service is registered but damaged, with a
    /// way to its card. A crash or an update that was cut short leaves it so,
    /// and Windows then fails to start it at every boot until it is repaired
    /// or removed. The onboarding shows the state itself.
    pub(in crate::frontend) fn notice_service_damage(
        &mut self,
        status: &alcor_service::ServiceStatus,
    ) {
        if status.state != alcor_service::ServiceState::Broken
            || self.overlay.privilege_damage_noticed
            || self
                .overlay
                .modal
                .iter()
                .chain(&self.overlay.below)
                .any(|modal| modal.kind == dialogs::ModalKind::Onboarding)
        {
            return;
        }
        self.overlay.privilege_damage_noticed = true;
        self.toast_with(
            ToastKind::Error,
            label("settings.privilege.broken.notice"),
            12000,
            vec![(
                label("settings.privilege.broken.view"),
                Rc::new(
                    |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                        this.locate_setting("privilege", "privilegedService", window, cx)
                    },
                ),
            )],
        );
    }

    /// Says once per run that the privileged service stopped while Alcor used
    /// it, with a way to its card: the kernel sensors went from readings to
    /// "service unavailable" (`before`, then the sample just taken), not
    /// through a service action of this window's, and the service manager
    /// confirms the stop. A request that outlived its time while the service
    /// kept running loses the readings just as well; the service manager's
    /// answer comes off this thread and is taken up at a later sample, while
    /// the sensors still find no service.
    pub(in crate::frontend) fn notice_service_stop(&mut self, before: Option<&str>) {
        use futures_util::FutureExt;
        let now = self
            .snapshot
            .as_ref()
            .and_then(|s| s.hardware.cpu_sensors.as_ref().map(|c| c.state.as_str()));
        let at = self.snapshot.as_ref().map_or(0, |s| s.timestamp);
        let acted = self.overlay.privilege_acted_at;
        if now != Some("serviceUnavailable")
            || before.is_none()
            || self.overlay.busy.contains("privilege")
            || self.overlay.busy.contains("taskmgr")
            || self.overlay.privilege_stop_noticed
            || !away_from_service_action(acted, at)
        {
            self.overlay.privilege_stop_check = None;
            return;
        }
        let lost = stop_transition(before, now);
        let confirmed = if lost && self.options.fixture.is_some() {
            // A fixture's service state stands for the service manager's.
            stopped(self.held.privilege.get().map(|s| s.state))
        } else {
            if lost {
                self.overlay.privilege_stop_check = Some(smol::unblock(|| {
                    stopped(alcor_service::status().ok().map(|status| status.state))
                }));
            }
            let Some(check) = self.overlay.privilege_stop_check.as_mut() else {
                return;
            };
            let Some(confirmed) = check.now_or_never() else {
                return;
            };
            self.overlay.privilege_stop_check = None;
            confirmed
        };
        if !confirmed {
            return;
        }
        self.overlay.privilege_stop_noticed = true;
        self.toast_with(
            ToastKind::Error,
            label("settings.privilege.stopped"),
            12000,
            vec![(
                label("settings.privilege.broken.view"),
                Rc::new(
                    |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                        this.locate_setting("privilege", "privilegedService", window, cx)
                    },
                ),
            )],
        );
    }

    /// Notes when a service action of this window's ended, in sample time:
    /// the sensors that go with it a moment later are its doing.
    pub(super) fn note_service_action_end(&mut self) {
        if let Some(at) = self.snapshot.as_ref().map(|s| s.timestamp) {
            self.overlay.privilege_acted_at = Some(at);
        }
    }

    /// Runs a service action without asking (the onboarding acts in place).
    pub(in crate::frontend) fn service_action(
        &mut self,
        action: alcor_service::ManageServiceAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.busy.contains("privilege") || self.options.fixture.is_some() {
            return;
        }
        self.overlay.busy.insert("privilege".into());
        self.overlay.errors.remove("privilege");
        self.overlay.privilege_action = Some(action);
        self.request(
            crate::app_command::AppCommand::ManagePrivilegedService { action },
            None,
            crate::app_command::RequestMeta::default(),
            window,
            cx,
        );
    }

    pub(super) fn sensors_card(&self, window: &mut Window, cx: &mut Context<Self>) -> SectionCard {
        let p = self.nav.palette;
        let enabled = self.held.settings.kernel_sensors;
        let busy = self.overlay.busy.contains("sensors");
        let installed = alcor_service::driver::is_driver_installed();
        let raw_state = self
            .snapshot
            .as_ref()
            .and_then(|s| s.hardware.cpu_sensors.as_ref().map(|c| c.state.as_str()))
            .unwrap_or("pending");
        let (status, tone) = if busy {
            (label("settings.sensors.preparing"), "busy")
        } else if !installed && !enabled {
            (label("settings.sensors.notInstalled"), "warn")
        } else if enabled {
            let text = if !installed {
                label("settings.sensors.notInstalled")
            } else {
                alcor_core::i18n::text(&format!("performance.cpu.sensorState.{raw_state}"))
            };
            let t = if !installed {
                "warn"
            } else {
                match raw_state {
                    "ready" => "ok",
                    "pending" => "busy",
                    _ => "warn",
                }
            };
            (text, t)
        } else {
            (label("settings.administrator.off"), "off")
        };
        let driver = self
            .btn(
                "sensor-driver",
                label("settings.sensors.driver"),
                Some("ExternalIcon"),
                Tone::Plain,
            )
            .inert(busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(
                    crate::app_command::AppCommand::OpenSensorDriverPage,
                    None,
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element();
        let redetect = (!installed).then(|| {
            self.btn_small(
                "sensor-driver-redetect",
                label("settings.sensors.redetect"),
                Some("RefreshIcon"),
                Tone::Plain,
            )
            .inert(busy)
            .on_click(cx.listener(|_, _, _, cx| {
                alcor_service::driver::refresh_driver_installed();
                cx.notify();
            }))
            .into_any_element()
        });
        let switch = self.toggle(
            "kernel-sensors",
            label("settings.sensors.title"),
            enabled,
            busy || (!installed && !enabled),
            |this, on, window, cx| this.set_sensors(on, window, cx),
            window,
            cx,
        );
        let install_prompt = (!installed).then(|| {
            div()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(p.io.opacity(0.35))
                .bg(p.io.opacity(0.08))
                .text_size(theme::font(12.))
                .line_height(px(18.))
                .text_color(p.ink)
                .child(label("settings.sensors.installPrompt"))
                .into_any_element()
        });
        let mut ctrls = vec![self.state_pill(status.clone(), tone), driver];
        if let Some(btn) = redetect {
            ctrls.push(btn);
        }
        ctrls.push(switch);
        let element = self.setting_card(
            "kernelSensors",
            self.glyph("BoltIcon"),
            label("settings.sensors.title"),
            Some(label("settings.sensors.desc").into_any_element()),
            self.overlay.errors.get("sensors").cloned(),
            ctrls,
            install_prompt,
        );
        SectionCard::new(
            element,
            [
                label("settings.sensors.title"),
                label("settings.sensors.desc"),
                status,
                "PawnIO".to_owned(),
            ],
        )
    }

    /// RTSS high-precision FPS sampling integration card (mirrors Kernel Sensors UX).
    /// When RTSS is not detected on disk, displays a clear notice and disables the enable switch.
    pub(super) fn rtss_card(&self, window: &mut Window, cx: &mut Context<Self>) -> SectionCard {
        use crate::app_command::{AppCommand, RequestMeta};
        use crate::shell::alcor_rtss;

        let p = self.nav.palette;
        let rtss = self.held.settings.alcor.rtss.clone();
        let detected = alcor_rtss::detect_rtss_exe_cached(&rtss.exe_path);
        let installed = detected.is_some() || alcor_rtss::is_rtss_running();
        let status = alcor_rtss::status(&rtss);

        let (status_line, status_tone) = if !installed {
            (label("components.alcor.rtss.statusNotInstalled"), "warn")
        } else if !rtss.enabled {
            (label("components.alcor.rtss.statusDisabled"), "off")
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
                    (label("components.alcor.rtss.statusNotRunning"), "off")
                }
                alcor_rtss::RtssStatus::NotInstalled => {
                    (label("components.alcor.rtss.statusNotInstalled"), "warn")
                }
            }
        };

        let site_btn = self
            .btn(
                "rtss-official-site",
                label("components.alcor.rtss.officialSite"),
                Some("ExternalIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|_, _, _, _| {
                let _ = crate::shell::open_url(
                    "https://www.guru3d.com/download/rtss-rivatuner-statistics-server-download/",
                );
            }))
            .into_any_element();

        let title = label("components.alcor.rtss.title");
        let desc = label("components.alcor.rtss.desc");
        let switch = self.toggle(
            "settings-rtss-enabled",
            title.clone(),
            installed && rtss.enabled,
            !installed && !rtss.enabled,
            |this, v, window, cx| {
                if v {
                    alcor_rtss::reset_uac_cancelled();
                }
                this.send_alcor_update(|a| a.rtss.enabled = v, window, cx);
            },
            window,
            cx,
        );

        let sub_disabled = !installed || !rtss.enabled;
        let auto_cb = self.alcor_check_item(
            "settings-rtss-auto-manage",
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

        let path_text = detected
            .map(|pb| pb.to_string_lossy().into_owned())
            .unwrap_or_else(|| label("components.alcor.rtss.pathNotFound"));
        let path_lbl = label("components.alcor.rtss.pathLabel");
        let pick_btn = self
            .btn_small(
                "settings-rtss-pick-exe",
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
                    "settings-rtss-reset-exe",
                    label("components.alcor.desk.resetDefault"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    alcor_rtss::invalidate_rtss_exe_cache();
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
                            .child(path_text),
                    ),
            )
            .child(div().flex().items_center().gap(px(6.)).children(path_btns));

        let tip_txt = label("components.alcor.rtss.tip");
        let rtss_redetect = (!installed).then(|| {
            self.btn_small(
                "settings-rtss-redetect",
                label("components.alcor.rtss.redetect"),
                Some("RefreshIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|_, _, _, cx| {
                alcor_rtss::invalidate_rtss_exe_cache();
                cx.notify();
            }))
            .into_any_element()
        });
        let mut rtss_ctrls = Vec::new();
        if rtss.enabled {
            rtss_ctrls.push(self.state_pill(status_line.clone(), status_tone));
        }
        rtss_ctrls.push(site_btn);
        if let Some(btn) = rtss_redetect {
            rtss_ctrls.push(btn);
        }
        rtss_ctrls.push(switch);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(!installed, |d| {
                d.child(
                    div()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.io.opacity(0.35))
                        .bg(p.io.opacity(0.08))
                        .text_size(theme::font(12.))
                        .line_height(px(18.))
                        .text_color(p.ink)
                        .child(label("components.alcor.rtss.installPrompt")),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(12.))
                    .gap_y(px(4.))
                    .when(sub_disabled, |d| d.opacity(0.55))
                    .child(auto_cb),
            )
            .child(path_row)
            .child(
                div()
                    .text_size(theme::font(11.5))
                    .line_height(px(17.5))
                    .text_color(p.muted)
                    .child(tip_txt.clone()),
            )
            .into_any_element();

        SectionCard::new(
            self.setting_card(
                "rtssSampling",
                self.glyph("GaugeIcon"),
                title.clone(),
                Some(desc.clone().into_any_element()),
                None,
                rtss_ctrls,
                Some(body),
            ),
            [title, desc, status_line, path_lbl, tip_txt, "RTSS".into()],
        )
    }

    pub(super) fn telemetry_shm_card(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        use crate::shell::alcor_telemetry::TELEMETRY_SHM_NAME;
        let p = self.nav.palette;
        let enabled = self.held.settings.alcor.telemetry_shm_enabled;
        let title = label("settings.telemetryApi.title");
        let desc = label("settings.telemetryApi.desc");
        let (status_lbl, _status_tone) = if enabled {
            (label("settings.telemetryApi.active"), "ok")
        } else {
            (label("settings.telemetryApi.inactive"), "off")
        };
        let copy_btn = self
            .btn(
                "alcor-telemetry-copy-name",
                label("settings.telemetryApi.copyName"),
                Some("CopyIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.write_to_clipboard(gpui_kit::gpui::ClipboardItem::new_string(
                    TELEMETRY_SHM_NAME.to_string(),
                ));
                this.notify_toast(
                    widgets::ToastKind::Success,
                    label("settings.telemetryApi.copied"),
                );
                cx.notify();
            }))
            .into_any_element();
        let switch = self.toggle(
            "alcor-telemetry-shm-toggle",
            title.clone(),
            enabled,
            false,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.telemetry_shm_enabled = v, window, cx);
            },
            window,
            cx,
        );
        let desc_block = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().line_height(px(18.)).child(desc.clone()))
            .child(
                div().flex().items_center().child(
                    div()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .bg(p.layer_strong)
                        .border_1()
                        .border_color(p.stroke)
                        .text_size(theme::font(11.5))
                        .font_family(theme::mono_font())
                        .text_color(p.muted)
                        .child(TELEMETRY_SHM_NAME),
                ),
            )
            .into_any_element();

        SectionCard::new(
            self.setting(
                "telemetryShmApi",
                self.glyph("DashboardIcon"),
                title.clone(),
                Some(desc_block),
                None,
                vec![copy_btn, switch],
            ),
            [
                title,
                desc,
                status_lbl,
                TELEMETRY_SHM_NAME.into(),
                "API".into(),
            ],
        )
    }

    pub(in crate::frontend) fn set_sensors(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_sensors(enabled, false, window, cx);
    }

    /// After the user agreed to replace the PawnIO registration another
    /// program made (`AppReply::SensorDriverForeign`).
    pub(in crate::frontend) fn replace_sensor_driver(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_sensors(true, true, window, cx);
    }

    fn request_sensors(
        &mut self,
        enabled: bool,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.busy.contains("sensors") || self.options.fixture.is_some() {
            return;
        }
        self.overlay.busy.insert("sensors".into());
        self.overlay.errors.remove("sensors");
        self.request(
            crate::app_command::AppCommand::SetKernelSensors { enabled, replace },
            None,
            crate::app_command::RequestMeta::default(),
            window,
            cx,
        );
    }

    pub(super) fn task_manager_card(&self, cx: &mut Context<Self>) -> SectionCard {
        let status = self.held.taskmgr.get();
        let busy = self.overlay.busy.contains("taskmgr");
        let opening = self.overlay.busy.contains("nativeTaskmgr");
        let checking = !self.held.taskmgr.came();
        let state = if busy {
            label("settings.taskManager.busy")
        } else if checking {
            label("settings.taskManager.checking")
        } else {
            match status {
                None => label("settings.taskManager.unknown"),
                Some(status) => label(&format!("settings.taskManager.state.{}", status.state)),
            }
        };
        let tone = if busy || checking {
            "busy"
        } else {
            match status.map(|status| (status.state, &status.detail)) {
                Some((
                    TaskmgrState::Enabled,
                    alcor_service::taskmgr::TaskmgrDetail::EnabledOlder { .. },
                )) => "warn",
                Some((TaskmgrState::Enabled, _)) => "ok",
                Some((TaskmgrState::Disabled, _)) => "off",
                Some((
                    TaskmgrState::RecoveryNeeded | TaskmgrState::Conflict | TaskmgrState::Revoked,
                    _,
                ))
                | None => "warn",
            }
        };
        let mut controls = vec![
            self.btn(
                "taskmgr-refresh",
                label("settings.refreshStatus"),
                None,
                Tone::Plain,
            )
            .inert(busy || checking || opening)
            .on_click(cx.listener(|this, _, window, cx| {
                this.overlay.errors.remove("taskmgr");
                this.held.forget(&Answer::Taskmgr);
                this.request(
                    crate::app_command::AppCommand::TaskManagerStatus,
                    Some(Answer::Taskmgr),
                    crate::app_command::RequestMeta::default(),
                    window,
                    cx,
                );
            }))
            .into_any_element(),
        ];
        if status.is_some_and(|status| status.can_enable) {
            controls.push(
                self.btn(
                    "taskmgr-enable",
                    label("settings.taskManager.enable"),
                    None,
                    Tone::Plain,
                )
                .inert(busy || checking || opening)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.manage_task_manager(
                        alcor_service::taskmgr::ManageTaskmgrAction::Enable,
                        window,
                        cx,
                    )
                }))
                .into_any_element(),
            );
        }
        let restorable = status.filter(|status| status.can_restore);
        if restorable.is_some() {
            controls.push(
                self.btn(
                    "taskmgr-restore",
                    label("settings.taskManager.restore"),
                    None,
                    Tone::Plain,
                )
                .inert(busy || checking || opening)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.manage_task_manager(
                        alcor_service::taskmgr::ManageTaskmgrAction::Restore,
                        window,
                        cx,
                    )
                }))
                .into_any_element(),
            );
        }
        let open_label = label(if opening {
            "settings.taskManager.openingNative"
        } else {
            "settings.taskManager.openNative"
        });
        controls.push(
            self.btn("taskmgr-open-native", "", None, Tone::Plain)
                .accessibility_label(open_label.clone())
                .child(div().flex_shrink_0().child(self.glyph("ExternalIcon")))
                .child(div().min_w_0().whitespace_normal().child(open_label))
                .max_w_full()
                .h_auto()
                .min_h(px(32.))
                .py(px(6.))
                .whitespace_normal()
                .inert(busy || opening)
                .tooltip(|window, cx| {
                    widgets::tooltip(label("settings.taskManager.openNativeHint"), window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.options.fixture.is_some()
                        || this.overlay.busy.contains("taskmgr")
                        || !this.overlay.busy.insert("nativeTaskmgr".into())
                    {
                        return;
                    }
                    this.overlay.errors.remove("taskmgr");
                    this.request(
                        crate::app_command::AppCommand::OpenNativeTaskManager,
                        None,
                        crate::app_command::RequestMeta::default(),
                        window,
                        cx,
                    );
                }))
                .into_any_element(),
        );
        let note = status.map_or_else(
            || label("settings.taskManager.retry"),
            |status| crate::errors::format_taskmgr_detail(&status.detail),
        );
        self.feature(
            "taskManager",
            "KeyboardIcon",
            label("settings.taskManager.title"),
            label("settings.taskManager.desc"),
            state,
            tone,
            note.into_any_element(),
            self.overlay.errors.get("taskmgr").cloned(),
            controls,
            restorable
                .map(|status| tr!("settings.taskManager.recovery", path = status.recovery_path)),
        )
    }

    /// Enables the replacement after asking; restoring asks nothing.
    pub(in crate::frontend) fn manage_task_manager(
        &mut self,
        action: alcor_service::taskmgr::ManageTaskmgrAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.busy.contains("taskmgr") {
            return;
        }
        let enable = action == alcor_service::taskmgr::ManageTaskmgrAction::Enable;
        let run = move |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
            this.task_manager_action(action, window, cx)
        };
        if enable {
            self.ask(
                label("settings.taskManager.confirm.title"),
                label("settings.taskManager.confirm.body"),
                label("settings.taskManager.enable"),
                false,
                run,
                window,
                cx,
            );
        } else {
            run(self, window, cx);
        }
    }

    /// Enables or restores the replacement without asking.
    pub(in crate::frontend) fn task_manager_action(
        &mut self,
        action: alcor_service::taskmgr::ManageTaskmgrAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.busy.contains("taskmgr")
            || self.overlay.busy.contains("nativeTaskmgr")
            || self.options.fixture.is_some()
        {
            return;
        }
        self.overlay.busy.insert("taskmgr".into());
        self.overlay.errors.remove("taskmgr");
        self.overlay.taskmgr_action = Some(action);
        self.request(
            crate::app_command::AppCommand::ManageTaskManager { action },
            None,
            crate::app_command::RequestMeta::default(),
            window,
            cx,
        );
    }

    /// Running Alcor as administrator through the one-time grant
    ///; the onboarding shows the same
    /// card and defers the restart to its end.
    pub(in crate::frontend) fn administrator_card(
        &self,
        onboarding: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let status = self.held.administrator.get();
        let busy = self.overlay.busy.contains("administrator");
        let loading = (!self.held.administrator.came()
            && !self.overlay.errors.contains_key("administratorStatus"))
            || self.overlay.busy.contains("administratorStatus");
        let view = administrator_view(status, loading, busy, onboarding);
        let note = div()
            .flex()
            .flex_col()
            .children(view.notes.iter().map(|key| div().child(label(key))))
            .into_any_element();
        let error = self
            .overlay
            .errors
            .get("administrator")
            .cloned()
            .or_else(|| {
                status
                    .and_then(|status| status.error.as_ref())
                    .map(crate::errors::format_admin_error)
            })
            .or_else(|| self.overlay.errors.get("administratorStatus").cloned());
        let mut controls = vec![];
        if view.repair {
            controls.push(
                self.btn(
                    "administrator-repair",
                    label("settings.administrator.repair"),
                    None,
                    Tone::Plain,
                )
                .inert(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_administrator(true, true, onboarding, window, cx)
                }))
                .into_any_element(),
            );
        }
        controls.push(self.toggle(
            if onboarding {
                "onboarding-administrator"
            } else {
                "administrator"
            },
            label("settings.administrator.allow"),
            view.checked,
            view.disabled,
            move |this, on, window, cx| this.set_administrator(on, false, onboarding, window, cx),
            window,
            cx,
        ));
        self.feature(
            "administrator",
            "ShieldIcon",
            label("settings.administrator.title"),
            label("settings.administrator.desc"),
            label(view.state),
            view.tone,
            note,
            error,
            controls,
            None,
        )
    }

    /// Turns the administrator start on or off, or repairs it. Outside the
    /// onboarding the host restarts Alcor at once with the new permissions.
    fn set_administrator(
        &mut self,
        enabled: bool,
        repair: bool,
        onboarding: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.busy.contains("administrator") || self.options.fixture.is_some() {
            return;
        }
        self.overlay.busy.insert("administrator".into());
        self.overlay.errors.remove("administrator");
        self.request(
            crate::app_command::AppCommand::SetAdministratorMode {
                enabled,
                defer: onboarding,
                repair: Some(repair),
            },
            None,
            crate::app_command::RequestMeta::default(),
            window,
            cx,
        );
        cx.notify();
    }
}

/// What the removal's confirmation says about the task manager entry, by the
/// state the card shows: the removal restores Windows Task Manager only where
/// Alcor's value is in the entry, and keeps another program's configuration
/// as it is. Unread, it says what is done in either case.
fn uninstall_body(replacement: Option<TaskmgrState>) -> &'static str {
    match replacement {
        Some(TaskmgrState::Enabled | TaskmgrState::RecoveryNeeded) => {
            "settings.privilege.uninstall.body"
        }
        Some(TaskmgrState::Disabled | TaskmgrState::Revoked) => {
            "settings.privilege.uninstall.bodyNative"
        }
        Some(TaskmgrState::Conflict) => "settings.privilege.uninstall.bodyOther",
        None => "settings.privilege.uninstall.bodyUnknown",
    }
}

/// How long after a service action of this window's ends the sensors may
/// still go down because of it: the sensor client asks the service about once
/// a second, and a removal stops the service before it finishes.
const SERVICE_ACTION_GRACE_MS: i64 = 10_000;

/// Whether the sample at `at` is away from a service action of this
/// window's that ended at `acted`.
fn away_from_service_action(acted: Option<i64>, at: i64) -> bool {
    acted.is_none_or(|acted| at - acted > SERVICE_ACTION_GRACE_MS)
}

/// Whether the kernel sensors went from readings (`before`) to finding no
/// service (`now`). Sensors turned off have no state, and are not a stop.
fn stop_transition(before: Option<&str>, now: Option<&str>) -> bool {
    before == Some("ready") && now == Some("serviceUnavailable")
}

/// Whether the service manager tells of a stopped service: stopped,
/// stopping or removed. Running, starting or no answer is no stop.
fn stopped(scm: Option<ServiceState>) -> bool {
    matches!(
        scm,
        Some(ServiceState::Stopped | ServiceState::StopPending | ServiceState::NotInstalled)
    )
}

#[cfg(test)]
mod tests {
    use super::{AdministratorView, administrator_view, stopped, uninstall_body};

    #[test]
    fn the_removal_says_what_becomes_of_the_task_manager_entry() {
        use alcor_service::taskmgr::TaskmgrState::*;
        // Alcor's value is in the entry: the removal restores it first.
        for state in [Enabled, RecoveryNeeded] {
            assert_eq!(
                uninstall_body(Some(state)),
                "settings.privilege.uninstall.body"
            );
        }
        // Windows Task Manager opens already: nothing to restore.
        for state in [Disabled, Revoked] {
            assert_eq!(
                uninstall_body(Some(state)),
                "settings.privilege.uninstall.bodyNative"
            );
        }
        // Another program's configuration, which the removal keeps.
        assert_eq!(
            uninstall_body(Some(Conflict)),
            "settings.privilege.uninstall.bodyOther"
        );
        // Not read: what is done in either case.
        assert_eq!(
            uninstall_body(None),
            "settings.privilege.uninstall.bodyUnknown"
        );
    }

    #[test]
    fn only_the_service_manager_confirms_a_stop() {
        use alcor_service::ServiceState::*;
        // A request that outlived its time while the service kept running.
        for state in [
            Some(Running),
            Some(StartPending),
            Some(Unavailable),
            Some(Broken),
            Some(DeletePending),
            None,
        ] {
            assert!(!stopped(state));
        }
        for state in [Stopped, StopPending, NotInstalled] {
            assert!(stopped(Some(state)));
        }
    }

    #[test]
    fn a_service_stop_is_one_from_readings_to_none_away_from_own_actions() {
        let service_stopped = |before, now, acted: Option<i64>, at| {
            super::stop_transition(before, now) && super::away_from_service_action(acted, at)
        };
        let ready = Some("ready");
        let gone = Some("serviceUnavailable");
        assert!(service_stopped(ready, gone, None, 50_000));
        assert!(service_stopped(ready, gone, Some(20_000), 50_000));
        // Its own removal or update a moment ago.
        assert!(!service_stopped(ready, gone, Some(45_000), 50_000));
        // Not a change, never ready, sensors turned off, another failure.
        assert!(!service_stopped(gone, gone, None, 50_000));
        assert!(!service_stopped(Some("pending"), gone, None, 50_000));
        assert!(!service_stopped(ready, None, None, 50_000));
        assert!(!service_stopped(
            ready,
            Some("driverUnavailable"),
            None,
            50_000
        ));
    }
    use alcor_service::AdminError;
    use alcor_service::admin::Status;

    fn status(enabled: bool, ready: bool, elevated: bool, error: Option<AdminError>) -> Status {
        Status {
            supported: true,
            enabled,
            ready,
            elevated,
            eligible: true,
            error,
        }
    }

    #[test]
    fn administrator_card_follows_the_grant() {
        // Off: the switch is free, nothing to repair.
        let off = administrator_view(
            Some(&status(false, false, false, None)),
            false,
            false,
            false,
        );
        assert_eq!(
            off,
            AdministratorView {
                state: "settings.administrator.off",
                tone: "off",
                notes: vec![
                    "settings.administrator.currentStandard",
                    "settings.administrator.restart"
                ],
                repair: false,
                checked: false,
                disabled: false,
            }
        );
        // Authorized and running elevated.
        let on = administrator_view(Some(&status(true, true, true, None)), false, false, false);
        assert_eq!(
            (on.state, on.tone, on.repair, on.checked, on.disabled),
            (
                "settings.administrator.authorized",
                "ok",
                false,
                true,
                false
            )
        );
        assert_eq!(on.notes[0], "settings.administrator.currentAdmin");
        // Enabled but not ready: the state asks for a repair, which is offered.
        let broken =
            administrator_view(Some(&status(true, false, false, None)), false, false, false);
        assert_eq!(
            (broken.state, broken.tone, broken.repair),
            ("settings.administrator.repair", "warn", true)
        );
        // Ready, but this start fell back: repair stays offered.
        let fallback = administrator_view(
            Some(&status(true, true, false, Some(AdminError::Fallback))),
            false,
            false,
            false,
        );
        assert_eq!(
            (fallback.state, fallback.tone, fallback.repair),
            ("settings.administrator.authorized", "ok", true)
        );
    }

    #[test]
    fn administrator_card_waits_and_explains() {
        // Before the status arrives, and while a change runs.
        let loading = administrator_view(None, true, false, false);
        assert_eq!(
            (
                loading.state,
                loading.tone,
                loading.disabled,
                loading.checked
            ),
            ("settings.administrator.busy", "busy", true, false)
        );
        let busy = administrator_view(Some(&status(false, false, false, None)), false, true, true);
        assert_eq!(
            (busy.state, busy.disabled),
            ("settings.administrator.busy", true)
        );
        assert_eq!(busy.notes[1], "settings.administrator.afterOnboarding");
        // A development build: off and locked, with the reason.
        let mut development = status(false, false, false, None);
        development.supported = false;
        let view = administrator_view(Some(&development), false, false, false);
        assert!(view.disabled);
        assert!(view.notes.contains(&"settings.administrator.development"));
        // An enabled grant can still be turned off there, but not repaired.
        development.enabled = true;
        let view = administrator_view(Some(&development), false, false, false);
        assert!(!view.disabled && !view.repair);
        // An account without an administrator identity.
        let mut standard = status(false, false, false, None);
        standard.eligible = false;
        let view = administrator_view(Some(&standard), false, false, false);
        assert!(view.disabled);
        assert!(
            view.notes
                .contains(&"settings.administrator.standardAccount")
        );
        // A failed read: no status, nothing to explain beyond the two lines.
        let failed = administrator_view(None, false, false, false);
        assert_eq!(
            (failed.state, failed.disabled, failed.notes.len()),
            ("settings.administrator.off", true, 2)
        );
    }
}
