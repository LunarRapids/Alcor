//! The taskbar monitor's offset on the components page, under its place:
//! how far it keeps from the tray or from the taskbar's start, rendered with
//! Alcor's native Fluent continuous slider (opaque thumb, UI sans readout,
//! click-to-edit px input) and a reset button. Each side keeps its own offset,
//! and the taskbar layout automatically stops clear of Alcor's taskbar media
//! player and Windows widgets.
use super::*;
use crate::frontend::monitors::MonitorPatch;
use crate::frontend::widgets::{ButtonExt, SliderInputMode};
use crate::settings::{MAX_TASKBAR_OFFSET, TaskbarMonitorPatch, TaskbarPlace};

/// How far the slider reaches while the monitor's room is not known.
const UNKNOWN_MOST: u16 = 600;
/// Track width of the continuous offset slider, logical pixels.
const SLIDER_TRACK_W: f32 = 260.;

/// A text of the offset's (`components.taskbar.offset.*`).
fn wording(key: &str) -> String {
    label(&format!("components.taskbar.offset.{key}"))
}

/// What the offset's row says of `side`, its taskbar `vertical`: from what
/// it keeps the monitor, and which way it moves it.
fn words(side: TaskbarPlace, vertical: bool) -> (&'static str, &'static str) {
    match (side, vertical) {
        (TaskbarPlace::Tray, false) => ("trayDesc", "roomLeft"),
        (TaskbarPlace::Tray, true) => ("trayDesc", "roomUp"),
        (TaskbarPlace::Start, false) => ("startDesc", "roomRight"),
        (TaskbarPlace::Start, true) => ("topDesc", "roomDown"),
    }
}

impl Desktop {
    /// The side whose offset the row changes: the one the monitor lies on,
    /// or the one asked for while it shows nowhere.
    fn offset_side(&self) -> TaskbarPlace {
        crate::shell::taskbar_reach()
            .map_or(self.held.settings.taskbar_monitor.place, |reach| reach.side)
    }

    /// Sets the offset of the side the monitor lies on; the monitor moves at
    /// once. Always sends the patch so dragging (which mutates local preview
    /// state) persists on commit.
    fn set_taskbar_offset(&mut self, offset: u16, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.offset_side();
        let offset = offset.min(MAX_TASKBAR_OFFSET);
        let patch = TaskbarMonitorPatch::offset(side, offset);
        self.change_monitor(MonitorPatch::Taskbar(patch), window, cx);
    }

    /// The place card: the side asked for, and under it the offset of the
    /// side the monitor lies on.
    pub(super) fn taskbar_place_card(
        &mut self,
        place: AnyElement,
        disabled: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SectionCard {
        let p = self.nav.palette;
        let reach = (!disabled).then(crate::shell::taskbar_reach).flatten();
        let monitor = &self.held.settings.taskbar_monitor;
        let side = reach.map_or(monitor.place, |reach| reach.side);
        let vertical = reach.is_some_and(|reach| reach.vertical);
        let offset = monitor.offsets.of(side);
        let most = reach.map_or(UNKNOWN_MOST.max(offset), |reach| reach.most.max(1));
        let (desc, room) = words(side, vertical);
        let title = wording("title");

        let slider_el = self.slider_ex(
            "components-taskbar-offset",
            f32::from(offset.min(most)),
            0.0,
            f32::from(most),
            1.0,
            SLIDER_TRACK_W,
            68.0,
            SliderInputMode::Standard,
            format!("{offset} {}", wording("unit")),
            disabled,
            move |this, val, _window, cx| {
                let px_off = val.round().clamp(0.0, f32::from(MAX_TASKBAR_OFFSET)) as u16;
                let s = this.offset_side();
                this.held.settings.settings.taskbar_monitor.offsets =
                    this.held.settings.settings.taskbar_monitor.offsets.with(s, px_off);
                crate::shell::apply_taskbar_monitor(&this.host, &this.held.settings.taskbar_monitor);
                cx.notify();
            },
            move |this, val, window, cx| {
                let px_off = val.round().clamp(0.0, f32::from(MAX_TASKBAR_OFFSET)) as u16;
                this.set_taskbar_offset(px_off, window, cx);
            },
            cx,
        );

        // How far every reading still shows, marked under the slider track where
        // the slider reaches past it.
        let tick = reach
            .and_then(|reach| reach.whole)
            .filter(|whole| *whole < most)
            .map(|whole| {
                let x = (SLIDER_TRACK_W * (f32::from(whole) / f32::from(most)))
                    .clamp(0.0, SLIDER_TRACK_W);
                div()
                    .absolute()
                    .left(px(x - 1.))
                    .top(px(21.))
                    .w(px(2.))
                    .h(px(5.))
                    .rounded(px(1.))
                    .bg(p.faint)
            });
        let caption = match reach {
            None => wording("unknown"),
            Some(reach) => match reach.whole.filter(|whole| offset <= *whole) {
                Some(whole) if whole == offset => wording("farthest"),
                Some(whole) => theme::counted(
                    &format!("components.taskbar.offset.{room}"),
                    u64::from(whole - offset),
                    &[],
                ),
                None => theme::counted(
                    "components.taskbar.offset.cut",
                    crate::shell::taskbar_cut().len().max(1) as u64,
                    &[],
                ),
            },
        };

        let reset = self
            .btn(
                "setting-taskbarOffset-reset",
                wording("reset"),
                None,
                Tone::Plain,
            )
            .inert(disabled || offset == 0)
            .when(self.options.test, |button| {
                button.child(crate::frontend::layout::anchor_probe(
                    "taskbarOffset-reset",
                    self.nav.anchors.clone(),
                ))
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.set_taskbar_offset(0, window, cx);
                cx.notify();
            }));

        let body = div()
            .flex()
            .flex_col()
            .pt(px(12.))
            .border_t_1()
            .border_color(p.stroke)
            .child(div().text_size(theme::font(14.)).child(title.clone()))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(wording(desc)),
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
                            .child(slider_el)
                            .children(tick),
                    )
                    .child(reset),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(caption),
            );
        let place_title = label("components.taskbar.place.title");
        let place_desc = label("components.taskbar.place.desc");
        let element = self.setting_card(
            "taskbarPlace",
            self.glyph("ColumnsIcon"),
            place_title.clone(),
            Some(place_desc.clone().into_any_element()),
            None,
            vec![place],
            Some(body.into_any_element()),
        );
        SectionCard::new(element, [place_title, place_desc, title, wording(desc)])
            .disabled(disabled)
    }
}
