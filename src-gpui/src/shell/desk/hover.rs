//! Desktop monitor hit-spot bookkeeping for test inspection.
use crate::native_runtime::DesktopMonitorEvent;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindowVisible};

/// A group of readings in the monitor's window: its first reading's key,
/// as saved, and where it lies in the client area, physical pixels (left,
/// top, right, bottom).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spot {
    pub reading: String,
    pub rect: [i32; 4],
}

/// A group on screen: its first reading's key, and where the group and the
/// monitor's client area are, physical pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placed {
    pub reading: String,
    pub part: [i32; 4],
    pub window: [i32; 4],
}

/// Where the groups lie, as last drawn.
static SPOTS: Mutex<Vec<Spot>> = Mutex::new(Vec::new());
/// What the pointer rests on, while it stays on the window.
static HOVERED: Mutex<Option<Placed>> = Mutex::new(None);
/// The monitor's window while it exists, `HWND` as a number (0 for none).
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// A card was asked for since the last press, which sends it away.
static CARD: AtomicBool = AtomicBool::new(false);

/// The monitor's window was made.
pub(super) fn installed(hwnd: HWND) {
    WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
}

/// The monitor's window went: nothing of it is left. A window made before
/// it was gone (the monitor turned off and on at once) keeps its own.
pub(super) fn destroyed(hwnd: HWND) {
    let own = hwnd.0 as isize;
    if WINDOW
        .compare_exchange(own, 0, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    SPOTS.lock().unwrap().clear();
    *HOVERED.lock().unwrap() = None;
    CARD.store(false, Ordering::Relaxed);
}

/// Where the interface drew the groups.
#[allow(dead_code)]
pub(crate) fn set_spots(spots: Vec<Spot>) {
    let mut kept = SPOTS.lock().unwrap();
    if *kept != spots {
        *kept = spots;
    }
}

/// How many groups the pointer can rest on.
pub(crate) fn spot_count() -> usize {
    SPOTS.lock().unwrap().len()
}

/// A button went down on the window: dismiss any stale hover state.
pub(super) fn pressed() {
    *HOVERED.lock().unwrap() = None;
    if CARD.swap(false, Ordering::Relaxed) {
        super::emit(DesktopMonitorEvent::Press);
    }
}

/// What the pointer rests on, while it stays there.
pub(crate) fn hovered() -> Option<Placed> {
    HOVERED.lock().unwrap().clone()
}

/// Where the group whose first reading is `reading` is on screen, while the
/// monitor shows it.
pub(crate) fn spot(reading: &str) -> Option<Placed> {
    let hwnd = window()?;
    let spot = SPOTS
        .lock()
        .unwrap()
        .iter()
        .find(|spot| spot.reading == reading)
        .cloned()?;
    Some(placed(hwnd, &spot))
}

/// The monitor's client area on screen, physical pixels, while it shows.
pub(crate) fn shown_rect() -> Option<[i32; 4]> {
    let hwnd = window()?;
    unsafe { IsWindowVisible(hwnd) }
        .as_bool()
        .then(|| client_rect(hwnd))
}

fn window() -> Option<HWND> {
    let value = WINDOW.load(Ordering::Relaxed);
    (value != 0).then_some(HWND(value as *mut _))
}

fn placed(hwnd: HWND, spot: &Spot) -> Placed {
    let window = client_rect(hwnd);
    let [left, top, right, bottom] = spot.rect;
    Placed {
        reading: spot.reading.clone(),
        part: [
            window[0] + left,
            window[1] + top,
            window[0] + right,
            window[1] + bottom,
        ],
        window,
    }
}

/// The client area on screen, physical pixels.
fn client_rect(hwnd: HWND) -> [i32; 4] {
    let origin = super::client_origin(hwnd);
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    [
        origin.x,
        origin.y,
        origin.x + client.right,
        origin.y + client.bottom,
    ]
}
