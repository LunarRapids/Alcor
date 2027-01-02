//! Host integration for the per-account administrator startup grant
//! (`alcor_service::admin`).
use crate::native_runtime::Host;
use alcor_service::AdminError;
use std::sync::{Mutex, OnceLock};

static START_ARGS: OnceLock<Vec<String>> = OnceLock::new();
static DEFERRED: Mutex<Option<bool>> = Mutex::new(None);
static FAILURE: OnceLock<AdminError> = OnceLock::new();

/// Before single-instance ownership and before any window: relaunches through
/// the grant when it is enabled. Returns whether this process should end.
pub fn route(id: &str, args: &[String]) -> bool {
    let _ = START_ARGS.set(args.to_vec());
    if !alcor_service::admin::supported() {
        return false;
    }
    if args.iter().any(|a| a == alcor_service::admin::FALLBACK) {
        let _ = FAILURE.set(AdminError::Fallback);
        return false;
    }
    if args
        .iter()
        .any(|a| a == alcor_service::admin::STANDARD_ONCE)
    {
        return false;
    }
    if alcor_core::privilege::is_elevated() || !alcor_service::admin::enabled(id) {
        return false;
    }
    match alcor_service::admin::prepare(id, args, true).and_then(|p| p.commit()) {
        Ok(()) => true,
        Err(error) => {
            let _ = FAILURE.set(AdminError::Service { issue: error });
            false
        }
    }
}

/// Once per process, off the window's thread: when an installer running as
/// another account moved this account's administrator startup folder, its
/// shortcuts and sign-in entry follow the launcher there
/// (`alcor_service::admin::follow_layout`).
#[allow(dead_code)]
pub fn follow_layout_once(id: &str, elevated: bool) {
    static CHECKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if CHECKED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let id = id.to_owned();
    let admin_supported = alcor_service::admin::supported();
    if !admin_supported && !elevated {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("alcor-admin-layout".into())
        .spawn(move || {
            alcor_core::qos::apply_background_eco_qos();
            if admin_supported {
                alcor_service::admin::follow_layout(&id);
                alcor_service::admin::follow_portable_upgrade(&id);
            }
            if elevated && alcor_service::taskmgr::follow_upgrade_in_place() {
                log::info!("task manager replacement interface copy synced in place");
            }
        });
    if let Err(error) = spawned {
        alcor_core::diagnostics::warn(
            "administrator shortcut move thread",
            alcor_core::diagnostics::io(&error),
        );
    }
}

/// The interface shows its first data: the start that got here succeeded.
pub fn painted() {
    if let Some(args) = START_ARGS.get() {
        alcor_service::admin::acknowledge(args);
    }
}

pub fn status(app: &Host) -> alcor_service::admin::Status {
    let mut status = alcor_service::admin::status(&app.config().identifier);
    if status.enabled && status.error.is_none() {
        status.error = FAILURE.get().cloned();
    }
    status
}

/// Turns the administrator start on or off. Unless `defer`red to the next
/// `apply_mode`, the switch restarts Alcor at once with the new privileges.
pub fn set_mode(
    app: &Host,
    enabled: bool,
    defer: bool,
    repair: Option<bool>,
) -> Result<alcor_service::admin::Status, String> {
    let id = &app.config().identifier;
    let old_source = alcor_service::admin::source(id);
    let restart = enabled
        || alcor_service::admin::can_drop_elevation()
            .map_err(|issue| crate::errors::format_service_issue(&issue))?;
    let pending = if !enabled && restart && !defer {
        Some(alcor_service::admin::prepare(id, &restart_args(app), false))
    } else {
        None
    };
    let current = alcor_service::admin::status(id);
    let mut status = if enabled && current.ready && !repair.unwrap_or(false) {
        current
    } else {
        alcor_service::admin::manage(id, enabled)
            .map_err(|error| crate::errors::format_admin_error(&error))?
    };
    if status.enabled != enabled || (enabled && !status.ready) {
        return Err(status
            .error
            .as_ref()
            .map(crate::errors::format_admin_error)
            .unwrap_or_else(|| alcor_core::tr!("admin.notReady")));
    }
    // Keep the existing Startup Apps toggle; only its target follows the policy.
    crate::autostart::follow_admin(app, old_source.as_deref());
    if defer {
        *DEFERRED.lock().unwrap() = Some(enabled);
    } else if restart {
        let prepared = match pending {
            Some(prepared) => prepared,
            None => alcor_service::admin::prepare(id, &restart_args(app), enabled),
        };
        if let Err(error) = prepared.and_then(|prepared| prepared.commit()) {
            if enabled {
                return Err(crate::errors::format_service_issue(&error));
            }
            // Revocation remains effective when a damaged runtime prevents
            // preparing a standard-user window. Keep this window available.
            status.error = Some(AdminError::RevokedRestartFailed);
            alcor_core::diagnostics::warn(
                "administrator grant revoked; standard restart failed",
                error.diagnostic(),
            );
            return Ok(status);
        }
        app.exit(0);
    }
    Ok(status)
}

/// A restart keeps a hidden window hidden.
fn restart_args(app: &Host) -> Vec<String> {
    let hidden = app
        .get_window("main")
        .is_some_and(|w| !w.is_visible().unwrap_or(false));
    if hidden {
        vec!["--hidden".into()]
    } else {
        Vec::new()
    }
}

/// Applies a change `set_mode` deferred (onboarding finishes first).
pub fn apply_mode(app: &Host) -> Result<(), String> {
    let desired = DEFERRED.lock().unwrap().take();
    if let Some(enabled) = desired
        && (enabled
            || alcor_service::admin::can_drop_elevation()
                .map_err(|issue| crate::errors::format_service_issue(&issue))?)
    {
        alcor_service::admin::prepare(&app.config().identifier, &restart_args(app), enabled)
            .map_err(|issue| crate::errors::format_service_issue(&issue))?
            .commit()
            .map_err(|issue| crate::errors::format_service_issue(&issue))?;
        app.exit(0);
    }
    Ok(())
}
