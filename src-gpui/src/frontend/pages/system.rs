//! "系统" page:
//! 1. Clean raw Hardware Information (Model Info + System Info + 9-category raw device table,
//!    static on-demand read with zero background polling, click-to-copy row & copy-all specs).
//! 2. Windows System Log & Crash Dump folders (8 native OS log directories with one-click Explorer open).
use super::*;
use crate::app_command::{AppCommand, RequestMeta};
use crate::frontend::state::{AlcorHotkeySlot, SystemDiagExportModal};
use crate::frontend::widgets::{ToastKind, Tone};
use alcor_app::fault_trace::{self, DiagnosticExportOptions};
use alcor_app::stutter_trace;
use alcor_core::hardware::{HardwareInventory, collect_hardware_inventory};
use gpui_kit::gpui::deferred;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

/// The column's width, comfortable for 2-column summary + log grids.
const CONTENT: f32 = 880.;

static INVENTORY_CACHE: Mutex<Option<HardwareInventory>> = Mutex::new(None);
static INVENTORY_LOADING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn try_cached_inventory() -> Option<HardwareInventory> {
    INVENTORY_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn spawn_inventory_refresh(force_refresh: bool, notify_toast: bool, cx: &mut Context<Desktop>) {
    if !force_refresh && try_cached_inventory().is_some() {
        return;
    }
    if INVENTORY_LOADING
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return;
    }
    let bg = cx.background_executor().clone();
    cx.spawn(async move |this, cx| {
        let fresh = bg.spawn(async move { collect_hardware_inventory() }).await;
        {
            let mut g = INVENTORY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            *g = Some(fresh);
        }
        INVENTORY_LOADING.store(false, std::sync::atomic::Ordering::Release);
        let _ = this.update(cx, |this, cx| {
            if notify_toast {
                this.notify_toast(ToastKind::Info, label("system.refreshed"));
            }
            cx.notify();
        });
    })
    .detach();
}

struct SystemLogEntry {
    id: &'static str,
    title_key: &'static str,
    desc_key: &'static str,
    display_path: &'static str,
    resolve: fn() -> PathBuf,
    tone: fn(Palette) -> Hsla,
}

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Default\AppData\Local"))
}

fn program_data() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
}

const SYSTEM_LOG_FOLDERS: [SystemLogEntry; 8] = [
    SystemLogEntry {
        id: "syslog-minidump",
        title_key: "system.logs.minidump.title",
        desc_key: "system.logs.minidump.desc",
        display_path: r"C:\Windows\Minidump",
        resolve: || system_root().join("Minidump"),
        tone: |p| p.danger,
    },
    SystemLogEntry {
        id: "syslog-livekernel",
        title_key: "system.logs.livekernel.title",
        desc_key: "system.logs.livekernel.desc",
        display_path: r"C:\Windows\LiveKernelReports",
        resolve: || system_root().join("LiveKernelReports"),
        tone: |p| p.gpu,
    },
    SystemLogEntry {
        id: "syslog-event",
        title_key: "system.logs.event.title",
        desc_key: "system.logs.event.desc",
        display_path: r"C:\Windows\System32\winevt\Logs",
        resolve: || system_root().join("System32").join("winevt").join("Logs"),
        tone: |p| p.accent,
    },
    SystemLogEntry {
        id: "syslog-crashdumps",
        title_key: "system.logs.crashdumps.title",
        desc_key: "system.logs.crashdumps.desc",
        display_path: r"%LOCALAPPDATA%\CrashDumps",
        resolve: || local_app_data().join("CrashDumps"),
        tone: |p| p.io,
    },
    SystemLogEntry {
        id: "syslog-logs",
        title_key: "system.logs.cbs.title",
        desc_key: "system.logs.cbs.desc",
        display_path: r"C:\Windows\Logs",
        resolve: || system_root().join("Logs"),
        tone: |p| p.cpu,
    },
    SystemLogEntry {
        id: "syslog-inf",
        title_key: "system.logs.inf.title",
        desc_key: "system.logs.inf.desc",
        display_path: r"C:\Windows\INF",
        resolve: || system_root().join("INF"),
        tone: |p| p.network,
    },
    SystemLogEntry {
        id: "syslog-wer",
        title_key: "system.logs.wer.title",
        desc_key: "system.logs.wer.desc",
        display_path: r"C:\ProgramData\Microsoft\Windows\WER\ReportArchive",
        resolve: || {
            program_data()
                .join("Microsoft")
                .join("Windows")
                .join("WER")
                .join("ReportArchive")
        },
        tone: |p| p.memory,
    },
    SystemLogEntry {
        id: "syslog-panther",
        title_key: "system.logs.panther.title",
        desc_key: "system.logs.panther.desc",
        display_path: r"C:\Windows\Panther",
        resolve: || system_root().join("Panther"),
        tone: |p| p.muted,
    },
];

fn format_vram(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    let mib = bytes / (1024 * 1024);
    if mib >= 1024 {
        let gib = (mib as f64 / 1024.0).round() as u64;
        format!("{gib} GB")
    } else {
        format!("{mib} MB")
    }
}

fn format_disk_gb(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    let gb = bytes / 1_000_000_000;
    if gb > 0 {
        format!("{gb} GB")
    } else {
        format!("{} MB", bytes / 1_000_000)
    }
}

fn join_board(mfr: &str, prod: &str) -> String {
    let m = mfr.trim();
    let p = prod.trim();
    match (m.is_empty(), p.is_empty()) {
        (true, true) => "—".to_string(),
        (true, false) => p.to_string(),
        (false, true) => m.to_string(),
        (false, false) => {
            if p.to_ascii_lowercase().contains(&m.to_ascii_lowercase()) {
                p.to_string()
            } else {
                format!("{m} {p}")
            }
        }
    }
}

struct SpecRow {
    id: &'static str,
    label_text: String,
    icon_name: &'static str,
    color: Hsla,
    lines: Vec<String>,
}

impl Desktop {
    /// Static on-demand read once on arriving at the page (zero background polling).
    pub(in crate::frontend) fn poll_system(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let epoch = self.nav.page_epoch;
        if self.nav.system_epoch != Some(epoch) {
            self.nav.system_epoch = Some(epoch);
            spawn_inventory_refresh(false, false, cx);
        }
    }

    fn build_hardware_rows(&self, inv: &HardwareInventory, p: Palette) -> Vec<SpecRow> {
        let hw = self.snapshot.as_deref().map(|s| &s.hardware);

        let cpu_lines = hw
            .map(|h| h.cpu.name.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(|s| vec![s])
            .unwrap_or_else(|| vec!["—".into()]);

        let board_lines = vec![join_board(&inv.board_manufacturer, &inv.board_product)];

        let mem_lines = if let Some(h) = hw {
            let mem = &h.memory;
            if !mem.slots.is_empty() {
                let mut lines = Vec::with_capacity(mem.slots.len() + 1);
                let mut summary_parts = Vec::new();
                let gb = mem.installed / (1024 * 1024 * 1024);
                if gb > 0 {
                    summary_parts.push(format!("{gb} GB"));
                }
                if let Some(ref k) = mem.kind {
                    summary_parts.push(k.clone());
                }
                if let Some(spd) = mem.speed {
                    summary_parts.push(format!("{spd} MT/s"));
                }
                if let Some(ch) = mem.inferred_channels() {
                    summary_parts.push(match ch {
                        1 => label("performance.memory.channelSingle"),
                        2 => label("performance.memory.channelDual"),
                        4 => label("performance.memory.channelQuad"),
                        n => tr!("performance.memory.channelMulti", count = n),
                    });
                }
                if !summary_parts.is_empty() {
                    lines.push(summary_parts.join(" · "));
                }
                for slot in &mem.slots {
                    if !slot.populated {
                        continue;
                    }
                    let mut parts = Vec::new();
                    if let Some(ref mfr) = slot.manufacturer {
                        parts.push(mfr.clone());
                    }
                    if let Some(ref pn) = slot.part_number {
                        parts.push(pn.clone());
                    }
                    if let Some(cap) = slot.capacity
                        && cap > 0
                    {
                        let sgb = cap / (1024 * 1024 * 1024);
                        if sgb > 0 {
                            parts.push(format!("{sgb} GB"));
                        }
                    }
                    if let Some(spd) = slot.configured_speed.or(slot.speed) {
                        parts.push(format!("{spd} MT/s"));
                    }
                    if let Some(mv) = slot.configured_mv {
                        parts.push(format!("{:.2} V", f64::from(mv) / 1000.0));
                    }
                    if let Some(ref die) = slot.dram_manufacturer {
                        parts.push(die.clone());
                    }
                    if let Some(ref prof) = slot.xmp_expo {
                        parts.push(prof.clone());
                    }
                    if !parts.is_empty() {
                        let prefix = match slot.locator.as_deref().filter(|s| !s.is_empty()) {
                            Some(loc) => format!("{loc}: "),
                            None => String::new(),
                        };
                        lines.push(format!("{prefix}{}", parts.join(" · ")));
                    }
                }
                if lines.is_empty() && !inv.memory_modules.is_empty() {
                    inv.memory_modules.clone()
                } else if lines.is_empty() {
                    vec!["—".into()]
                } else {
                    lines
                }
            } else if !inv.memory_modules.is_empty() {
                inv.memory_modules.clone()
            } else {
                let gb = mem.installed / (1024 * 1024 * 1024);
                let mut s = if gb > 0 {
                    format!("{gb} GB")
                } else {
                    "—".to_string()
                };
                if let Some(ref k) = mem.kind {
                    s.push(' ');
                    s.push_str(k);
                }
                if let Some(spd) = mem.speed {
                    s.push_str(&format!(" {spd} MT/s"));
                }
                vec![s]
            }
        } else if !inv.memory_modules.is_empty() {
            inv.memory_modules.clone()
        } else {
            vec!["—".into()]
        };

        let gpu_lines = hw
            .map(|h| {
                h.gpus
                    .iter()
                    .map(|g| {
                        let name = g.info.name.trim();
                        let vram = format_vram(g.info.dedicated_total);
                        if vram.is_empty() {
                            name.to_string()
                        } else {
                            format!("{name} ({vram})")
                        }
                    })
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec!["—".into()]);

        let monitor_lines = if !inv.monitors.is_empty() {
            inv.monitors.clone()
        } else {
            vec!["—".into()]
        };

        let disk_lines = hw
            .map(|h| {
                h.disks
                    .iter()
                    .map(|d| {
                        let model = d.info.model.trim();
                        let sz = format_disk_gb(d.info.size);
                        match (model.is_empty(), sz.is_empty()) {
                            (false, false) => format!("{model} ({sz})"),
                            (false, true) => model.to_string(),
                            (true, false) => sz,
                            (true, true) => String::new(),
                        }
                    })
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec!["—".into()]);

        let npu_lines = hw
            .map(|h| {
                h.npus
                    .iter()
                    .map(|n| n.name.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec!["—".into()]);

        let audio_lines = if !inv.audio_devices.is_empty() {
            inv.audio_devices.clone()
        } else {
            vec!["—".into()]
        };

        let nic_lines = hw
            .map(|h| {
                let mut seen = HashSet::new();
                h.nics
                    .iter()
                    .filter(|n| n.info.kind != "virtual")
                    .map(|n| n.info.description.trim().to_string())
                    .filter(|s| !s.is_empty() && seen.insert(s.clone()))
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec!["—".into()]);

        let env_lines = {
            let mut v = Vec::new();
            if !inv.bios_version.is_empty() {
                if inv.bios_date.is_empty() {
                    v.push(format!("BIOS: {}", inv.bios_version));
                } else {
                    v.push(format!("BIOS: {} ({})", inv.bios_version, inv.bios_date));
                }
            }
            if !inv.power_plan.is_empty() {
                v.push(format!(
                    "{}: {}",
                    label("system.specs.powerPlan"),
                    inv.power_plan
                ));
            }
            if let Some(hags) = inv.hags_enabled {
                let state_lbl = if hags {
                    label("common.on")
                } else {
                    label("common.off")
                };
                v.push(format!("HAGS: {state_lbl}"));
            }
            for drv in &inv.gpu_drivers {
                v.push(format!("{}: {drv}", label("system.specs.gpuDriver")));
            }
            if v.is_empty() { vec!["—".into()] } else { v }
        };

        vec![
            SpecRow {
                id: "hw-cpu",
                label_text: label("system.specs.cpu"),
                icon_name: "CpuIcon",
                color: p.cpu,
                lines: cpu_lines,
            },
            SpecRow {
                id: "hw-board",
                label_text: label("system.specs.board"),
                icon_name: "KernelIcon",
                color: p.muted,
                lines: board_lines,
            },
            SpecRow {
                id: "hw-mem",
                label_text: label("system.specs.memory"),
                icon_name: "MemoryIcon",
                color: p.memory,
                lines: mem_lines,
            },
            SpecRow {
                id: "hw-gpu",
                label_text: label("system.specs.gpu"),
                icon_name: "GpuIcon",
                color: p.gpu,
                lines: gpu_lines,
            },
            SpecRow {
                id: "hw-monitor",
                label_text: label("system.specs.monitor"),
                icon_name: "DisplayIcon",
                color: p.accent,
                lines: monitor_lines,
            },
            SpecRow {
                id: "hw-disk",
                label_text: label("system.specs.disk"),
                icon_name: "DiskIcon",
                color: p.io,
                lines: disk_lines,
            },
            SpecRow {
                id: "hw-npu",
                label_text: "NPU".to_string(),
                icon_name: "SparkleIcon",
                color: p.npu,
                lines: npu_lines,
            },
            SpecRow {
                id: "hw-audio",
                label_text: label("system.specs.audio"),
                icon_name: "PulseIcon",
                color: p.network,
                lines: audio_lines,
            },
            SpecRow {
                id: "hw-nic",
                label_text: label("system.specs.nic"),
                icon_name: "NetworkIcon",
                color: p.network,
                lines: nic_lines,
            },
            SpecRow {
                id: "hw-env",
                label_text: label("system.specs.firmware"),
                icon_name: "SettingsIcon",
                color: p.muted,
                lines: env_lines,
            },
        ]
    }

    pub(in crate::frontend) fn system_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side_width = if self.navigation_at_top(window) {
            0.
        } else {
            self.visible_side_nav_width(window)
        };
        let avail_w = f32::from(window.viewport_size().width) - side_width;
        let compact_rail = avail_w < 780.;
        let narrow = (avail_w - if compact_rail { 0. } else { 196. }) < 620.;
        let p = self.nav.palette;

        let active_sec = match self.overlay.system_section.as_str() {
            "fault" => "fault",
            "stutter" => "stutter",
            "sleep" => "sleep",
            _ => "hardware",
        };
        if active_sec == "fault" && fault_trace::has_unread_incident() {
            fault_trace::mark_all_incidents_read();
        }
        let has_unread = fault_trace::has_unread_incident();

        let nav_items: [(&'static str, &'static str, &'static str, bool); 4] = [
            ("hardware", "system.nav.hardware", "ComputerIcon", false),
            ("fault", "system.nav.fault", "ShieldAlertIcon", has_unread),
            ("stutter", "system.nav.stutter", "PulseIcon", false),
            ("sleep", "system.nav.sleep", "BatteryIcon", false),
        ];
        let selected_idx = nav_items
            .iter()
            .position(|(k, _, _, _)| *k == active_sec)
            .unwrap_or(0);
        let nav_mark = gpui_kit::base::motion::transition(
            "system-nav-mark",
            selected_idx as f32 * 38.,
            theme::fluent(250, theme::ease_move),
            window,
            cx,
        );

        let (test_mode, anchors) = (self.options.test, self.nav.anchors.clone());
        let rail_buttons: Vec<AnyElement> = nav_items
            .into_iter()
            .map(|(key, lbl_key, glyph, dot)| {
                let current = active_sec == key;
                let control = SharedString::from(format!("sys-nav-{key}"));
                Button::new(control.clone())
                    .relative()
                    .when(!compact_rail, |b| b.w_full())
                    .h(px(36.))
                    .pl(px(14.))
                    .pr(px(12.))
                    .gap(px(10.))
                    .line_height(theme::line_height())
                    .justify_start()
                    .rounded(px(6.))
                    .when(compact_rail && current, |b| {
                        b.border_1().border_color(p.stroke).bg(p.layer_strong)
                    })
                    .text_color(if current { p.ink } else { p.muted })
                    .when(!current, |b| {
                        b.hover(move |s| s.bg(p.hover).text_color(p.ink))
                    })
                    .role(Role::Tab)
                    .cursor_pointer()
                    .when(test_mode, |b| {
                        let anchors = anchors.clone();
                        let anchor = control.clone();
                        b.child(
                            canvas(
                                move |bounds, _, _| {
                                    anchors.borrow_mut().insert(anchor.clone(), bounds);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.overlay.system_section != key {
                            this.overlay.system_section = key.to_owned();
                            this.prefs.set("systemSection", key);
                        }
                        if key == "fault" {
                            fault_trace::mark_all_incidents_read();
                        }
                        this.nav.system_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    }))
                    .child(self.moving_icon(&control, glyph, None, None))
                    .when(!current, |b| b.child(self.icon_probe(&control)))
                    .child(div().whitespace_nowrap().child(label(lbl_key)))
                    .when(dot, |b| {
                        b.child(div().ml_auto().size(px(6.)).rounded_full().bg(p.accent))
                    })
                    .into_any_element()
            })
            .collect();

        let body: AnyElement = match active_sec {
            "fault" => self.system_fault_trace_body(window, cx),
            "stutter" => self.system_stutter_trace_body(window, cx),
            "sleep" => self.system_sleep_diag_body(cx),
            _ => self.system_hardware_body(narrow, cx),
        };

        let content_pane = div()
            .flex_1()
            .min_w_0()
            .size_full()
            .min_h_0()
            .px(px(14.))
            .child(
                div()
                    .id("system-content")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.nav.system_scroll)
                    .flex()
                    .items_start()
                    .justify_center()
                    .pr(px(scrollbar::SIZE))
                    .child(body)
                    .child(scrollbar::scrollbar(
                        "system-scrollbar",
                        &self.nav.system_scroll,
                        p.dark,
                    )),
            );

        if compact_rail {
            div()
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(14.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(p.stroke)
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .children(rail_buttons),
                )
                .child(content_pane)
                .into_any_element()
        } else {
            div()
                .size_full()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .w(px(192.))
                        .flex_shrink_0()
                        .h_full()
                        .px(px(12.))
                        .py(px(12.))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .top(px(nav_mark))
                                        .h(px(36.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(p.stroke)
                                        .bg(p.layer_strong)
                                        .child(
                                            div()
                                                .absolute()
                                                .left_0()
                                                .top(px(8.))
                                                .w(px(3.))
                                                .h(px(18.))
                                                .rounded(px(2.))
                                                .bg(p.accent),
                                        ),
                                )
                                .children(rail_buttons),
                        ),
                )
                .child(content_pane)
                .into_any_element()
        }
    }

    fn system_hardware_body(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.nav.palette;
        let inv = match try_cached_inventory() {
            Some(inv) => inv,
            None => {
                spawn_inventory_refresh(false, false, cx);
                HardwareInventory::default()
            }
        };
        let rows = self.build_hardware_rows(&inv, p);

        let all_copy_text = {
            let mut buf = Vec::new();
            buf.push(format!(
                "{}: {}",
                label("system.modelCard"),
                join_board(&inv.board_manufacturer, &inv.board_product)
            ));
            let sys_full = if inv.os_detail.is_empty() {
                inv.os_name.clone()
            } else {
                format!("{} ({})", inv.os_name, inv.os_detail)
            };
            buf.push(format!("{}: {sys_full}", label("system.osCard")));
            for r in &rows {
                buf.push(format!("{}: {}", r.label_text, r.lines.join(" | ")));
            }
            buf.join("\n")
        };

        let hw_header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .text_size(theme::font(16.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.ink)
                    .child(label("system.hardwareTitle")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        self.btn(
                            "hw-refresh",
                            label("system.refresh"),
                            Some("RefreshIcon"),
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|_this, _, _, cx| {
                            spawn_inventory_refresh(true, true, cx);
                        })),
                    )
                    .child(
                        self.btn(
                            "hw-copy-all",
                            label("system.copyAll"),
                            Some("CopyIcon"),
                            Tone::Plain,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.options.fixture.is_some() {
                                this.trace.last_copy = Some(all_copy_text.clone());
                            } else {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    all_copy_text.clone(),
                                ));
                            }
                            this.notify_toast(ToastKind::Success, label("system.copiedAll"));
                            cx.notify();
                        })),
                    ),
            );

        let model_title = if !inv.board_product.is_empty() {
            inv.board_product.clone()
        } else if !inv.board_manufacturer.is_empty() {
            inv.board_manufacturer.clone()
        } else {
            "—".to_string()
        };
        let model_sub = if !inv.board_product.is_empty() && !inv.board_manufacturer.is_empty() {
            inv.board_manufacturer.clone()
        } else {
            String::new()
        };

        let summary_card = |id: &'static str,
                            glyph: &'static str,
                            heading: String,
                            primary: String,
                            secondary: String| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(10.))
                .px(px(18.))
                .py(px(16.))
                .border_1()
                .border_color(p.stroke)
                .rounded(px(8.))
                .bg(p.layer)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(glyph, p.accent))
                        .child(
                            div()
                                .text_size(theme::font(13.))
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_color(p.muted)
                                .child(heading),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(theme::font(15.))
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_color(p.ink)
                                .child(primary),
                        )
                        .when(!secondary.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(secondary),
                            )
                        }),
                )
        };

        let summary_row = div()
            .flex()
            .when(narrow, |d| d.flex_col())
            .gap(px(12.))
            .child(summary_card(
                "hw-card-model",
                "ComputerIcon",
                label("system.modelCard"),
                model_title,
                model_sub,
            ))
            .child(summary_card(
                "hw-card-system",
                "AppsIcon",
                label("system.osCard"),
                inv.os_name.clone(),
                inv.os_detail.clone(),
            ));

        let mut details_card = div()
            .border_1()
            .border_color(p.stroke)
            .rounded(px(8.))
            .bg(p.layer)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .py(px(11.))
                    .border_b_1()
                    .border_color(p.stroke)
                    .child(
                        div()
                            .text_size(theme::font(13.5))
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(label("system.detailsTitle")),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.5))
                            .text_color(p.faint)
                            .child(label("system.clickToCopy")),
                    ),
            );

        let row_count = rows.len();
        for (idx, row) in rows.into_iter().enumerate() {
            let copy_line = format!("{}: {}", row.label_text, row.lines.join(" / "));
            let copied_toast = tr!("system.copiedRow", name = row.label_text);
            let row_el = div()
                .id(row.id)
                .cursor_pointer()
                .px(px(18.))
                .py(px(10.))
                .when(idx + 1 < row_count, |d| {
                    d.border_b_1().border_color(p.stroke)
                })
                .hover(move |s| s.bg(p.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.options.fixture.is_some() {
                        this.trace.last_copy = Some(copy_line.clone());
                    } else {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_line.clone()));
                    }
                    this.notify_toast(ToastKind::Success, copied_toast.clone());
                    cx.notify();
                }))
                .flex()
                .when(narrow, |d| d.flex_col().gap(px(4.)))
                .when(!narrow, |d| d.items_start().gap(px(16.)))
                .child(
                    div()
                        .when(!narrow, |d| d.w(px(108.)).flex_shrink_0())
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .pt(px(1.))
                        .child(icon(row.icon_name, row.color))
                        .child(
                            div()
                                .text_size(theme::font(12.5))
                                .text_color(p.muted)
                                .child(row.label_text),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .children(row.lines.into_iter().map(|text| {
                            div()
                                .text_size(theme::font(13.))
                                .text_color(p.ink)
                                .child(text)
                        })),
                );
            details_card = details_card.child(row_el);
        }

        let log_header = div()
            .mt(px(8.))
            .text_size(theme::font(16.))
            .font_weight(theme::LABEL_WEIGHT)
            .text_color(p.ink)
            .child(label("system.logsTitle"));

        let build_log_card = |entry: &'static SystemLogEntry, cx: &mut Context<Self>| {
            let color = (entry.tone)(p);
            let resolve = entry.resolve;
            let open_btn = self
                .btn_small(entry.id, label("system.openFolder"), None, Tone::Plain)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let dir = resolve();
                    if let Err(msg) = crate::commands::open_existing_folder(&dir) {
                        this.notify_toast(ToastKind::Info, msg);
                        cx.notify();
                    }
                }));

            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(14.))
                .py(px(12.))
                .border_1()
                .border_color(p.stroke)
                .rounded(px(8.))
                .bg(p.layer)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .child(div().pt(px(2.)).child(icon("FolderIcon", color)))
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
                                        .font_weight(theme::LABEL_WEIGHT)
                                        .text_color(p.ink)
                                        .child(label(entry.title_key)),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(11.5))
                                        .text_color(p.muted)
                                        .child(label(entry.desc_key)),
                                )
                                .child(
                                    div()
                                        .mt(px(2.))
                                        .font_family(theme::mono_font())
                                        .text_size(theme::font(11.))
                                        .text_color(p.faint)
                                        .truncate()
                                        .child(entry.display_path),
                                ),
                        ),
                )
                .child(div().flex_shrink_0().child(open_btn))
        };

        let mut log_grid = div().flex().flex_col().gap(px(10.));
        if narrow {
            for entry in &SYSTEM_LOG_FOLDERS {
                log_grid = log_grid.child(build_log_card(entry, cx));
            }
        } else {
            for pair in SYSTEM_LOG_FOLDERS.chunks(2) {
                let mut r = div()
                    .flex()
                    .gap(px(10.))
                    .child(build_log_card(&pair[0], cx));
                if let Some(second) = pair.get(1) {
                    r = r.child(build_log_card(second, cx));
                }
                log_grid = log_grid.child(r);
            }
        }

        div()
            .w_full()
            .max_w(px(CONTENT))
            .min_w_0()
            .pt(px(8.))
            .pb(px(32.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(hw_header)
            .child(summary_row)
            .child(details_card)
            .child(log_header)
            .child(log_grid)
            .into_any_element()
    }

    fn system_fault_trace_body(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.nav.palette;
        let cfg = self.held.settings.alcor.fault_trace.clone();
        let ov = fault_trace::overview(cfg.enabled);
        let est_hours = ((cfg.max_size_mb as f64 * 1024.0 * 1024.0)
            / (720.0 / cfg.interval_secs.clamp(1, 5) as f64)
            / 3600.0)
            .round()
            .max(1.0) as u64;

        let status_pill = cfg.enabled.then(|| {
            let (state_text, state_col) = if !ov.incidents.is_empty() {
                (label("system.fault.statusCaptured"), p.accent)
            } else {
                (
                    label("system.fault.statusRecording"),
                    hsla(148. / 360., 0.65, 0.44, 1.0),
                )
            };
            div()
                .px(px(9.))
                .py(px(3.))
                .rounded(px(999.))
                .bg(state_col.opacity(0.14))
                .text_size(theme::font(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(state_col)
                .child(state_text)
                .into_any_element()
        });

        let master_toggle = self.toggle(
            "sys-fault-enable",
            label("system.fault.title"),
            cfg.enabled,
            false,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.fault_trace.enabled = v, window, cx);
            },
            window,
            cx,
        );

        let interval_slider = self.slider_ex(
            "sys-fault-interval-slider",
            cfg.interval_secs.clamp(1, 5) as f32,
            1.0,
            5.0,
            1.0,
            150.0,
            48.0,
            crate::frontend::widgets::SliderInputMode::Standard,
            tr!(
                "system.fault.intervalVal",
                secs = cfg.interval_secs.clamp(1, 5)
            ),
            !cfg.enabled,
            |this, v, _, cx| {
                this.held.settings.settings.alcor.fault_trace.interval_secs =
                    (v.round() as u8).clamp(1, 5);
                cx.notify();
            },
            |this, v, window, cx| {
                let s = (v.round() as u8).clamp(1, 5);
                this.send_alcor_update(|a| a.fault_trace.interval_secs = s, window, cx);
            },
            cx,
        );

        let cap_mb = cfg.max_size_mb.clamp(32, 512);
        let cap_est_desc = tr!("system.fault.capVal", hours = est_hours);
        let cap_slider = self.slider_ex(
            "sys-fault-cap-slider",
            cap_mb as f32,
            32.0,
            512.0,
            16.0,
            150.0,
            66.0,
            crate::frontend::widgets::SliderInputMode::Standard,
            format!("{cap_mb} MB"),
            !cfg.enabled,
            |this, v, _, cx| {
                this.held.settings.settings.alcor.fault_trace.max_size_mb =
                    (v.round() as u16).clamp(32, 512);
                cx.notify();
            },
            |this, v, window, cx| {
                let mb = (v.round() as u16).clamp(32, 512);
                this.send_alcor_update(|a| a.fault_trace.max_size_mb = mb, window, cx);
            },
            cx,
        );

        let chk_events = Button::new("sys-fault-chk-events")
            .h(px(28.))
            .px(px(6.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(cfg.enabled, |b| {
                b.hover(move |s| s.bg(p.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let next = !this.held.settings.alcor.fault_trace.include_event_logs;
                        this.send_alcor_update(
                            |a| a.fault_trace.include_event_logs = next,
                            window,
                            cx,
                        );
                    }))
            })
            .when(!cfg.enabled, |b| b.cursor_default())
            .child(self.check_box(cfg.include_event_logs, !cfg.enabled))
            .child(
                div()
                    .text_size(theme::font(12.5))
                    .text_color(if cfg.enabled { p.ink } else { p.muted })
                    .child(label("system.fault.includeEvents")),
            );

        let chk_dump = Button::new("sys-fault-chk-dump")
            .h(px(28.))
            .px(px(6.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(cfg.enabled, |b| {
                b.hover(move |s| s.bg(p.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let next = !this.held.settings.alcor.fault_trace.include_minidump;
                        this.send_alcor_update(
                            |a| a.fault_trace.include_minidump = next,
                            window,
                            cx,
                        );
                    }))
            })
            .when(!cfg.enabled, |b| b.cursor_default())
            .child(self.check_box(cfg.include_minidump, !cfg.enabled))
            .child(
                div()
                    .text_size(theme::font(12.5))
                    .text_color(if cfg.enabled { p.ink } else { p.muted })
                    .child(label("system.fault.includeMinidump")),
            );

        let settings_body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(!cfg.enabled, |d| d.opacity(0.48))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(theme::font(13.))
                            .text_color(if cfg.enabled { p.ink } else { p.muted })
                            .child(label("system.fault.intervalTitle")),
                    )
                    .child(interval_slider),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(theme::font(13.))
                                    .text_color(if cfg.enabled { p.ink } else { p.muted })
                                    .child(label("system.fault.capTitle")),
                            )
                            .child(
                                div()
                                    .text_size(theme::font(11.5))
                                    .text_color(p.muted)
                                    .child(cap_est_desc),
                            ),
                    )
                    .child(cap_slider),
            )
            .child(
                div()
                    .pt(px(2.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.))
                    .child(chk_events)
                    .child(chk_dump),
            )
            .into_any_element();

        // Card 1: Master switch + recording settings merged cleanly
        let mut fault_controls = Vec::new();
        if let Some(pill) = status_pill {
            fault_controls.push(pill);
        }
        fault_controls.push(master_toggle);
        let master_card = self.setting_card(
            "sys-fault-master-card",
            self.glyph("ShieldAlertIcon"),
            label("system.fault.title"),
            Some(label("system.fault.desc").into_any_element()),
            None,
            fault_controls,
            Some(settings_body),
        );

        // Inline config-change status inside Card 2
        let diff_count = ov.config_diff.len();
        let diff_summary = if diff_count == 0 {
            label("system.fault.diffNone")
        } else {
            tr!("system.fault.diffFound", count = diff_count)
        };
        let redetect_btn = self
            .btn_small(
                "sys-fault-redetect",
                label("system.fault.redetect"),
                Some("RefreshIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = fault_trace::refresh_config_snapshot(this.snapshot.as_deref());
                cx.notify();
            }))
            .into_any_element();
        let expand_btn: Option<AnyElement> = (diff_count > 0).then(|| {
            let expanded = self.overlay.fault_diff_expanded;
            let toggle_id = SharedString::from("sys-fault-diff-toggle");
            self.btn_small(
                toggle_id.clone(),
                label(if expanded {
                    "common.collapse"
                } else {
                    "common.expand"
                }),
                None,
                Tone::Ghost,
            )
            .aria_expanded(expanded)
            .child(self.moving_icon(
                &toggle_id,
                if expanded { "ChevronUp" } else { "ChevronDown" },
                Some(p.ink),
                Some(px(12.)),
            ))
            .child(self.icon_probe(&toggle_id))
            .on_click(cx.listener(|this, _, _, cx| {
                this.overlay.fault_diff_expanded = !this.overlay.fault_diff_expanded;
                cx.notify();
            }))
            .into_any_element()
        });
        let diff_rows = super::section_rail::folding(
            "sys-fault-diff-fold".into(),
            diff_count > 0 && self.overlay.fault_diff_expanded,
            0,
            0.,
            div()
                .pt(px(6.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .children(ov.config_diff.iter().map(|df| {
                    div()
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(5.))
                        .bg(p.layer)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.ink)
                                .child(df.field.clone()),
                        )
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(format!("{} → {}", df.previous, df.current)),
                        )
                }))
                .into_any_element(),
            window,
            cx,
        );
        let diff_banner = div()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(if diff_count > 0 {
                p.accent.opacity(0.35)
            } else {
                p.stroke
            })
            .bg(p.background)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                icon("DataIcon", if diff_count > 0 { p.accent } else { p.muted })
                                    .size(px(14.)),
                            )
                            .child(
                                div()
                                    .text_size(theme::font(12.5))
                                    .text_color(if diff_count > 0 { p.ink } else { p.muted })
                                    .child(diff_summary),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .children(expand_btn)
                            .child(redetect_btn),
                    ),
            )
            .children(diff_rows);

        // Card 2: Records + inline config diff + export
        let export_recent_btn = self
            .btn_small(
                "sys-fault-export-recent",
                label("system.fault.exportRecent"),
                Some("DumpIcon"),
                Tone::Accent,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let f = &this.held.settings.alcor.fault_trace;
                this.overlay.diag_export_modal = Some(SystemDiagExportModal {
                    kind: "fault".into(),
                    incident_id: None,
                    game_filter: None,
                    options: DiagnosticExportOptions {
                        include_telemetry: true,
                        include_config: true,
                        include_events: f.include_event_logs,
                        include_minidump: f.include_minidump,
                        include_ai_prompt: true,
                        include_self_diag: true,
                    },
                    cached_estimate: RefCell::new(None),
                });
                cx.notify();
            }))
            .into_any_element();

        let clear_fault_btn = self
            .btn_small(
                "sys-fault-clear",
                label("system.fault.clearAll"),
                Some("TrashIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|_, _, _, cx| {
                fault_trace::clear_all_history();
                cx.notify();
            }))
            .into_any_element();

        let incidents_list: AnyElement = if ov.incidents.is_empty() {
            div()
                .py(px(6.))
                .text_size(theme::font(12.5))
                .text_color(p.muted)
                .child(label("system.fault.noIncidents"))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(ov.incidents.iter().map(|inc| {
                    let inc_id_exp = inc.id.clone();
                    let inc_id_del = inc.id.clone();
                    let unread_badge = inc.unread.then(|| {
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(p.accent.opacity(0.16))
                            .text_size(theme::font(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent)
                            .child(label("system.fault.badgeNew"))
                    });
                    div()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.background)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(theme::font(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.ink)
                                                .child(inc.summary.clone()),
                                        )
                                        .children(unread_badge),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(11.5))
                                        .text_color(p.muted)
                                        .child(format!(
                                            "{}, {} / {} minidump",
                                            inc.id,
                                            inc.events.len(),
                                            inc.minidumps.len()
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    self.btn_small(
                                        SharedString::from(format!("sys-fault-exp-{}", inc.id)),
                                        label("system.fault.exportOne"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let f = &this.held.settings.alcor.fault_trace;
                                            this.overlay.diag_export_modal =
                                                Some(SystemDiagExportModal {
                                                    kind: "fault".into(),
                                                    incident_id: Some(inc_id_exp.clone()),
                                                    game_filter: None,
                                                    options: DiagnosticExportOptions {
                                                        include_telemetry: true,
                                                        include_config: true,
                                                        include_events: f.include_event_logs,
                                                        include_minidump: f.include_minidump,
                                                        include_ai_prompt: true,
                                                        include_self_diag: true,
                                                    },
                                                    cached_estimate: RefCell::new(None),
                                                });
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    self.btn_small(
                                        SharedString::from(format!("sys-fault-del-{}", inc.id)),
                                        label("common.delete"),
                                        None,
                                        Tone::Plain,
                                    )
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| {
                                            fault_trace::delete_incident(&inc_id_del);
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                }))
                .into_any_element()
        };

        let incidents_body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(diff_banner)
            .child(incidents_list)
            .into_any_element();

        let incidents_card = self.setting_card(
            "sys-fault-incidents-card",
            self.glyph("HistoryIcon"),
            label("system.fault.incidentsTitle"),
            Some(
                tr!(
                    "system.fault.ringFoot",
                    mb = format!("{:.1}", ov.ring_bytes as f64 / (1024.0 * 1024.0)),
                    samples = ov.sample_count
                )
                .into_any_element(),
            ),
            None,
            vec![export_recent_btn, clear_fault_btn],
            Some(incidents_body),
        );

        div()
            .w_full()
            .max_w(px(CONTENT))
            .min_w_0()
            .pt(px(8.))
            .pb(px(32.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(master_card)
            .child(incidents_card)
            .into_any_element()
    }

    fn system_stutter_trace_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.nav.palette;
        let cfg = self.held.settings.alcor.stutter_trace.clone();
        let game_features_on = self.held.settings.alcor.game_features_shown_elsewhere();
        let game_sub_on =
            self.held.settings.alcor.game_features_active() && cfg.game_stutter_enabled;
        let is_elevated = self.held.info.elevated;
        let ov = stutter_trace::overview(cfg.enabled, is_elevated);

        let status_pill = cfg.enabled.then(|| {
            let (state_text, state_col) = if let Some(ref game) = ov.active_game {
                (
                    tr!("system.stutter.statusTracking", game = game.clone()),
                    hsla(148. / 360., 0.65, 0.44, 1.0),
                )
            } else {
                (label("system.stutter.statusSystemActive"), p.accent)
            };
            div()
                .px(px(9.))
                .py(px(3.))
                .rounded(px(999.))
                .bg(state_col.opacity(0.14))
                .text_size(theme::font(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(state_col)
                .child(state_text)
                .into_any_element()
        });

        let game_rules_btn = self
            .btn_small(
                "sys-stutter-game-rules",
                label("settings.gameRules.editBtn"),
                Some("FilterIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_dialog("gameRules", json!({}), window, cx);
            }))
            .into_any_element();

        let master_toggle = self.toggle(
            "sys-stutter-enable",
            label("system.stutter.title"),
            cfg.enabled,
            false,
            |this, v, window, cx| {
                if !v {
                    stutter_trace::stop_deep_trace();
                }
                this.send_alcor_update(|a| a.stutter_trace.enabled = v, window, cx);
            },
            window,
            cx,
        );

        let game_sub_toggle = self.toggle(
            "sys-stutter-game-sub",
            label("system.stutter.gameSubTitle"),
            cfg.game_stutter_enabled,
            !cfg.enabled,
            |this, v, window, cx| {
                this.send_alcor_update(|a| a.stutter_trace.game_stutter_enabled = v, window, cx);
            },
            window,
            cx,
        );

        let thresh_ms = cfg.threshold_ms.clamp(30, 500);
        let thresh_slider = self.slider_ex(
            "sys-stutter-thresh-slider",
            thresh_ms as f32,
            30.0,
            500.0,
            5.0,
            150.0,
            60.0,
            crate::frontend::widgets::SliderInputMode::Standard,
            format!("{thresh_ms} ms"),
            !cfg.enabled || !game_sub_on,
            |this, v, _, cx| {
                this.held.settings.settings.alcor.stutter_trace.threshold_ms =
                    (v.round() as u16).clamp(30, 500);
                cx.notify();
            },
            |this, v, window, cx| {
                let ms = (v.round() as u16).clamp(30, 500);
                this.send_alcor_update(|a| a.stutter_trace.threshold_ms = ms, window, cx);
            },
            cx,
        );

        let hk_mark = self.alcor_hotkey_controls(
            "sys-stutter-hk-mark",
            AlcorHotkeySlot::StutterMark,
            &cfg.mark_stutter_hotkey,
            !cfg.enabled,
            window,
            cx,
        );
        let hk_enter = self.alcor_hotkey_controls(
            "sys-stutter-hk-enter",
            AlcorHotkeySlot::GameEntered,
            &cfg.mark_game_start_hotkey,
            !cfg.enabled || !game_sub_on,
            window,
            cx,
        );
        let mark_hk_err = if cfg.enabled {
            self.alcor_hotkey_conflict(AlcorHotkeySlot::StutterMark, &cfg.mark_stutter_hotkey)
        } else {
            None
        };
        let enter_hk_err = if cfg.enabled && game_sub_on {
            self.alcor_hotkey_conflict(AlcorHotkeySlot::GameEntered, &cfg.mark_game_start_hotkey)
        } else {
            None
        };

        let capture_body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(!cfg.enabled, |d| d.opacity(0.48))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(theme::font(13.))
                                            .text_color(if cfg.enabled { p.ink } else { p.muted })
                                            .child(label("system.stutter.hkMarkTitle")),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::font(11.5))
                                            .text_color(p.muted)
                                            .child(label("system.stutter.hkMarkDesc")),
                                    ),
                            )
                            .child(div().flex().items_center().gap(px(6.)).children(hk_mark)),
                    )
                    .when_some(mark_hk_err, |d, err| {
                        d.child(
                            div()
                                .text_size(theme::font(11.5))
                                .text_color(hsla(36. / 360., 0.85, 0.45, 1.0))
                                .child(err),
                        )
                    }),
            )
            .when(game_features_on, |d| {
                d.child(
                    div()
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(p.stroke)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(theme::font(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if cfg.enabled { p.ink } else { p.muted })
                                        .child(label("system.stutter.gameSubTitle")),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(11.5))
                                        .text_color(p.muted)
                                        .child(label("system.stutter.gameSubDesc")),
                                ),
                        )
                        .child(game_sub_toggle),
                )
                .child(
                    div()
                        .when(!game_sub_on, |r| r.opacity(0.48))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(theme::font(13.))
                                .text_color(if cfg.enabled && game_sub_on {
                                    p.ink
                                } else {
                                    p.muted
                                })
                                .child(label("system.stutter.thresholdTitle")),
                        )
                        .child(thresh_slider),
                )
                .child(
                    div()
                        .when(!game_sub_on, |r| r.opacity(0.48))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_size(theme::font(13.))
                                                .text_color(if cfg.enabled && game_sub_on {
                                                    p.ink
                                                } else {
                                                    p.muted
                                                })
                                                .child(label("system.stutter.hkEnterTitle")),
                                        )
                                        .child(
                                            div()
                                                .text_size(theme::font(11.5))
                                                .text_color(p.muted)
                                                .child(label("system.stutter.hkEnterDesc")),
                                        ),
                                )
                                .child(div().flex().items_center().gap(px(6.)).children(hk_enter)),
                        )
                        .when_some(enter_hk_err, |d, err| {
                            d.child(
                                div()
                                    .text_size(theme::font(11.5))
                                    .text_color(hsla(36. / 360., 0.85, 0.45, 1.0))
                                    .child(err),
                            )
                        }),
                )
            })
            .into_any_element();

        // Card 1: Master switch + capture threshold & optional hotkeys
        let mut stutter_controls = Vec::new();
        if let Some(pill) = status_pill {
            stutter_controls.push(pill);
        }
        if game_features_on {
            stutter_controls.push(game_rules_btn);
        }
        stutter_controls.push(master_toggle);
        let master_card = self.setting_card(
            "sys-stutter-master-card",
            self.glyph("PulseIcon"),
            label("system.stutter.title"),
            Some(label("system.stutter.desc").into_any_element()),
            None,
            stutter_controls,
            Some(capture_body),
        );

        // Card 2: Stutter events + periodic patterns + export
        let export_stutter_btn = self
            .btn_small(
                "sys-stutter-export",
                label("system.stutter.exportBtn"),
                Some("DumpIcon"),
                Tone::Accent,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let gf = (!this.overlay.stutter_filter_game.is_empty())
                    .then(|| this.overlay.stutter_filter_game.clone());
                this.overlay.diag_export_modal = Some(SystemDiagExportModal {
                    kind: "stutter".into(),
                    incident_id: None,
                    game_filter: gf,
                    options: DiagnosticExportOptions {
                        include_telemetry: true,
                        include_config: true,
                        include_events: true,
                        include_minidump: false,
                        include_ai_prompt: true,
                        include_self_diag: true,
                    },
                    cached_estimate: RefCell::new(None),
                });
                cx.notify();
            }))
            .into_any_element();

        let clear_stutter_btn = self
            .btn_small(
                "sys-stutter-clear",
                label("system.fault.clearAll"),
                Some("TrashIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|_, _, _, cx| {
                stutter_trace::clear_all_events();
                cx.notify();
            }))
            .into_any_element();

        let mut events_col = div().flex().flex_col().gap(px(8.));
        for pat in &ov.patterns {
            events_col = events_col.child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(p.accent.opacity(0.35))
                    .bg(p.accent.opacity(0.08))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("TipIcon", p.accent).size(px(15.)))
                    .child(
                        div()
                            .flex_1()
                            .text_size(theme::font(12.5))
                            .text_color(p.ink)
                            .child(tr!(
                                "system.stutter.patternLine",
                                game = pat.game_name.clone(),
                                mins = pat.minute_mark,
                                count = pat.occurrences
                            )),
                    ),
            );
        }

        if ov.events.is_empty() {
            events_col = events_col.child(
                div()
                    .py(px(6.))
                    .text_size(theme::font(12.5))
                    .text_color(p.muted)
                    .child(label("system.stutter.noEvents")),
            );
        } else {
            // `ov.events` is already stored newest-first (`insert(0, ...)`); take the newest 24.
            for ev in ov.events.iter().take(24) {
                let causes_txt = if ev.causes.is_empty() {
                    label("system.stutter.causeUnknown")
                } else {
                    let sep = label("system.stutter.causeSep");
                    ev.causes
                        .iter()
                        .map(|c| match c.as_str() {
                            "windowHung" => label("system.stutter.causeWindowHung"),
                            "driverDpc" => label("system.stutter.causeDriverDpc"),
                            "backgroundProcess" => label("system.stutter.causeBackgroundProcess"),
                            "diskLatency" => label("system.stutter.causeDiskLatency"),
                            "vramPressure" => label("system.stutter.causeVramPressure"),
                            "gpuThrottle" => label("system.stutter.causeGpuThrottle"),
                            "cpuSaturation" => label("system.stutter.causeCpuSaturation"),
                            _ => label("system.stutter.causeUnknown"),
                        })
                        .collect::<Vec<_>>()
                        .join(&sep)
                };
                // Lightweight static spike waveform preview (frametime series if available, else CPU load slices)
                let wave_vals: Vec<f32> = if !ev.frames.is_empty() {
                    let step = (ev.frames.len() / 28).max(1);
                    ev.frames
                        .iter()
                        .step_by(step)
                        .take(28)
                        .map(|f| f.frametime_ms)
                        .collect()
                } else {
                    let step = (ev.hw_slices.len() / 28).max(1);
                    ev.hw_slices
                        .iter()
                        .step_by(step)
                        .take(28)
                        .map(|s| s.cpu_pct.max(s.disk_active_pct))
                        .collect()
                };
                let max_wave = wave_vals.iter().copied().fold(1.0f32, f32::max);
                let wave_strip = (!wave_vals.is_empty()).then(|| {
                    div()
                        .w(px(120.))
                        .h(px(26.))
                        .px(px(4.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.layer)
                        .flex()
                        .items_end()
                        .gap(px(1.5))
                        .children(wave_vals.into_iter().map(|v| {
                            let ratio = (v / max_wave).clamp(0.12, 1.0);
                            let col = if ratio >= 0.78 {
                                p.danger
                            } else if ratio >= 0.50 {
                                p.io
                            } else {
                                p.accent.opacity(0.75)
                            };
                            div()
                                .flex_1()
                                .min_w(px(2.))
                                .h(px((ratio * 18.0).max(2.0)))
                                .rounded_t(px(1.))
                                .bg(col)
                        }))
                });
                events_col = events_col.child(
                    div()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.background)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(theme::font(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.ink)
                                                .child(ev.game_name.clone()),
                                        )
                                        .when(ev.manual, |d| {
                                            d.child(
                                                div()
                                                    .px(px(5.))
                                                    .py(px(1.))
                                                    .rounded(px(4.))
                                                    .bg(p.accent.opacity(0.14))
                                                    .text_size(theme::font(10.5))
                                                    .text_color(p.accent)
                                                    .child(label("system.stutter.badgeManual")),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(11.5))
                                        .text_color(p.muted)
                                        .child(format!(
                                            "+{}m{}s, {}",
                                            ev.since_launch_secs / 60,
                                            ev.since_launch_secs % 60,
                                            causes_txt
                                        )),
                                ),
                        )
                        .children(wave_strip)
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(theme::font(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.danger)
                                .child(format!("{:.0} ms", ev.peak_frametime_ms)),
                        ),
                );
            }
        }

        let events_card = self.setting_card(
            "sys-stutter-events-card",
            self.glyph("HistoryIcon"),
            label("system.stutter.eventsTitle"),
            Some(tr!("system.stutter.eventsCount", count = ov.events.len()).into_any_element()),
            None,
            vec![export_stutter_btn, clear_stutter_btn],
            Some(events_col.into_any_element()),
        );

        // Card 3: Optional Advanced Deep Driver Delay Trace (strictly locked when disabled or non-admin)
        let deep_usable = cfg.enabled && is_elevated;
        let deep_slider_val = if cfg.deep_trace_minutes == 0 {
            185.0
        } else {
            cfg.deep_trace_minutes.clamp(10, 180) as f32
        };
        let deep_val_lbl = if cfg.deep_trace_minutes == 0 {
            label("system.stutter.deepUnlimited")
        } else {
            tr!(
                "system.stutter.deepMins",
                mins = cfg.deep_trace_minutes.clamp(10, 180)
            )
        };
        let deep_slider = self.slider_ex(
            "sys-stutter-deep-slider",
            deep_slider_val,
            10.0,
            185.0,
            5.0,
            150.0,
            76.0,
            crate::frontend::widgets::SliderInputMode::DeepTraceMinutes,
            deep_val_lbl,
            !deep_usable,
            |this, v, _, cx| {
                let mins = if v >= 182.5 {
                    0
                } else {
                    (v.round() as u16).clamp(10, 180)
                };
                this.held
                    .settings
                    .settings
                    .alcor
                    .stutter_trace
                    .deep_trace_minutes = mins;
                cx.notify();
            },
            |this, v, window, cx| {
                let mins = if v >= 182.5 {
                    0
                } else {
                    (v.round() as u16).clamp(10, 180)
                };
                this.send_alcor_update(|a| a.stutter_trace.deep_trace_minutes = mins, window, cx);
            },
            cx,
        );
        let deep_pill = if !is_elevated {
            Some(
                div()
                    .px(px(9.))
                    .py(px(3.))
                    .rounded(px(999.))
                    .bg(p.muted.opacity(0.14))
                    .text_size(theme::font(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.muted)
                    .child(label("system.stutter.deepNeedsAdmin"))
                    .into_any_element(),
            )
        } else if deep_usable && ov.deep_trace.active {
            let deep_status_lbl = if ov.deep_trace.unlimited {
                label("system.stutter.deepRunningUnlimited")
            } else {
                let rem = ov.deep_trace.remaining_secs.unwrap_or(0);
                tr!(
                    "system.stutter.deepRunning",
                    mins = rem / 60,
                    secs = format!("{:02}", rem % 60)
                )
            };
            let ok_col = hsla(148. / 360., 0.65, 0.44, 1.0);
            Some(
                div()
                    .px(px(9.))
                    .py(px(3.))
                    .rounded(px(999.))
                    .bg(ok_col.opacity(0.14))
                    .text_size(theme::font(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ok_col)
                    .child(deep_status_lbl)
                    .into_any_element(),
            )
        } else {
            None
        };
        let deep_active = ov.deep_trace.active;
        let deep_mins_now = cfg.deep_trace_minutes;
        let deep_toggle = self.toggle(
            "sys-stutter-deep-toggle",
            label("system.stutter.deepTitle"),
            deep_active,
            !deep_usable,
            move |this, enable, _, cx| {
                if !enable {
                    stutter_trace::stop_deep_trace();
                } else if let Err(err) = stutter_trace::start_deep_trace(deep_mins_now, true) {
                    let msg = if err == "etw_slots_full" {
                        label("system.stutter.deepErrSlotsFull")
                    } else if err == "etw_access_denied" || err == "requires_admin" {
                        label("system.stutter.deepErrAccessDenied")
                    } else if let Some(code) = err.strip_prefix("etw_failed:") {
                        tr!("system.stutter.deepErrFailed", code = code)
                    } else {
                        err
                    };
                    if !this
                        .overlay
                        .toasts
                        .iter()
                        .any(|t| t.leaving.is_none() && t.text == msg)
                    {
                        this.notify_toast(ToastKind::Error, msg);
                    }
                }
                cx.notify();
            },
            window,
            cx,
        );

        let chk_auto_stop = Button::new("sys-stutter-deep-autostop")
            .h(px(28.))
            .px(px(6.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(deep_usable, |b| {
                b.hover(move |s| s.bg(p.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let next = !this
                            .held
                            .settings
                            .alcor
                            .stutter_trace
                            .deep_trace_stop_on_exit;
                        this.send_alcor_update(
                            |a| a.stutter_trace.deep_trace_stop_on_exit = next,
                            window,
                            cx,
                        );
                    }))
            })
            .when(!deep_usable, |b| b.cursor_default())
            .child(self.check_box(cfg.deep_trace_stop_on_exit, !deep_usable))
            .child(
                div()
                    .text_size(theme::font(12.5))
                    .text_color(if deep_usable { p.ink } else { p.muted })
                    .child(label("system.stutter.deepAutoStop")),
            );

        let deep_spike_note = (ov.deep_trace.active || ov.deep_trace.spike_count > 0).then(|| {
            div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .font_features(theme::tabular())
                .child(tr!(
                    "system.stutter.deepSpikesCaptured",
                    count = ov.deep_trace.spike_count
                ))
        });

        let deep_body = div()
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
                            .text_color(if deep_usable { p.ink } else { p.muted })
                            .child(label("system.stutter.deepDurationTitle")),
                    )
                    .child(deep_slider),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(chk_auto_stop)
                    .children(deep_spike_note),
            )
            .into_any_element();

        let mut deep_controls = Vec::new();
        if let Some(pill) = deep_pill {
            deep_controls.push(pill);
        }
        deep_controls.push(deep_toggle);
        let deep_card = div()
            .when(!deep_usable, |d| d.opacity(0.48))
            .child(self.setting_card(
                "sys-stutter-deep-card",
                self.glyph("KernelIcon"),
                label("system.stutter.deepTitle"),
                Some(label("system.stutter.deepDesc").into_any_element()),
                None,
                deep_controls,
                Some(deep_body),
            ));

        // Unified card order matching Fault Trace: monitoring & capture settings above,
        // records & diagnostic export always at the bottom.
        div()
            .w_full()
            .max_w(px(CONTENT))
            .min_w_0()
            .pt(px(8.))
            .pb(px(32.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(master_card)
            .child(deep_card)
            .child(events_card)
            .into_any_element()
    }

    /// Shared Export Diagnostic Pack Preview Modal (`故障追踪` / `游戏卡顿追踪`).
    pub(in crate::frontend) fn diag_export_modal_overlay(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let modal = self.overlay.diag_export_modal.as_ref()?;
        let p = self.nav.palette;
        let is_fault = modal.kind == "fault";
        let opt_key = (
            modal.options.include_telemetry,
            modal.options.include_config,
            modal.options.include_events,
            modal.options.include_minidump,
            modal.options.include_ai_prompt,
            modal.options.include_self_diag,
        );
        let est = {
            let mut slot = modal.cached_estimate.borrow_mut();
            if let Some((k, cached)) = slot.as_ref()
                && *k == opt_key
            {
                cached.clone()
            } else {
                let computed = if is_fault {
                    fault_trace::estimate_export_sizes(modal.options, modal.incident_id.as_deref())
                } else {
                    stutter_trace::estimate_export_sizes(modal.options)
                };
                *slot = Some((opt_key, computed.clone()));
                computed
            }
        };
        let fmt_kb = |bytes: u64| -> String {
            if bytes >= 1024 * 1024 {
                format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
            } else {
                format!("{} KB", (bytes / 1024).max(1))
            }
        };

        let opt = modal.options;
        let toggle_row =
            |id: &'static str, checked: bool, title: String, size_str: String, field: u8| {
                Button::new(id)
                    .w_full()
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if checked {
                        p.accent.opacity(0.4)
                    } else {
                        p.stroke
                    })
                    .bg(if checked {
                        p.accent.opacity(0.06)
                    } else {
                        p.layer
                    })
                    .hover(move |s| s.bg(p.hover))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(m) = this.overlay.diag_export_modal.as_mut() {
                            match field {
                                0 => m.options.include_telemetry = !m.options.include_telemetry,
                                1 => m.options.include_events = !m.options.include_events,
                                2 => m.options.include_minidump = !m.options.include_minidump,
                                3 => m.options.include_config = !m.options.include_config,
                                _ => {}
                            }
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(self.check_box(checked, false))
                            .child(
                                div()
                                    .text_size(theme::font(12.5))
                                    .text_color(p.ink)
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.5))
                            .text_color(p.muted)
                            .child(size_str),
                    )
            };

        let mut rows = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(toggle_row(
                "diag-exp-telemetry",
                opt.include_telemetry,
                label(if is_fault {
                    "system.export.optSamples"
                } else {
                    "system.export.optStutterEvents"
                }),
                fmt_kb(est.telemetry_bytes),
                0,
            ))
            .child(toggle_row(
                "diag-exp-events",
                opt.include_events,
                label(if is_fault {
                    "system.export.optWinEvents"
                } else {
                    "system.export.optDeepDriver"
                }),
                fmt_kb(est.events_bytes),
                1,
            ));
        if is_fault {
            rows = rows.child(toggle_row(
                "diag-exp-dump",
                opt.include_minidump,
                label("system.export.optMinidump"),
                fmt_kb(est.minidump_bytes),
                2,
            ));
        }
        rows = rows.child(toggle_row(
            "diag-exp-config",
            opt.include_config,
            label("system.export.optConfig"),
            fmt_kb(est.config_bytes),
            3,
        ));

        let scrim = div()
            .id("diag-export-modal-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .bg(hsla(0., 0., 0., 0.48))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.overlay.diag_export_modal = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(420.))
                    .p(px(20.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(p.stroke_strong)
                    .bg(widgets::solid(p.background))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(theme::font(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.ink)
                                    .child(label("system.export.modalTitle")),
                            )
                            .child(div().text_size(theme::font(12.)).text_color(p.muted).child(
                                tr!("system.export.totalSize", size = fmt_kb(est.total_bytes)),
                            )),
                    )
                    .child(rows)
                    .child(
                        div()
                            .text_size(theme::font(11.5))
                            .line_height(px(17.))
                            .text_color(p.muted)
                            .child(label("system.export.privacyNote")),
                    )
                    .child(
                        div()
                            .pt(px(4.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                self.btn_small(
                                    "diag-exp-cancel",
                                    label("common.cancel"),
                                    None,
                                    Tone::Plain,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.overlay.diag_export_modal = None;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                self.btn_small(
                                    "diag-exp-confirm",
                                    label("system.export.confirmBtn"),
                                    Some("DumpIcon"),
                                    Tone::Accent,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        let Some(m) = this.overlay.diag_export_modal.take() else {
                                            return;
                                        };
                                        let cmd = if m.kind == "fault" {
                                            AppCommand::AlcorExportFaultZip {
                                                incident_id: m.incident_id,
                                                include_samples: m.options.include_telemetry,
                                                include_events: m.options.include_events,
                                                include_minidump: m.options.include_minidump,
                                                include_config: m.options.include_config,
                                            }
                                        } else {
                                            AppCommand::AlcorExportStutterZip {
                                                game_filter: m.game_filter,
                                                tag_filter: None,
                                                include_events: m.options.include_telemetry,
                                                include_deep_etw: m.options.include_events,
                                                include_config: m.options.include_config,
                                            }
                                        };
                                        this.request(cmd, None, RequestMeta::default(), window, cx);
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            );

        Some(
            deferred(scrim)
                .with_priority(gpui_kit::base::POPUP_PRIORITY - 1)
                .into_any_element(),
        )
    }

    /// Shared on-demand Sleep & Wake diagnostics card used in both `系统 → 睡眠与唤醒`
    /// and `性能 → 电池 → 详情`. Zero background polling: reads Windows power events only on open/refresh.
    pub(in crate::frontend) fn sleep_sessions_card(
        &self,
        show_battery_cols: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        static SLEEP_CACHE: Mutex<Option<Vec<alcor_app::sleep_diag::SleepSessionRecord>>> =
            Mutex::new(None);
        static SLEEP_LOADING: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        let records = if self.options.fixture.is_some() {
            Vec::new()
        } else {
            let cached = SLEEP_CACHE.lock().ok().and_then(|g| g.clone());
            match cached {
                Some(v) => v,
                None => {
                    if !SLEEP_LOADING.swap(true, std::sync::atomic::Ordering::AcqRel) {
                        cx.spawn(async move |this, cx| {
                            let res = cx
                                .background_executor()
                                .spawn(async move {
                                    alcor_app::sleep_diag::query_recent_sleep_sessions(14)
                                })
                                .await;
                            if let Ok(mut g) = SLEEP_CACHE.lock() {
                                *g = Some(res);
                            }
                            SLEEP_LOADING.store(false, std::sync::atomic::Ordering::Release);
                            let _ = this.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                    }
                    Vec::new()
                }
            }
        };
        let p = self.nav.palette;
        let refresh_btn = self
            .btn_small(
                if show_battery_cols {
                    "bat-sleep-refresh"
                } else {
                    "sys-sleep-refresh"
                },
                label("system.refresh"),
                Some("RefreshIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|_, _, _, cx| {
                if !SLEEP_LOADING.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    cx.spawn(async move |this, cx| {
                        let res =
                            cx.background_executor()
                                .spawn(async move {
                                    alcor_app::sleep_diag::query_recent_sleep_sessions(14)
                                })
                                .await;
                        if let Ok(mut g) = SLEEP_CACHE.lock() {
                            *g = Some(res);
                        }
                        SLEEP_LOADING.store(false, std::sync::atomic::Ordering::Release);
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
            }))
            .into_any_element();

        let fmt_local = |ms: u64| -> String {
            let secs = (ms / 1000) as i64;
            if let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(secs) {
                let off = time::UtcOffset::local_offset_at(dt).unwrap_or(time::UtcOffset::UTC);
                let l = dt.to_offset(off);
                format!(
                    "{:02}-{:02} {:02}:{:02}",
                    u8::from(l.month()),
                    l.day(),
                    l.hour(),
                    l.minute()
                )
            } else {
                "—".into()
            }
        };
        let fmt_dur = |secs: u64| -> String {
            let h = secs / 3600;
            let m = (secs % 3600) / 60;
            if h > 0 {
                tr!("system.sleep.durHm", hours = h, mins = m)
            } else {
                tr!("system.sleep.durM", mins = m.max(1))
            }
        };

        let mut list = div().flex().flex_col().gap(px(6.));
        if records.is_empty() {
            list = list.child(
                div()
                    .py(px(8.))
                    .text_size(theme::font(12.5))
                    .text_color(p.muted)
                    .child(label("system.sleep.empty")),
            );
        } else {
            for rec in records.iter().take(20) {
                let kind_lbl = match rec.kind {
                    alcor_app::sleep_diag::SleepKind::ModernStandby => {
                        label("system.sleep.kindModern")
                    }
                    alcor_app::sleep_diag::SleepKind::ClassicSleep => {
                        label("system.sleep.kindClassic")
                    }
                };
                let bat_badge = (show_battery_cols && rec.drain_pct.is_some()).then(|| {
                    let d = rec.drain_pct.unwrap_or(0);
                    let rate_txt = if d > 0 {
                        rec.drain_pct_per_hour
                            .filter(|&r| r > 0.0)
                            .map(|r| format!(" ({r:.1}%/h)"))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let tone_col = if d > 0 && rec.drain_pct_per_hour.is_some_and(|r| r >= 2.5) {
                        p.danger
                    } else if d < 0 {
                        p.accent
                    } else {
                        p.muted
                    };
                    let label_txt = if d > 0 {
                        format!("-{d}%{rate_txt}")
                    } else if d < 0 {
                        format!("+{}%", d.abs())
                    } else {
                        "0%".to_owned()
                    };
                    div()
                        .flex_shrink_0()
                        .text_size(theme::font(12.))
                        .font_features(theme::tabular())
                        .text_color(tone_col)
                        .child(label_txt)
                });
                list = list.child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.background)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .text_size(theme::font(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .font_features(theme::tabular())
                                                .text_color(p.ink)
                                                .child(format!(
                                                    "{} → {} · {}",
                                                    fmt_local(rec.sleep_ms),
                                                    fmt_local(rec.wake_ms),
                                                    fmt_dur(rec.duration_secs)
                                                )),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(p.accent.opacity(0.12))
                                                .text_size(theme::font(11.))
                                                .text_color(p.accent)
                                                .child(kind_lbl),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(11.5))
                                        .text_color(p.muted)
                                        .truncate()
                                        .child(tr!(
                                            "system.sleep.wakeSource",
                                            source = rec.wake_source.clone()
                                        )),
                                ),
                        )
                        .children(bat_badge),
                );
            }
        }

        self.setting_card(
            if show_battery_cols {
                "bat-sleep-card"
            } else {
                "sys-sleep-card"
            },
            self.glyph("BatteryIcon"),
            label("system.sleep.title"),
            Some(label("system.sleep.desc").into_any_element()),
            None,
            vec![refresh_btn],
            Some(list.into_any_element()),
        )
    }

    fn system_sleep_diag_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_battery = alcor_core::qos::has_system_battery();
        div()
            .w_full()
            .max_w(px(CONTENT))
            .min_w_0()
            .pt(px(10.))
            .pb(px(32.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.sleep_sessions_card(has_battery, cx))
            .into_any_element()
    }
}
