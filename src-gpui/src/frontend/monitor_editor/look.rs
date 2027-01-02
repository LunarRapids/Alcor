//! How the desktop monitor looks and behaves, in its editor: its style and
//! what goes with it, its size, its colours and how much it lets through;
//! and how its window answers the pointer and sits among the others.
use super::shots::{Frame, Pick, View};
use super::spacing::{gap_name, gap_patch, gap_widths};
use super::*;
use crate::frontend::state::ColorTarget;
use crate::frontend::widgets::Handler;
use crate::settings::{
    ColorMode, DEFAULT_CORNER, DEFAULT_TASKBAR_CARD_WIDTH, DEFAULT_TILES_WIDTH, DESK_ZOOM,
    DeskColumns, DeskStyle, DesktopMonitor, Gap, MAX_CORNER, TASKBAR_CARD_WIDTH, TILES_WIDTH,
    TaskbarWidthMode,
};
use alcor_view_logic::desk_spacing::desk_gap_range;
use gpui_kit::component::slider::SliderEvent;

/// A number of a monitor's a slider sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::frontend) enum Slide {
    Background,
    Zoom,
    Width,
    /// How round the corners of the cards are.
    Corner,
    /// How opaque all of the desktop's monitor is, and the taskbar's.
    Opacity,
    BarOpacity,
    BarCardWidth,
    /// A gap in a monitor (`spacing`).
    Gap(Monitor, Gap),
}

impl Slide {
    /// What tests know it by.
    fn key(self) -> &'static str {
        match self {
            Self::Background => "desktopBackground",
            Self::Zoom => "desktopZoom",
            Self::Width => "desktopWidth",
            Self::Corner => "desktopCorner",
            Self::Opacity => "desktopOpacity",
            Self::BarOpacity => "taskbarOpacity",
            Self::BarCardWidth => "taskbarCardWidth",
            // The editor shows one monitor's at a time.
            Self::Gap(_, gap) => match gap {
                Gap::Edge => "gap-edge",
                Gap::Groups => "gap-groups",
                Gap::Inside => "gap-inside",
                Gap::Within => "gap-within",
                Gap::Name => "gap-name",
                Gap::Unit => "gap-unit",
                Gap::Rows => "gap-rows",
            },
        }
    }

    fn title(self) -> String {
        label(match self {
            Self::Background => "components.desktop.background.title",
            Self::Zoom => "components.desktop.zoom.title",
            Self::Width => "components.desktop.width.title",
            Self::Corner => "components.desktop.corner.title",
            Self::Opacity => "components.desktop.opacity.title",
            Self::BarOpacity => "components.taskbar.opacity.title",
            Self::BarCardWidth => "components.taskbar.width.sliderTitle",
            Self::Gap(monitor, gap) => return gap_name(monitor, gap),
        })
    }

    /// The least and the most of it, and how far a step goes.
    pub(super) fn range(self) -> (u16, u16, u16) {
        match self {
            Self::Background => (0, 100, 5),
            Self::Zoom => (
                u16::from(*DESK_ZOOM.start()),
                u16::from(*DESK_ZOOM.end()),
                5,
            ),
            Self::Width => (*TILES_WIDTH.start(), *TILES_WIDTH.end(), 4),
            Self::Corner => (0, u16::from(MAX_CORNER), 1),
            Self::Opacity => (5, 100, 1),
            Self::BarOpacity => (0, 100, 5),
            Self::BarCardWidth => (*TASKBAR_CARD_WIDTH.start(), *TASKBAR_CARD_WIDTH.end(), 2),
            Self::Gap(monitor, gap) => {
                let range = match monitor {
                    Monitor::Desktop => desk_gap_range(gap),
                    Monitor::Taskbar => gap.range(),
                };
                (u16::from(*range.start()), u16::from(*range.end()), 1)
            }
        }
    }

    /// What it is put back to; none where the monitor has nothing it sets.
    pub(super) fn usual(self, settings: &crate::settings::Settings) -> Option<u16> {
        Some(match self {
            Self::Background | Self::Zoom | Self::BarOpacity => 100,
            Self::Opacity => u16::from(DesktopMonitor::default().opacity),
            Self::Width => DEFAULT_TILES_WIDTH,
            Self::BarCardWidth => DEFAULT_TASKBAR_CARD_WIDTH,
            Self::Corner => u16::from(DEFAULT_CORNER),
            Self::Gap(monitor, gap) => u16::from(gap_widths(settings, monitor, gap)?.1),
        })
    }

    fn of(self, settings: &crate::settings::Settings) -> u16 {
        let desktop = &settings.desktop_monitor;
        match self {
            Self::Background => u16::from(desktop.background),
            Self::Zoom => u16::from(desktop.zoom),
            Self::Width => desktop.tiles_width,
            Self::Corner => u16::from(desktop.corner),
            Self::Opacity => u16::from(desktop.opacity),
            Self::BarOpacity => u16::from(settings.taskbar_monitor.opacity),
            Self::BarCardWidth => settings.taskbar_monitor.card_width,
            Self::Gap(monitor, gap) => {
                gap_widths(settings, monitor, gap).map_or(0, |(width, _)| u16::from(width))
            }
        }
    }

    /// The change that sets it to `value` in `settings`. A gap as wide as
    /// its density has it follows that again.
    fn patch(self, value: u16, settings: &crate::settings::Settings) -> MonitorPatch {
        let percent = u8::try_from(value).ok();
        let desktop = match self {
            Self::Gap(monitor, gap) => {
                let own = percent.filter(|_| self.usual(settings) != Some(value));
                return gap_patch(monitor, gap, own);
            }
            Self::BarOpacity => {
                return MonitorPatch::Taskbar(TaskbarMonitorPatch {
                    opacity: percent,
                    ..Default::default()
                });
            }
            Self::BarCardWidth => {
                return MonitorPatch::Taskbar(TaskbarMonitorPatch {
                    card_width: Some(value),
                    ..Default::default()
                });
            }
            Self::Background => DesktopMonitorPatch {
                background: percent,
                ..Default::default()
            },
            Self::Zoom => DesktopMonitorPatch {
                zoom: percent,
                ..Default::default()
            },
            Self::Width => DesktopMonitorPatch {
                tiles_width: Some(value),
                ..Default::default()
            },
            Self::Corner => DesktopMonitorPatch {
                corner: percent,
                ..Default::default()
            },
            Self::Opacity => DesktopMonitorPatch {
                opacity: percent,
                ..Default::default()
            },
        };
        MonitorPatch::Desktop(desktop)
    }

    fn written(self, value: u16) -> String {
        match self {
            Self::Width | Self::BarCardWidth | Self::Corner | Self::Gap(..) => {
                format!("{value} {}", label("components.taskbar.offset.unit"))
            }
            _ => format!("{value}%"),
        }
    }
}

/// The styles offered: every one for the panel; for the strip, which looks
/// one way in all but the tiles and the matrix, those and that one.
fn styles(strip: bool) -> &'static [DeskStyle] {
    if strip {
        &[DeskStyle::Tiles, DeskStyle::Matrix, DeskStyle::List]
    } else {
        &DeskStyle::ALL
    }
}

/// What `style` is called among `styles`.
pub(in crate::frontend) fn style_name(style: DeskStyle, strip: bool) -> String {
    if strip && !style.blocks() {
        label("components.desktop.style.classic")
    } else {
        label(&format!("components.desktop.style.{}", String::from(style)))
    }
}

/// What tests know the choice of `style` by.
fn style_key(style: DeskStyle) -> &'static str {
    match style {
        DeskStyle::Tiles => "tiles",
        DeskStyle::Matrix => "matrix",
        DeskStyle::List => "list",
        DeskStyle::Curves => "curves",
        DeskStyle::Gauges => "gauges",
    }
}

impl Desktop {
    /// How the desktop monitor's style lays out its readings, and how large
    /// it is.
    pub(super) fn desk_shape_cards(
        &mut self,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let monitor = self.held.settings.desktop_monitor.clone();
        let mut size = Vec::new();
        if monitor.layout == DeskLayout::Panel {
            match monitor.style {
                DeskStyle::Tiles => size.push(self.slide_row(Slide::Width, window, cx)),
                DeskStyle::Matrix => size.push(self.columns_row(&monitor, cx)),
                _ => {}
            }
        }
        size.push(self.slide_row(Slide::Zoom, window, cx));
        let size = self.editor_card(Some(label("components.editor.look.size")), size);
        let dress = self.desk_dress_rows(&monitor, room, window, cx);
        let dress = (!dress.is_empty()).then(|| {
            let strip = monitor.layout == DeskLayout::Strip;
            self.editor_card(Some(style_name(monitor.style, strip)), dress)
        });
        dress.into_iter().chain([size]).collect()
    }

    /// The desktop monitor's Alcor appearance on the left, text & number format on the right.
    pub(super) fn desk_text_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let alcor = self.alcor_desktop_editor_cards(window, cx);
        let font = self.font_part(window, cx);
        let text = self.editor_card(Some(label("components.editor.look.text")), vec![font]);
        let format = self.format_card(Monitor::Desktop, cx);
        (vec![alcor.appearance], vec![text, format])
    }

    /// The desktop monitor's styles, as a panel or as a strip, each as its
    /// first groups look in it, in a column `room` wide.
    pub(super) fn desk_styles(
        &mut self,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let monitor = self.held.settings.desktop_monitor.clone();
        let strip = monitor.layout == DeskLayout::Strip;
        let chosen = monitor.style;
        let choices = styles(strip)
            .iter()
            .map(|&style| Pick {
                key: style_key(style),
                name: style_name(style, strip),
                // The strip's one other look stands for three styles: the
                // one there is stays.
                on: style == chosen || (strip && !style.blocks() && !chosen.blocks()),
                patch: MonitorPatch::Desktop(DesktopMonitorPatch {
                    style: Some(style),
                    ..Default::default()
                }),
            })
            .collect();
        let frame = Frame {
            least: if strip { 300. } else { 230. },
            ..Frame::new(room, if strip { 64. } else { 112. })
        };
        let view = View::First(2, 2);
        let choices = self.editor_picks("desktopStyle", choices, &view, frame, window, cx);
        let layouts = self.monitor_segments(
            "editor-layout",
            [("panel", DeskLayout::Panel), ("strip", DeskLayout::Strip)]
                .into_iter()
                .map(|(name, layout)| {
                    (
                        label(&format!("components.desktop.layout.{name}")),
                        MonitorPatch::Desktop(DesktopMonitorPatch {
                            layout: Some(layout),
                            ..Default::default()
                        }),
                        monitor.layout == layout,
                    )
                })
                .collect(),
            cx,
        );
        self.headed(
            label("components.desktop.style.title"),
            vec![layouts],
            choices,
        )
    }

    /// The matrix's forms, each with a width of its own.
    fn columns_row(&self, monitor: &DesktopMonitor, cx: &Context<Self>) -> AnyElement {
        let forms = self.monitor_segments(
            "setting-desktopColumns",
            [
                ("brief", DeskColumns::Brief),
                ("full", DeskColumns::Full),
                ("double", DeskColumns::Double),
            ]
            .into_iter()
            .map(|(name, columns)| {
                (
                    label(&format!("components.desktop.width.{name}")),
                    MonitorPatch::Desktop(DesktopMonitorPatch {
                        columns: Some(columns),
                        ..Default::default()
                    }),
                    monitor.columns == columns,
                )
            })
            .collect(),
            cx,
        );
        self.editor_row(label("components.desktop.width.title"), None, vec![forms])
    }

    fn desk_color_row(&self, monitor: &DesktopMonitor, cx: &mut Context<Self>) -> AnyElement {
        let modes = self.monitor_segments(
            "setting-desktopColor",
            [
                (ColorMode::Monochrome, "default"),
                (ColorMode::Custom, "custom"),
            ]
            .into_iter()
            .map(|(mode, name)| {
                (
                    label(&format!("components.desktop.color.{name}")),
                    MonitorPatch::Desktop(DesktopMonitorPatch {
                        value_color_mode: Some(mode),
                        ..Default::default()
                    }),
                    monitor.value_color_mode == mode,
                )
            })
            .collect(),
            cx,
        );
        let pick = (monitor.value_color_mode == ColorMode::Custom).then(|| {
            self.color_swatch_button(
                ColorTarget::DesktopValue,
                label("components.desktop.color.pick"),
                &monitor.value_color,
                cx,
            )
        });
        self.editor_row(
            label("components.desktop.color.title"),
            Some(label("components.desktop.color.desc")),
            pick.into_iter().chain([modes]).collect(),
        )
    }

    /// A change to the desktop monitor's look: shown at once, in the editor
    /// and by the monitor, and saved.
    pub(in crate::frontend) fn desk_look(
        &mut self,
        patch: DesktopMonitorPatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_monitor(MonitorPatch::Desktop(patch), window, cx);
    }

    /// How the desktop monitor's window behaves, balanced across two columns:
    /// left = Window behavior + Presets + Toast; right = Hotkeys.
    pub(super) fn desk_window_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let monitor = &self.held.settings.desktop_monitor;
        let lock_and_through = monitor.locked && monitor.click_through;
        let title_key = "components.alcor.desk.lockAndThroughTitle";
        let title = label(title_key);
        let desc = label(if lock_and_through {
            "components.alcor.desk.lockAndThroughOnDesc"
        } else {
            "components.alcor.desk.lockAndThroughOffDesc"
        });
        let toggle = self.switch(
            "editor-desktopLockAndThrough",
            title.clone(),
            lock_and_through,
            false,
            |this, on, window, cx| {
                this.change_monitor(
                    MonitorPatch::Desktop(DesktopMonitorPatch {
                        locked: Some(on),
                        click_through: Some(on),
                        ..Default::default()
                    }),
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
        let window_card = self.editor_card(
            Some(label("components.editor.sheet.window")),
            vec![self.editor_row(title, Some(desc), vec![toggle])],
        );
        let alcor = self.alcor_desktop_editor_cards(window, cx);
        (
            vec![window_card, alcor.presets, alcor.toast],
            vec![alcor.hotkeys],
        )
    }

    /// The slider of `slide`, made once while the editor is open: moving it
    /// changes the monitor at once.
    fn editor_slider(
        &mut self,
        slide: Slide,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SliderState> {
        if let Some(slider) = self.editor.sliders.get(&slide) {
            return slider.clone();
        }
        let (least, most, step) = slide.range();
        let slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(least))
                .max(f32::from(most))
                .step(f32::from(step))
        });
        self.editor.subscriptions.push(cx.subscribe_in(
            &slider,
            window,
            move |this, _, event: &SliderEvent, window, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                let value = value.end().round() as u16;
                this.set_slide(slide, value, window, cx);
            },
        ));
        self.editor.sliders.insert(slide, slider.clone());
        slider
    }

    pub(super) fn set_slide(
        &mut self,
        slide: Slide,
        value: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = &self.held.settings.settings;
        if slide.of(settings) != value {
            let patch = slide.patch(value, settings);
            self.change_monitor(patch, window, cx);
        }
    }

    /// The row of `slide`: a slider, its value, and what puts it back.
    pub(super) fn slide_row(
        &mut self,
        slide: Slide,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = &self.held.settings.settings;
        let value = slide.of(settings);
        let usual = slide.usual(settings).unwrap_or(value);
        // A window that cannot let anything through has all its background;
        // card width slider dims when horizontal width alignment is Auto.
        let fixed = (slide == Slide::Background
            && gpui_kit::gpui::windows_opaque_window_requested())
            || (slide == Slide::BarCardWidth
                && settings.taskbar_monitor.width_mode == TaskbarWidthMode::Auto);
        let slider = self.editor_slider(slide, window, cx);
        slider.update(cx, |state, cx| {
            if (state.value().end() - f32::from(value)).abs() >= 0.5 {
                state.set_value(f32::from(value), window, cx);
            }
        });
        let desc = (slide == Slide::Background && fixed)
            .then(|| label("components.desktop.background.fixed"));
        let reset: Option<Handler> = (!fixed && value != usual).then(|| {
            Rc::new(
                move |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                    this.set_slide(slide, usual, window, cx);
                },
            ) as Handler
        });
        let written = self.slider_value(slide.written(value));
        self.slider_row(
            slide.key(),
            slide.title(),
            desc,
            &slider,
            fixed,
            None,
            written,
            reset,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Slide;
    use crate::frontend::monitors::Monitor;
    use crate::settings::{DeskStyle, Gap, Settings};

    /// Every slider of a monitor that has all of its gaps.
    fn all(settings: &Settings) -> Vec<Slide> {
        let gaps = [Monitor::Desktop, Monitor::Taskbar]
            .into_iter()
            .flat_map(|monitor| Gap::ALL.map(|gap| Slide::Gap(monitor, gap)));
        [
            Slide::Background,
            Slide::Zoom,
            Slide::Width,
            Slide::Corner,
            Slide::Opacity,
            Slide::BarOpacity,
            Slide::BarCardWidth,
        ]
        .into_iter()
        .chain(gaps)
        .filter(|slide| slide.usual(settings).is_some())
        .collect()
    }

    #[test]
    fn a_slider_sets_what_it_shows_and_nothing_else() {
        let mut plain = Settings::default();
        plain.desktop_monitor.style = DeskStyle::Tiles;
        plain.taskbar_monitor.style = crate::settings::TaskbarStyle::Labels;
        let all = all(&plain);
        // The tiles have five gaps, the labels six.
        assert_eq!(all.len(), 7 + 5 + 6);
        for &slide in &all {
            let (least, most, step) = slide.range();
            let usual = slide.usual(&plain).unwrap();
            assert_eq!(slide.of(&plain), usual);
            assert_eq!((usual - least) % step, 0);
            for value in [least, most, usual] {
                let mut settings = plain.clone();
                slide.patch(value, &plain).apply_to_held(&mut settings);
                assert_eq!(slide.of(&settings), value, "{slide:?}");
                for &other in all.iter().filter(|other| **other != slide) {
                    assert_eq!(other.of(&settings), other.of(&plain), "{other:?}");
                }
            }
        }
    }

    #[test]
    fn a_gap_put_back_follows_its_density_again() {
        let slide = Slide::Gap(Monitor::Taskbar, Gap::Groups);
        let mut settings = Settings::default();
        let usual = slide.usual(&settings).unwrap();
        slide
            .patch(usual + 5, &settings)
            .apply_to_held(&mut settings);
        assert_eq!(
            settings.taskbar_monitor.gaps.get(Gap::Groups),
            u8::try_from(usual + 5).ok()
        );
        assert_eq!(slide.usual(&settings), Some(usual));
        slide
            .patch(usual, &settings.clone())
            .apply_to_held(&mut settings);
        assert!(settings.taskbar_monitor.gaps.is_empty());
    }

    #[test]
    fn the_opacity_slider_stops_at_the_opacities_offered() {
        let (least, most, step) = Slide::BarOpacity.range();
        assert_eq!((least, most, step), (0, 100, 5));
        let stops = (least..=most)
            .step_by(usize::from(step))
            .collect::<Vec<_>>();
        assert_eq!(stops.first(), Some(&0));
        assert_eq!(stops.last(), Some(&100));
        assert_eq!(stops.len(), 21);
    }
}
