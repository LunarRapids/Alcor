use super::*;
use alcor_core::monitors::TaskbarStyle;
use alcor_view_logic::taskbar_layout::Cell;

thread_local! {
    static RESIZES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

unsafe extern "system" fn button_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGING {
        let position = unsafe { &mut *(l.0 as *mut WINDOWPOS) };
        if !position.flags.contains(SWP_NOSIZE) {
            RESIZES.set(RESIZES.get() + 1);
            let minimum = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as i32;
            position.cx = position.cx.max(minimum);
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn window(class: PCWSTR, parent: Option<HWND>, [x, y, width, height]: [i32; 4]) -> HWND {
    unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class,
            PCWSTR::null(),
            if parent.is_some() { WS_CHILD } else { WS_POPUP },
            x,
            y,
            width,
            height,
            parent,
            None,
            Some(instance()),
            None,
        )
    }
    .unwrap()
}

/// A hidden secondary taskbar owned by this test's thread. Refresh the worker
/// directly on it so no test window can attach to Explorer.
struct Fixture {
    host: HWND,
    buttons: HWND,
    worker: Worker,
    axis: usize,
    scale: f32,
    initial_buttons: i32,
}

impl Fixture {
    fn px(&self, logical: f32) -> i32 {
        (logical * self.scale).round() as i32
    }

    fn new(vertical: bool) -> Self {
        let root = w!("AlcorTestClassicTaskbar");
        let strip = w!("WorkerW");
        let buttons = w!("MSTaskListWClass");
        for class in [root, strip] {
            register(class, Some(stand_in_procedure), None);
        }
        register(buttons, Some(button_proc), None);
        register(WINDOW_CLASS, Some(window_procedure), None);
        let host = window(root, None, [0, 0, 48, 48]);
        let scale = unsafe { GetDpiForWindow(host) }.max(96) as f32 / 96.;
        let px = |logical: f32| (logical * scale).round() as i32;
        let thick = px(48.);
        let along = |start, length| {
            if vertical {
                [0, start, thick, length]
            } else {
                [start, 0, length, thick]
            }
        };
        let length = px(if vertical { 700. } else { 980. });
        let [_, _, host_w, host_h] = along(0, length);
        unsafe {
            SetWindowPos(
                host,
                None,
                0,
                0,
                host_w,
                host_h,
                SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .unwrap();
        }
        let clock = if vertical { 72. } else { 160. };
        let end = length - px(clock);
        let initial_buttons = px(196.);
        let strip = window(strip, Some(host), along(0, end));
        let buttons = window(buttons, Some(strip), along(end - initial_buttons, initial_buttons));
        let groups = (0..6)
            .map(|i| Group {
                cells: vec![Cell {
                    label: format!("CPU{i}"),
                    key: format!("core{i}"),
                    value: "60%".into(),
                    widest: "100%".into(),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .collect();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                place: TaskbarPlace::Tray,
                offsets: TaskbarOffsets::default(),
                look: Look {
                    style: TaskbarStyle::Curves,
                    ..Default::default()
                },
                display: String::new(),
                font: String::new(),
                groups: Arc::new(groups),
                format: Default::default(),
                revision: 1,
                closed: false,
                seek: false,
            }),
            control: AtomicIsize::new(0),
            done: (Mutex::new(false), Condvar::new()),
            test_hover: Mutex::new(None),
        });
        let mut worker = Worker::new(shared, host, true);
        worker.host = Some(Host {
            window: host,
            stand_in: false,
            wanted: String::new(),
            fallback: false,
            primary: false,
            changes: 0,
        });
        Self {
            host,
            buttons,
            worker,
            axis: usize::from(vertical),
            scale,
            initial_buttons,
        }
    }

    fn refresh(&mut self) {
        let state = self.worker.shared.state.lock().unwrap().clone();
        self.worker.refresh_on(
            self.host,
            &state,
            Instant::now(),
            alcor_core::i18n::locale().tag(),
        );
    }

    fn button_length(&self) -> i32 {
        let r = rect_of(self.buttons).unwrap();
        r[self.axis + 2] - r[self.axis]
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.worker.detach();
        unsafe {
            let _ = DestroyWindow(self.host);
        }
    }
}

#[test]
fn classic_bar_fits_whole_readings_and_restores_after_translation_on_either_axis() {
    for vertical in [false, true] {
        let mut bar = Fixture::new(vertical);
        bar.refresh();
        let monitor = rect_of(bar.worker.window.unwrap()).unwrap();
        let buttons = rect_of(bar.buttons).unwrap();
        assert!(buttons[bar.axis + 2] < monitor[bar.axis]);
        assert!((1..6).contains(&bar.worker.layout.tiles.len()));
        let narrowed = bar.button_length();
        assert!((1..bar.initial_buttons).contains(&narrowed));

        unsafe {
            SetWindowPos(
                bar.host,
                None,
                30,
                30,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .unwrap();
        }
        bar.refresh();
        assert_eq!(bar.button_length(), narrowed);
        bar.worker.detach();
        assert_eq!(bar.button_length(), bar.initial_buttons);
    }
}

#[test]
fn classic_bar_remembers_the_minimum_and_refits_when_the_shell_changes_the_band() {
    let mut bar = Fixture::new(false);
    let min_w = bar.px(160.);
    let wide_w = bar.px(420.);
    let mid_w = bar.px(300.);
    let thick = bar.px(48.);
    unsafe { SetWindowLongPtrW(bar.buttons, GWLP_USERDATA, min_w as isize) };
    bar.refresh();
    assert!(bar.worker.window.is_none());
    assert_eq!(bar.button_length(), bar.initial_buttons);
    let attempts = RESIZES.get();
    for _ in 0..3 {
        bar.refresh();
    }
    assert_eq!(RESIZES.get(), attempts);

    let band = unsafe { GetParent(bar.buttons) }.unwrap();
    let end = rect_of(band).unwrap()[2] - rect_of(band).unwrap()[0];
    unsafe {
        SetWindowPos(
            bar.buttons,
            None,
            end - wide_w,
            0,
            wide_w,
            thick,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .unwrap();
    }
    bar.refresh();
    assert!(bar.worker.window.is_some());
    assert!((min_w..wide_w).contains(&bar.button_length()));
    let attempts = RESIZES.get();
    bar.refresh();
    assert_eq!(RESIZES.get(), attempts);
    bar.worker.detach();
    assert_eq!(bar.button_length(), wide_w);

    bar.refresh();
    unsafe {
        SetWindowPos(
            bar.buttons,
            None,
            0,
            0,
            mid_w,
            thick,
            SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .unwrap();
    }
    bar.worker.detach();
    assert_eq!(bar.button_length(), mid_w);
}

#[test]
fn classic_bar_takes_the_space_before_a_centred_start_button_without_narrowing() {
    let mut bar = Fixture::new(false);
    bar.worker.shared.state.lock().unwrap().place = TaskbarPlace::Start;
    register(START_CLASS, Some(stand_in_procedure), None);
    let start_x = bar.px(400.);
    let start = window(START_CLASS, Some(bar.host), [start_x, 0, bar.px(45.), bar.px(48.)]);
    let move_start = |x| unsafe {
        SetWindowPos(
            start,
            None,
            x,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .unwrap();
    };
    let before_start = |bar: &Fixture| {
        let monitor = rect_of(bar.worker.window.unwrap()).unwrap();
        monitor[0] > rect_of(bar.host).unwrap()[0] && monitor[2] < rect_of(start).unwrap()[0]
    };
    bar.refresh();
    assert!(before_start(&bar));
    assert_eq!(bar.button_length(), bar.initial_buttons);

    // The start button at the taskbar's start: by the tray, in room the
    // buttons give up.
    move_start(0);
    bar.refresh();
    let monitor = rect_of(bar.worker.window.unwrap()).unwrap();
    assert!(rect_of(bar.buttons).unwrap()[2] < monitor[0]);
    assert!(bar.button_length() < bar.initial_buttons);

    // Centred again: before it, the buttons given their length back.
    move_start(start_x);
    bar.refresh();
    assert!(before_start(&bar));
    assert_eq!(bar.button_length(), bar.initial_buttons);
}

#[test]
fn classic_bar_follows_the_tray_and_restores_within_the_strip() {
    let mut bar = Fixture::new(false);
    let strip = unsafe { GetParent(bar.buttons) }.unwrap();
    let end = rect_of(strip).unwrap()[2] - rect_of(bar.host).unwrap()[0];
    register(TRAY_CLASS, Some(stand_in_procedure), None);
    let tray = window(
        TRAY_CLASS,
        Some(bar.host),
        [end - bar.px(36.), 0, bar.px(84.), bar.px(48.)],
    );
    bar.refresh();
    let right = rect_of(bar.worker.window.unwrap()).unwrap()[2];
    assert!(right < rect_of(tray).unwrap()[0]);

    let shift = bar.px(36.) - bar.px(12.);
    unsafe {
        SetWindowPos(
            tray,
            None,
            end - bar.px(12.),
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .unwrap();
    }
    bar.refresh();
    assert_eq!(rect_of(bar.worker.window.unwrap()).unwrap()[2], right + shift);

    // Explorer gives the buttons a new width that extends past their strip.
    unsafe {
        SetWindowPos(
            bar.buttons,
            None,
            0,
            0,
            bar.px(220.),
            bar.px(48.),
            SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .unwrap();
    }
    bar.refresh();
    bar.worker.detach();
    assert_eq!(rect_of(bar.buttons).unwrap()[2], rect_of(strip).unwrap()[2]);
}

#[test]
fn classic_bar_keeps_the_offset_from_the_tray_and_stops_where_the_room_ends() {
    let mut bar = Fixture::new(false);
    bar.refresh();
    let monitor = rect_of(bar.worker.window.unwrap()).unwrap();
    bar.worker.shared.state.lock().unwrap().offsets = TaskbarOffsets { tray: 20, start: 0 };
    bar.refresh();
    let moved = rect_of(bar.worker.window.unwrap()).unwrap();
    assert_eq!(moved[2], monitor[2] - bar.px(20.));
    assert!(rect_of(bar.buttons).unwrap()[2] < moved[0]);
    // Past the room, the monitor stops at its end with a reading.
    bar.worker.shared.state.lock().unwrap().offsets.tray = 4000;
    bar.refresh();
    let far = rect_of(bar.worker.window.unwrap()).unwrap();
    assert!(far[2] < moved[2]);
    assert_eq!(bar.worker.layout.tiles.len(), 1);
    assert!(!bar.worker.layout.cut.is_empty());
    assert!(rect_of(bar.buttons).unwrap()[2] < far[0]);
    bar.worker.detach();
    assert_eq!(bar.button_length(), bar.initial_buttons);
}
