//! Battery and NPU performance detail views.
use super::super::super::*;
use super::{Device, DevicePage, HALF_MIN, MAIN_MIN, duration, missing, or_missing};
use charts::{ChartHeight, Line, Look, MetricFormat, Scale};

/// Whole-percent utilization of an NPU, or `None` when no reading is available.
pub(in crate::frontend::pages::performance) fn npu_percent(
    npu: &alcor_core::hardware::NpuStats,
) -> Option<u64> {
    npu.util
        .map(f64::from)
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0., 100.).round() as u64)
}

pub(super) fn battery_state(state: &str) -> String {
    label(&format!("performance.battery.state.{state}"))
}

fn chemistry(code: &str) -> String {
    let id = match code.to_uppercase().as_str() {
        "LION" | "LI-I" => "liIon",
        "LIP" | "LIPO" => "liPoly",
        "PBAC" => "leadAcid",
        "NICD" => "niCd",
        "NIMH" => "niMh",
        "RAM" => "alkaline",
        _ if code.is_empty() => return missing(),
        _ => return code.into(),
    };
    label(&format!("performance.battery.chemistries.{id}"))
}

fn watt_hours(milliwatt_hours: Option<u32>) -> String {
    milliwatt_hours
        .map(f64::from)
        .filter(|v| *v > 0.)
        .map(|v| crate::regional::number!("{:.1} Wh", v / 1000.))
        .unwrap_or_else(missing)
}

impl Desktop {
    pub(super) fn npu_view(
        &self,
        device: &Device,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = self.nav.palette;
        let Some(npu) = self
            .snapshot
            .as_deref()
            .and_then(|snap| snap.hardware.npus.get(device.index))
        else {
            return Vec::new();
        };
        let util = npu_percent(npu);
        let stats = vec![self.stat(
            label("performance.npu.utilization"),
            util.map(|v| v.to_string()).unwrap_or_else(missing),
            util.map(|_| "%".into()),
            None,
        )];
        vec![
            self.perf_head(device.title.clone(), Some(device.model.clone()), None),
            self.chart_view(
                "npu-utilization",
                &[Line::new(
                    format!("hardware.npus.{}.util", device.index),
                    p.npu,
                )],
                Some(Scale::Fixed(100.)),
                ChartHeight::Fill,
                Look::boxed(label("performance.npu.utilizationChart"))
                    .top("100%")
                    .format(MetricFormat::RoundPercent)
                    .min_height(px(MAIN_MIN)),
                cx,
            ),
            self.perf_stats(stats, Vec::new(), false, window),
        ]
    }

    pub(super) fn battery_view(
        &self,
        device: &Device,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = self.nav.palette;
        let Some(battery) = self
            .snapshot
            .as_deref()
            .and_then(|snap| snap.hardware.batteries.get(device.index))
        else {
            return Vec::new();
        };
        let info = &battery.info;
        // Record at most 1 daily battery health snapshot (fast-path = 1 atomic load).
        alcor_app::battery_health::maybe_record_daily(
            info.designed_capacity,
            info.full_capacity,
            info.cycle_count,
        );
        let prefix = format!("hardware.batteries.{}", device.index);
        let state = battery.state;
        let ac_deficit = alcor_app::battery_health::evaluate_ac_power_deficit(
            alcor_core::qos::is_physical_ac_power(),
            state,
            battery.rate,
        );
        let flow = label(if state == "charging" {
            "performance.battery.chargeRate"
        } else {
            "performance.battery.dischargeRate"
        });
        let health = info
            .full_capacity
            .map(f64::from)
            .zip(info.designed_capacity.map(f64::from))
            .filter(|(full, design)| *full > 0. && *design > 0.)
            .map(|(full, design)| full / design * 100.);
        let mut stats = vec![
            self.stat(
                label("performance.battery.level"),
                format!("{}", f64::from(battery.percent).round()),
                Some("%".into()),
                None,
            ),
            self.stat_element(
                label("common.status"),
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .child(battery_state(state))
                    .into_any_element(),
                None,
            ),
        ];
        if let Some(rate) = battery.rate.map(f64::from) {
            stats.push(self.stat(
                flow.clone(),
                charts::watts(rate.abs() / 1000.),
                Some("W".into()),
                None,
            ));
        }
        if let Some(voltage) = battery.voltage.map(f64::from).filter(|v| *v > 0.) {
            stats.push(self.stat(
                label("performance.battery.voltage"),
                crate::regional::number!("{:.2}", voltage / 1000.),
                Some("V".into()),
                None,
            ));
        }
        if let Some(remaining) = battery.remaining.map(f64::from).filter(|v| *v > 0.) {
            stats.push(self.stat(
                label("performance.battery.remaining"),
                duration(remaining),
                None,
                None,
            ));
        }
        if let Some(health) = health {
            stats.push(self.stat(
                label("performance.battery.health"),
                format!("{}", health.round()),
                Some("%".into()),
                None,
            ));
        }
        if let Some(cycles) = info.cycle_count.filter(|v| *v > 0) {
            stats.push(self.stat(
                label("performance.battery.cycles"),
                format!("{cycles}"),
                None,
                None,
            ));
        }
        if let Some(celsius) = battery
            .temperature
            .map(f64::from)
            .filter(|v| v.is_finite() && *v > -50.0 && *v < 150.0)
        {
            stats.push(self.stat(
                label("common.resource.temperature"),
                format!("{}", celsius.round()),
                Some("°C".into()),
                None,
            ));
        }
        let plain = |value: String| div().child(value).into_any_element();
        let mut rows = vec![
            (
                label("performance.battery.capacity"),
                plain(watt_hours(battery.capacity)),
            ),
            (
                label("performance.battery.fullCapacity"),
                plain(watt_hours(info.full_capacity)),
            ),
            (
                label("performance.battery.designCapacity"),
                plain(watt_hours(info.designed_capacity)),
            ),
            (
                label("performance.battery.chemistry"),
                plain(chemistry(&info.chemistry)),
            ),
            (
                label("performance.battery.manufacturer"),
                plain(or_missing(&info.manufacturer)),
            ),
            (
                label("performance.battery.model"),
                plain(or_missing(&info.name)),
            ),
            (
                label("performance.battery.serial"),
                plain(or_missing(&info.serial)),
            ),
        ];
        if let Some(date) = info.manufactured.as_deref().filter(|d| !d.is_empty()) {
            rows.push((
                label("performance.battery.manufactured"),
                plain(date.into()),
            ));
        }
        let model = [info.manufacturer.as_str(), info.name.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let page = self.hardware_page("batteryPage");
        let head = self.perf_head(
            label("performance.battery.title"),
            Some(model),
            Some(self.hardware_tabs("batteryPage", page, cx)),
        );
        if page == DevicePage::Details {
            return vec![head, self.battery_details_view(battery, cx)];
        }
        let mut out = vec![
            head,
            self.chart_view(
                "battery-level",
                &[Line::new(format!("{prefix}.percent"), p.battery)],
                Some(Scale::Fixed(100.)),
                ChartHeight::Fill,
                Look::boxed(label("performance.battery.level"))
                    .top("100%")
                    .format(MetricFormat::RoundPercent)
                    .min_height(px(HALF_MIN)),
                cx,
            ),
        ];
        if battery.rate.is_some() {
            out.push(
                div()
                    .mt(px(18.))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        self.chart_view(
                            "battery-rate",
                            &[
                                Line::new(format!("{prefix}.rate"), p.battery)
                                    .magnitude(1. / 1000.),
                            ],
                            Some(Scale::Round {
                                floor: 5.,
                                unit: "W",
                            }),
                            ChartHeight::Fill,
                            Look::boxed(flow)
                                .format(MetricFormat::Watts)
                                .min_height(px(HALF_MIN)),
                            cx,
                        ),
                    )
                    .into_any_element(),
            );
        }
        out.push(self.perf_stats(stats, rows, false, window));
        if ac_deficit {
            out.push(self.perf_note(label("performance.battery.acDeficitNote")));
        }
        if let Some(health) = health.filter(|h| *h < 80.) {
            out.push(self.perf_note(tr!(
                "performance.battery.wornNote",
                percent = health.round()
            )));
        }
        out
    }

    fn battery_details_view(
        &self,
        battery: &alcor_core::hardware::BatteryStats,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.nav.palette;
        let info = &battery.info;
        let history = alcor_app::battery_health::load_history();
        let cur_health = info
            .full_capacity
            .map(f64::from)
            .zip(info.designed_capacity.map(f64::from))
            .filter(|(f, d)| *f > 0. && *d > 0.)
            .map(|(f, d)| (f / d * 100.0) as f32);

        // Card 1: Battery health degradation history
        let summary_line = match (history.first(), history.last()) {
            (Some(first), Some(last)) if history.len() >= 2 => tr!(
                "performance.battery.healthTrendSummary",
                fromDate = first.date.clone(),
                fromPct = format!("{:.1}", first.health_pct),
                toPct = format!("{:.1}", last.health_pct),
                days = history.len()
            ),
            _ => match cur_health {
                Some(pct) => tr!(
                    "performance.battery.healthSingleSummary",
                    pct = format!("{pct:.1}")
                ),
                None => label("performance.battery.healthNoData"),
            },
        };

        let trend_bars: AnyElement = if history.is_empty() {
            div()
                .py(px(8.))
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("performance.battery.healthEmpty"))
                .into_any_element()
        } else {
            let slice_start = history.len().saturating_sub(30);
            let recent = &history[slice_start..];
            let min_pct = recent
                .iter()
                .map(|pt| pt.health_pct)
                .fold(100.0f32, f32::min)
                .min(85.0);
            let max_pct = recent
                .iter()
                .map(|pt| pt.health_pct)
                .fold(100.0f32, f32::max)
                .max(min_pct + 5.0);
            let span = (max_pct - min_pct).max(1.0);
            let bar_row = div()
                .w_full()
                .h(px(72.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.background)
                .flex()
                .items_end()
                .gap(px(3.))
                .children(recent.iter().map(|pt| {
                    let frac = ((pt.health_pct - min_pct) / span).clamp(0.12, 1.0);
                    let h = (frac * 54.0).max(6.0);
                    let color = if pt.health_pct < 80.0 {
                        p.danger
                    } else {
                        p.battery
                    };
                    div()
                        .flex_1()
                        .min_w(px(4.))
                        .h(px(h))
                        .rounded_t(px(2.))
                        .bg(color.opacity(0.82))
                }));
            let axis_row = div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(recent.first().map(|pt| pt.date.clone()).unwrap_or_default())
                .child(recent.last().map(|pt| pt.date.clone()).unwrap_or_default());
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(bar_row)
                .child(axis_row)
                .into_any_element()
        };

        let cap_meta = div()
            .flex()
            .flex_wrap()
            .gap(px(16.))
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .child(format!(
                "{} {}",
                label("performance.battery.designCapacity"),
                watt_hours(info.designed_capacity)
            ))
            .child(format!(
                "{} {}",
                label("performance.battery.fullCapacity"),
                watt_hours(info.full_capacity)
            ))
            .when_some(info.cycle_count.filter(|&c| c > 0), |d, c| {
                d.child(format!("{} {c}", label("performance.battery.cycles")))
            });

        let health_card = div()
            .p(px(14.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(theme::font(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.ink)
                            .child(label("performance.battery.healthHistoryTitle")),
                    )
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(summary_line),
                    ),
            )
            .child(cap_meta)
            .child(trend_bars);

        let sleep_card = self.sleep_sessions_card(true, cx);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pb(px(18.))
            .child(health_card)
            .child(sleep_card)
            .into_any_element()
    }
}
