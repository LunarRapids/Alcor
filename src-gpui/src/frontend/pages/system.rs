//! "系统" page:
//! 1. Clean raw Hardware Information (Model Info + System Info + 9-category raw device table,
//!    static on-demand read with zero background polling, click-to-copy row & copy-all specs).
//! 2. Windows System Log & Crash Dump folders (8 native OS log directories with one-click Explorer open).
use super::*;
use crate::frontend::widgets::{ToastKind, Tone};
use argus_core::hardware::{HardwareInventory, collect_hardware_inventory};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

/// The column's width, comfortable for 2-column summary + log grids.
const CONTENT: f32 = 880.;

static INVENTORY_CACHE: Mutex<Option<HardwareInventory>> = Mutex::new(None);

fn cached_inventory(force_refresh: bool) -> HardwareInventory {
    if !force_refresh {
        if let Ok(g) = INVENTORY_CACHE.lock() {
            if let Some(ref inv) = *g {
                return inv.clone();
            }
        }
    }
    let fresh = collect_hardware_inventory();
    if let Ok(mut g) = INVENTORY_CACHE.lock() {
        *g = Some(fresh.clone());
    }
    fresh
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
    pub(in crate::frontend) fn poll_system(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        let epoch = self.nav.page_epoch;
        if self.nav.system_epoch != Some(epoch) {
            self.nav.system_epoch = Some(epoch);
            let _ = cached_inventory(false);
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

        let mem_lines = if !inv.memory_modules.is_empty() {
            inv.memory_modules.clone()
        } else if let Some(h) = hw {
            let gb = h.memory.installed / (1024 * 1024 * 1024);
            let mut s = if gb > 0 {
                format!("{gb} GB")
            } else {
                "—".to_string()
            };
            if let Some(ref k) = h.memory.kind {
                s.push(' ');
                s.push_str(k);
            }
            if let Some(spd) = h.memory.speed {
                s.push_str(&format!(" {spd} MHz"));
            }
            vec![s]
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
        let narrow = f32::from(window.viewport_size().width) - side_width < 640.;
        let p = self.nav.palette;
        let inv = cached_inventory(false);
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
                        .on_click(cx.listener(|this, _, _, cx| {
                            let _ = cached_inventory(true);
                            this.notify_toast(ToastKind::Info, label("system.refreshed"));
                            cx.notify();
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
                            cx.write_to_clipboard(ClipboardItem::new_string(all_copy_text.clone()));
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
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_line.clone()));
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
                let mut r = div().flex().gap(px(10.)).child(build_log_card(&pair[0], cx));
                if let Some(second) = pair.get(1) {
                    r = r.child(build_log_card(second, cx));
                }
                log_grid = log_grid.child(r);
            }
        }

        let body = div()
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
            .child(log_grid);

        div()
            .size_full()
            .min_h_0()
            .px(px(12.))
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
            )
            .into_any_element()
    }
}
