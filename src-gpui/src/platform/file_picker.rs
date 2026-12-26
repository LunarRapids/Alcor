//! Save/open dialogs: CSV, presets, configuration backup, diagnostic archives,
//! and paths chosen from Alcor settings or modals.
//!
//! Normally the main window owns a dialog and stays disabled until it closes.
//! An elevated dialog must never disable the main HWND or link its thread's
//! input queue to the shell's modal loop: a hidden topmost window on the
//! dialog's own thread owns it instead, keeping the dialog above a maximized
//! main window without freezing Alcor.

use gpui_kit::Window;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, Win32WindowHandle, WindowHandle,
};
use std::{num::NonZeroIsize, path::PathBuf};
use windows::{
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
    core::w,
};

/// What a single-path dialog asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    /// Where to save a file.
    Save,
    /// A file to open.
    File,
    /// A folder.
    Folder,
}

/// The owner of an elevated dialog. It is created, used and destroyed on
/// the file dialog's own thread.
struct Owner(HWND);

impl Owner {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: STATIC is a system class. The popup is never shown.
        unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .map(Self)
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: The owner lives on this thread for the entire modal loop.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// A window handle lent to a dialog as its owner, while the window lives.
struct Lent(NonZeroIsize);

impl HasWindowHandle for Lent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: The lender keeps the window alive while the dialog shows.
        Ok(unsafe { WindowHandle::borrow_raw(Win32WindowHandle::new(self.0).into()) })
    }
}

impl HasDisplayHandle for Lent {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

/// The window that owns a dialog: the main window's handle (`main`, 0 for
/// none) normally; elevated, `own`, the dialog thread's own window, or none
/// when that could not be made, never the main window.
fn owner_of(main: isize, elevated: bool, own: Option<isize>) -> Option<NonZeroIsize> {
    NonZeroIsize::new(if elevated { own.unwrap_or(0) } else { main })
}

fn with_owner<T>(
    dialog: rfd::FileDialog,
    main: isize,
    elevated: bool,
    run: impl FnOnce(rfd::FileDialog) -> T,
) -> T {
    let own = if elevated {
        Owner::new()
            .inspect_err(|err| {
                alcor_core::diagnostics::warn(
                    "file dialog owner",
                    alcor_core::diagnostics::code(err.code().0 as u32),
                );
            })
            .ok()
    } else {
        None
    };
    let dialog = match owner_of(main, elevated, own.as_ref().map(|own| own.0.0 as isize)) {
        Some(owner) => dialog.set_parent(&Lent(owner)),
        None => dialog,
    };
    let out = run(dialog);
    drop(own);
    out
}

/// Shows `dialog` on this thread and waits for the answer, owned as the
/// module describes; `main` is the main window's handle, 0 for none.
pub(crate) fn show(
    dialog: rfd::FileDialog,
    main: isize,
    elevated: bool,
    pick: Pick,
) -> Option<PathBuf> {
    with_owner(dialog, main, elevated, |dialog| match pick {
        Pick::Save => dialog.save_file(),
        Pick::File => dialog.pick_file(),
        Pick::Folder => dialog.pick_folder(),
    })
}

/// Multi-file variant of [`show`] for selecting one or more executables.
pub(crate) fn show_files(
    dialog: rfd::FileDialog,
    main: isize,
    elevated: bool,
) -> Option<Vec<PathBuf>> {
    with_owner(dialog, main, elevated, rfd::FileDialog::pick_files)
}

/// Shows `dialog` for `window` on a dedicated STA thread; the receiver gets
/// the chosen path or `None` on cancel.
pub(crate) fn start(
    window: &Window,
    elevated: bool,
    dialog: rfd::FileDialog,
    pick: Pick,
) -> std::io::Result<smol::channel::Receiver<Option<PathBuf>>> {
    let main = crate::shell::hwnd_of(window).0 as isize;
    let (tx, rx) = smol::channel::bounded(1);
    std::thread::Builder::new()
        .name("alcor-file-picker".into())
        .spawn(move || {
            let _ = tx.send_blocking(show(dialog, main, elevated, pick));
        })?;
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::owner_of;
    use std::num::NonZeroIsize;

    #[test]
    fn an_elevated_dialog_is_never_owned_by_the_main_window() {
        let id = |value| NonZeroIsize::new(value);
        assert_eq!(owner_of(10, false, None), id(10));
        assert_eq!(owner_of(0, false, None), None);
        assert_eq!(owner_of(10, true, Some(20)), id(20));
        assert_eq!(owner_of(10, true, None), None);
    }
}
