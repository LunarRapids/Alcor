use alcor_core::qos::is_fullscreen_active;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, VK_CAPITAL, VK_CONTROL, VK_INSERT, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_MENU, VK_NUMLOCK, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SCROLL,
    VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, MSG, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
    WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockKeyKind {
    CapsLock,
    NumLock,
    ScrollLock,
    Insert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockKeyEvent {
    pub key: LockKeyKind,
    pub is_on: bool,
}

/// Low-level keyboard hotkey definition (works reliably even inside fullscreen/DirectInput games
/// where Win32 `RegisterHotKey` / `WM_HOTKEY` can be swallowed or blocked).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LlHotkey {
    pub id: i32,
    /// Bitmask matching Win32 RegisterHotKey modifiers:
    /// 0x01 = Alt, 0x02 = Ctrl, 0x04 = Shift, 0x08 = Win.
    pub mods: u32,
    pub vk: u16,
    /// When `true`, both the matched key-down (plus repeats) and its paired key-up are
    /// swallowed by the LL hook so the target app/game never sees an orphaned `F10` / `Alt`
    /// key-up that could trigger `SC_KEYMENU` or freeze keyboard focus.
    pub consume: bool,
}

pub type LockKeyCallback = Arc<dyn Fn(LockKeyEvent) + Send + Sync>;
pub type HotkeyCallback = Arc<dyn Fn(i32) + Send + Sync>;

struct HookState {
    callback: LockKeyCallback,
    on_hotkey: HotkeyCallback,
    enabled: Arc<AtomicBool>,
    suppress_fullscreen: Arc<AtomicBool>,
    insert_on: AtomicBool,
    hotkeys: parking_lot::Mutex<Vec<LlHotkey>>,
    held_vks: parking_lot::Mutex<[bool; 256]>,
    suppressed_vks: parking_lot::Mutex<[bool; 256]>,
}

static HOOK_STATE: parking_lot::Mutex<Option<Arc<HookState>>> = parking_lot::Mutex::new(None);
/// Number of currently suppressed non-modifier keys awaiting their matching key-up.
static SUPPRESSED_COUNT: AtomicU32 = AtomicU32::new(0);
/// Lock-free 256-bit bitmap of currently registered hotkey virtual keys so normal typing
/// and hardware volume/media keys bypass ALL mutexes and `GetAsyncKeyState` syscalls!
static HOTKEY_VK_MASK: [AtomicU64; 4] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

#[inline]
fn is_registered_hotkey_vk(vk: u16) -> bool {
    let idx = (vk as usize) >> 6;
    if idx >= 4 {
        return false;
    }
    let bit = 1u64 << (vk & 63);
    (HOTKEY_VK_MASK[idx].load(Ordering::Relaxed) & bit) != 0
}

#[inline]
fn is_lock_key_vk(vk: u16) -> bool {
    vk == VK_CAPITAL.0 || vk == VK_NUMLOCK.0 || vk == VK_SCROLL.0 || vk == VK_INSERT.0
}

fn update_hotkey_vk_mask(list: &[LlHotkey]) {
    let mut bits = [0u64; 4];
    for hk in list {
        let idx = (hk.vk as usize) >> 6;
        if idx < 4 {
            bits[idx] |= 1u64 << (hk.vk & 63);
        }
    }
    for i in 0..4 {
        HOTKEY_VK_MASK[i].store(bits[i], Ordering::Release);
    }
}

pub struct LockKeysHook {
    thread_id: AtomicU32,
    join: Option<std::thread::JoinHandle<()>>,
}

unsafe impl Send for LockKeysHook {}
unsafe impl Sync for LockKeysHook {}

impl LockKeysHook {
    /// Installs `WH_KEYBOARD_LL` on a dedicated high-priority Win32 hook thread
    /// whose pure message pump never stalls behind UI rendering or file dialogs,
    /// preventing Windows from silently unhooking it (`LowLevelHooksTimeout`).
    pub fn install(
        enabled: Arc<AtomicBool>,
        suppress_fullscreen: Arc<AtomicBool>,
        callback: LockKeyCallback,
        on_hotkey: HotkeyCallback,
    ) -> anyhow::Result<Self> {
        let state = Arc::new(HookState {
            callback,
            on_hotkey,
            enabled,
            suppress_fullscreen,
            insert_on: AtomicBool::new(false),
            hotkeys: parking_lot::Mutex::new(Vec::new()),
            held_vks: parking_lot::Mutex::new([false; 256]),
            suppressed_vks: parking_lot::Mutex::new([false; 256]),
        });
        *HOOK_STATE.lock() = Some(state);

        let (tx, rx) = mpsc::sync_channel::<Result<u32, String>>(1);
        let join = std::thread::Builder::new()
            .name("alcor-ll-hook".into())
            .spawn(move || {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                }
                let tid = unsafe { GetCurrentThreadId() };
                let hhook: HHOOK = match unsafe {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0)
                } {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = tx.send(Err(format!("SetWindowsHookExW failed: {e}")));
                        return;
                    }
                };
                let _ = tx.send(Ok(tid));
                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let _ = UnhookWindowsHookEx(hhook);
                }
            })?;

        match rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id: AtomicU32::new(thread_id),
                join: Some(join),
            }),
            Ok(Err(err)) => {
                *HOOK_STATE.lock() = None;
                let _ = join.join();
                anyhow::bail!("{err}")
            }
            Err(_) => {
                *HOOK_STATE.lock() = None;
                let _ = join.join();
                anyhow::bail!("alcor-ll-hook thread terminated unexpectedly")
            }
        }
    }

    pub fn set_hotkeys(&self, list: Vec<LlHotkey>) {
        update_hotkey_vk_mask(&list);
        if let Some(state) = HOOK_STATE.lock().as_ref() {
            *state.hotkeys.lock() = list;
        }
    }
}

impl Drop for LockKeysHook {
    fn drop(&mut self) {
        let tid = self.thread_id.swap(0, Ordering::AcqRel);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        *HOOK_STATE.lock() = None;
        SUPPRESSED_COUNT.store(0, Ordering::Release);
        update_hotkey_vk_mask(&[]);
    }
}

#[inline]
unsafe fn current_modifier_mask(held: &[bool; 256]) -> u32 {
    let mut m = 0u32;
    let is_down = |vk: u16| -> bool {
        held.get(vk as usize).copied().unwrap_or(false)
            || (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
    };
    if is_down(VK_MENU.0) || is_down(VK_LMENU.0) || is_down(VK_RMENU.0) {
        m |= 0x01; // MOD_ALT
    }
    if is_down(VK_CONTROL.0) || is_down(VK_LCONTROL.0) || is_down(VK_RCONTROL.0) {
        m |= 0x02; // MOD_CONTROL
    }
    if is_down(VK_SHIFT.0) || is_down(VK_LSHIFT.0) || is_down(VK_RSHIFT.0) {
        m |= 0x04; // MOD_SHIFT
    }
    if is_down(VK_LWIN.0) || is_down(VK_RWIN.0) {
        m |= 0x08; // MOD_WIN
    }
    m
}

#[inline]
fn is_modifier_vk(vk: u16) -> bool {
    matches!(
        vk,
        x if x == VK_CONTROL.0
            || x == VK_LCONTROL.0
            || x == VK_RCONTROL.0
            || x == VK_MENU.0
            || x == VK_LMENU.0
            || x == VK_RMENU.0
            || x == VK_SHIFT.0
            || x == VK_LSHIFT.0
            || x == VK_RSHIFT.0
            || x == VK_LWIN.0
            || x == VK_RWIN.0
    )
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let msg = wparam.0 as u32;
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let vk = kb.vkCode as u16;
            // Zero-overhead pass-through for hardware Volume / Media / Browser / Launch keys
            // (0xA6..=0xB7, including VK_VOLUME_MUTE/DOWN/UP) and any non-modifier, non-lock,
            // non-hotkey keystroke: zero mutex locks, zero GetAsyncKeyState syscalls.
            let has_suppressed = SUPPRESSED_COUNT.load(Ordering::Relaxed) != 0;
            if (0xA6..=0xB7).contains(&vk)
                || (!has_suppressed
                    && !is_modifier_vk(vk)
                    && !is_lock_key_vk(vk)
                    && !is_registered_hotkey_vk(vk))
            {
                return CallNextHookEx(None, code, wparam, lparam);
            }
            if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                let mut consume_up = false;
                if (vk as usize) < 256 {
                    if let Some(state) = HOOK_STATE.lock().as_ref() {
                        let mut held = state.held_vks.lock();
                        held[vk as usize] = false;
                        // Clear paired generic modifier bit when either side releases
                        if vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 {
                            held[VK_CONTROL.0 as usize] = false;
                        } else if vk == VK_LMENU.0 || vk == VK_RMENU.0 {
                            held[VK_MENU.0 as usize] = false;
                        } else if vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0 {
                            held[VK_SHIFT.0 as usize] = false;
                        }
                        drop(held);
                        if has_suppressed {
                            let mut sup = state.suppressed_vks.lock();
                            if sup[vk as usize] {
                                sup[vk as usize] = false;
                                let _ = SUPPRESSED_COUNT.try_update(
                                    Ordering::AcqRel,
                                    Ordering::Relaxed,
                                    |c| Some(c.saturating_sub(1)),
                                );
                                consume_up = true;
                            }
                        }
                    }
                }
                if consume_up {
                    return LRESULT(1);
                }
            } else if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                if let Some(state) = HOOK_STATE.lock().clone() {
                    // 1. Check fullscreen-safe global Alcor hotkeys (with MOD_NOREPEAT semantics)
                    let (is_repeat, mod_mask) = {
                        let mut held = state.held_vks.lock();
                        // Sync modifier slots with OS async state to prevent stale UAC-boundary latches
                        for &mv in &[
                            VK_CONTROL.0,
                            VK_LCONTROL.0,
                            VK_RCONTROL.0,
                            VK_MENU.0,
                            VK_LMENU.0,
                            VK_RMENU.0,
                            VK_SHIFT.0,
                            VK_LSHIFT.0,
                            VK_RSHIFT.0,
                            VK_LWIN.0,
                            VK_RWIN.0,
                        ] {
                            if held[mv as usize]
                                && (GetAsyncKeyState(mv as i32) as u16 & 0x8000) == 0
                            {
                                held[mv as usize] = false;
                            }
                        }
                        let prev = if (vk as usize) < 256 {
                            let p = held[vk as usize];
                            held[vk as usize] = true;
                            p
                        } else {
                            false
                        };
                        let mask = if !is_modifier_vk(vk) {
                            current_modifier_mask(&held)
                        } else {
                            0
                        };
                        (prev, mask)
                    };
                    if !is_modifier_vk(vk) {
                        let mut should_consume = false;
                        if !is_repeat {
                            let matched = {
                                let hks = state.hotkeys.lock();
                                hks.iter()
                                    .find(|hk| hk.vk == vk && mod_mask == hk.mods)
                                    .map(|hk| (hk.id, hk.consume))
                            };
                            if let Some((id, consume)) = matched {
                                (state.on_hotkey)(id);
                                if consume && (vk as usize) < 256 {
                                    let mut sup = state.suppressed_vks.lock();
                                    if !sup[vk as usize] {
                                        sup[vk as usize] = true;
                                        SUPPRESSED_COUNT.fetch_add(1, Ordering::AcqRel);
                                    }
                                    should_consume = true;
                                }
                            }
                        } else if has_suppressed
                            && (vk as usize) < 256
                            && state.suppressed_vks.lock()[vk as usize]
                        {
                            should_consume = true;
                        }
                        if should_consume {
                            return LRESULT(1);
                        }
                    }

                    // 2. Check Lock Keys popup (ignore key repeats and modifier combos like Ctrl+Insert / Shift+Insert)
                    let kind = if !is_repeat && mod_mask == 0 {
                        match vk {
                            x if x == VK_CAPITAL.0 => Some(LockKeyKind::CapsLock),
                            x if x == VK_NUMLOCK.0 => Some(LockKeyKind::NumLock),
                            x if x == VK_SCROLL.0 => Some(LockKeyKind::ScrollLock),
                            x if x == VK_INSERT.0 => Some(LockKeyKind::Insert),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(key) = kind {
                        if state.enabled.load(Ordering::Acquire)
                            && (!state.suppress_fullscreen.load(Ordering::Acquire)
                                || !is_fullscreen_active())
                        {
                            let is_on = match key {
                                LockKeyKind::CapsLock => {
                                    (GetKeyState(VK_CAPITAL.0 as i32) & 1) == 0
                                }
                                LockKeyKind::NumLock => (GetKeyState(VK_NUMLOCK.0 as i32) & 1) == 0,
                                LockKeyKind::ScrollLock => {
                                    (GetKeyState(VK_SCROLL.0 as i32) & 1) == 0
                                }
                                LockKeyKind::Insert => {
                                    !state.insert_on.fetch_xor(true, Ordering::AcqRel)
                                }
                            };
                            // Non-blocking PostMessageW inside callback: zero thread-spawn overhead!
                            (state.callback)(LockKeyEvent { key, is_on });
                        }
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}
