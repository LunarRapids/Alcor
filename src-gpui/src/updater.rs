//! In-app updates from GitHub Releases.
#![cfg_attr(feature = "offline", allow(dead_code))]
//!
//! A background thread checks a minute after start and then daily. An update
//! is downloaded right away but installed only when the user asks, because
//! installing exits Alcor. Each channel has a manifest attached to the latest
//! stable release (`latest.json`, `beta.json`, written by the release
//! workflow), fetched from GitHub, the official mirror, or a GitHub proxy. The
//! installer must carry a signature from the key in resources/app.json that also
//! covers its version (the trusted comment's `version:`), so a proxy can
//! withhold an update but not alter or downgrade one. Builds that list
//! post-quantum keys also check the ML-DSA signature beside it
//! (update_signature.rs). The release notes the update dialog shows are signed
//! the same way; notes that fail the check are not shown.
//!
//! A downloaded installer is kept in the app's local data folder together
//! with what the dialog shows about it, so it survives a restart. It is
//! checked again when Alcor starts and right before it runs, and removed once
//! its version is installed.

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::native_runtime::{Host, HostEvent, Url};
use crate::update_signature::{SIGNATURE, Signatures, TrustedKeys, verify_update};
use crate::update_state::{Inner, Ready};
pub use crate::update_state::{InstallError, ReleaseEntry, UpdatePhase, UpdateStatus, Updates};
use crate::update_transport::{Error, Update};
use alcor_core::tr;
use alcor_update_signature::{Arch, Artifact};
use serde::{Deserialize, Serialize};

use crate::settings::{UpdateChannel, UpdateRoute};

/// The upstream repository for Alcor Releases.
pub(crate) const REPO: &str = "https://github.com/LunarRapids/Alcor";
const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/LunarRapids/Alcor/releases?per_page=10";
const OFFICIAL_FEEDS: &str = "https://update.alcortask.com";
const OFFICIAL_DOWNLOADS: &str = "https://dl.alcortask.com";
/// Public GitHub proxies that served release downloads byte for byte when
/// they were picked (2026-10). They come and go; users can enter their own.
pub use alcor_app::config::PROXY_PRESETS;
/// Passed to the app the installer relaunches.
pub const UPDATED_ARG: &str = "--updated";
/// Internal mode passed to the extracted portable binary so it can wait for the
/// previous process to exit, replace `alcor.exe`, and relaunch without invoking
/// `cmd.exe`, `tasklist`, or `findstr`.
const APPLY_PORTABLE_UPDATE_ARG: &str = "--alcor-apply-update";
/// Left by an update started while the window was hidden: the relaunched app
/// stays in the tray.
const RELAUNCH_HIDDEN: &str = "relaunch-hidden";
/// The kept installer and what is known about it, in the app's local data folder.
const UPDATES_DIR: &str = "updates";
const PENDING: &str = "pending.json";

const FIRST_CHECK: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(3600);
const CHECK_EVERY_MS: i64 = 24 * 3600 * 1000;
const RETRY_AFTER_MS: i64 = 6 * 3600 * 1000;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// Bounds on the release notes a manifest may carry.
const MAX_NOTES_BYTES: usize = 512 * 1024;
const MAX_RELEASES: usize = 50;

/// Release notes as a manifest carries them (`alcor` in latest.json): the
/// exact text that was signed, and its signatures.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedNotes {
    release_notes: String,
    signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pq_signature: Option<String>,
}

#[derive(Deserialize)]
struct NotesPayload {
    version: String,
    releases: Vec<ReleaseEntry>,
}

/// A downloaded installer kept for later, saved as `pending.json`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    version: String,
    channel: UpdateChannel,
    /// The installer's file name in the updates folder.
    file: String,
    signature: String,
    /// Kept by releases that check post-quantum signatures; older records have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pq_signature: Option<String>,
    date: Option<i64>,
    signed_notes: Option<SignedNotes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plain_notes: Option<Vec<ReleaseEntry>>,
    #[serde(default)]
    portable_zip: bool,
    source: Option<String>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// What this machine's installer is signed as.
const INSTALLER: Artifact = Artifact::Installer(Arch::current());

/// Whether this image is a portable download rather than the installation:
/// the installed alcor.exe, or a copy made from it (an administrator start's,
/// or the Task Manager replacement's), neither of which has the uninstaller
/// beside it. A portable download stays portable wherever it runs, even beside
/// another installation's uninstaller.
fn is_portable(id: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return true;
    };
    let installed = crate::autostart::installed(alcor_app::config::product_name());
    let admin_source = alcor_service::admin::is_copy(&exe, id)
        .then(|| alcor_service::admin::source(id))
        .flatten();
    !installed_image(
        &exe,
        installed.as_deref(),
        admin_source.as_deref(),
        alcor_service::taskmgr::is_interface_copy(&exe),
    )
}

/// `exe` is the installed image, a Task Manager interface copy (only an
/// installation sets the replacement up), or an administrator copy of the
/// installed image.
fn installed_image(
    exe: &Path,
    installed: Option<&Path>,
    admin_source: Option<&Path>,
    task_manager_copy: bool,
) -> bool {
    let same = |a: &Path, b: &Path| {
        let full = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        full(a)
            .to_string_lossy()
            .eq_ignore_ascii_case(&full(b).to_string_lossy())
    };
    installed.is_some_and(|installed| {
        task_manager_copy
            || same(exe, installed)
            || admin_source.is_some_and(|source| same(source, installed))
    })
}

/// Early non-UI modes run before single-instance routing or window creation:
/// - `--alcor-updater-check`: exit 0 for an installed image, 1 for portable.
/// - `--alcor-apply-update`: wait for the previous portable PID, replace the
///   target binary natively via Win32, clean update artifacts, and relaunch.
pub fn run_mode() -> Option<i32> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let first = args.first()?;
    if first == "--alcor-updater-check" {
        return Some(if args.len() == 1 {
            i32::from(is_portable(alcor_app::config::identifier()))
        } else {
            87
        });
    }
    if first == APPLY_PORTABLE_UPDATE_ARG {
        return Some(run_portable_apply(&args[1..]));
    }
    None
}

/// The updates of this run, and whether they are checked for (`start`).
/// `settings_unread`: the saved settings could not be read at start
/// (`SettingsStore::unread`).
pub fn init_updates(identifier: &str, settings_unread: bool) -> (Updates, bool) {
    #[cfg(feature = "offline")]
    {
        let _ = (identifier, settings_unread);
        let status = UpdateStatus {
            state: UpdatePhase::Disabled,
            error: None,
            portable: true,
            ..Default::default()
        };
        let restored = tokio::sync::watch::Sender::new(true);
        return (Updates(Mutex::new(Inner::new(status)), restored), false);
    }
    #[cfg(not(feature = "offline"))]
    {
        let portable = is_portable(identifier);
        let key_empty = alcor_app::config::manifest()["updater"]["pubkey"]
            .as_str()
            .unwrap_or_default()
            .is_empty();
        let disabled = disabled_reason(false, key_empty, settings_unread);
        let status = UpdateStatus {
            state: if disabled.is_some() {
                UpdatePhase::Disabled
            } else {
                UpdatePhase::Idle
            },
            error: disabled.clone(),
            portable,
            ..Default::default()
        };
        // Restore any previously downloaded update (installer or portable ZIP) on startup.
        let restored = tokio::sync::watch::Sender::new(disabled.is_some());
        (
            Updates(Mutex::new(Inner::new(status)), restored),
            disabled.is_none(),
        )
    }
}

/// Why this run looks for no update, as the updates card says it; None when
/// it does. Settings that could not be read say whether to look, where from
/// and through what: neither the checks nor the restoring of an installer
/// an update kept (`restore`) go by the defaults, but wait for a later
/// start to read them.
fn disabled_reason(dev_build: bool, key_empty: bool, settings_unread: bool) -> Option<String> {
    if settings_unread {
        Some(tr!("app.settingsUnread"))
    } else if dev_build {
        Some(tr!("updater.devBuild"))
    } else if key_empty {
        Some(tr!("updater.noPublicKey"))
    } else {
        None
    }
}

pub fn start(app: &Host) {
    #[cfg(feature = "offline")]
    {
        let _ = app;
        return;
    }
    #[cfg(not(feature = "offline"))]
    {
        let host = app.clone();
        spawn_worker(
            std::thread::Builder::new().name("alcor-updates".into()),
            app.updates(),
            move || {
                let app = host;
                restore(&app);
                app.updates().1.send_replace(true);
                std::thread::sleep(FIRST_CHECK);
                loop {
                    let due = app.settings().get().update_check
                        && now_ms() >= app.updates().0.lock().unwrap().next_check;
                    if due {
                        crate::async_runtime::block_on(check(&app));
                    }
                    std::thread::sleep(TICK);
                }
            },
        );
    }
}

/// Runs `work` on a thread from `builder`. Without that thread nothing reads
/// the installer kept from the last run back (`restore`), so checks must not
/// wait for it (`restored`).
fn spawn_worker(
    builder: std::thread::Builder,
    updates: &Updates,
    work: impl FnOnce() + Send + 'static,
) {
    if builder.spawn(work).is_err() {
        updates.1.send_replace(true);
    }
}

pub fn status(app: &Host) -> UpdateStatus {
    app.updates().0.lock().unwrap().status.clone()
}

fn publish(app: &Host, status: &UpdateStatus) {
    app.emit(HostEvent::UpdateStatus(status.clone()));
    let offered = status
        .version
        .as_deref()
        .filter(|_| matches!(status.state, UpdatePhase::Ready | UpdatePhase::Available));
    crate::shell::set_tray_update(app, offered);
}

fn update_status(app: &Host, f: impl FnOnce(&mut Inner)) {
    let updates = app.updates();
    let status = {
        let mut inner = updates.0.lock().unwrap();
        f(&mut inner);
        inner.status.clone()
    };
    publish(app, &status);
}

/// Applies what a check of `generation` found, unless that no longer applies
/// (`Inner::current`). Returns whether it did.
fn update_found(app: &Host, generation: u64, f: impl FnOnce(&mut Inner)) -> bool {
    let updates = app.updates();
    let status = {
        let mut inner = updates.0.lock().unwrap();
        if !inner.current(generation) {
            return false;
        }
        f(&mut inner);
        inner.status.clone()
    };
    publish(app, &status);
    true
}

/// Forgets a downloaded update, e.g. after switching channels; a check under
/// way drops what it finds and looks again.
pub fn reset(app: &Host) {
    let mut forgot = false;
    update_status(app, |inner| forgot = inner.reset());
    if forgot {
        discard(app);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ReleaseSource {
    GitHub,
    Official,
    Proxy(String),
}

impl ReleaseSource {
    fn label(&self) -> String {
        match self {
            Self::GitHub => "GitHub".into(),
            Self::Official => "alcortask.com".into(),
            Self::Proxy(prefix) => Url::parse(prefix)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_else(|| "proxy".into()),
        }
    }

    fn manifest(&self, channel: UpdateChannel) -> Result<Url, String> {
        let file = match channel {
            UpdateChannel::Stable => "latest.json",
            UpdateChannel::Beta => "beta.json",
        };
        match self {
            Self::Official => via(&format!("{OFFICIAL_FEEDS}/{file}"), None),
            Self::GitHub => via(&format!("{REPO}/releases/latest/download/{file}"), None),
            Self::Proxy(prefix) => via(
                &format!("{REPO}/releases/latest/download/{file}"),
                Some(prefix),
            ),
        }
    }

    fn artifact(&self, original: &Url, version: &str) -> Result<Url, String> {
        self.artifact_for(original, version, crate::platform::INSTALLER_ARCH)
    }

    /// Resolves a portable ZIP asset URL (`Alcor-Enhanced-x64.zip`) directly from GitHub
    /// or through the configured GitHub acceleration proxy.
    fn zip_artifact(&self, original: &Url) -> Result<Url, String> {
        match self {
            Self::GitHub => via(original.as_str(), None)
                .ok()
                .filter(on_github)
                .ok_or_else(|| tr!("updater.addressInvalid")),
            Self::Proxy(prefix) => via(original.as_str(), Some(prefix)),
            Self::Official => Err(tr!("updater.notFound")),
        }
    }

    fn artifact_for(&self, original: &Url, version: &str, arch: &str) -> Result<Url, String> {
        let file = file_name_for(version, arch).ok_or_else(|| tr!("updater.invalidVersion"))?;
        let upstream = format!("{REPO}/releases/download/v{version}/{file}");
        let mirror = format!("{OFFICIAL_DOWNLOADS}/v{version}/{file}");
        let github_url = if original.as_str() == mirror {
            upstream.as_str()
        } else {
            original.as_str()
        };
        match self {
            // Direct requests go to GitHub alone: another host a manifest
            // names would learn this computer's address. A proxy's own host
            // stays the one asked.
            Self::GitHub => via(github_url, None)
                .ok()
                .filter(on_github)
                .ok_or_else(|| tr!("updater.addressInvalid")),
            Self::Proxy(prefix) => via(github_url, Some(prefix)),
            Self::Official if github_url == upstream => via(&mirror, None),
            Self::Official => Err(tr!("updater.notFound")),
        }
    }
}

fn on_github(url: &Url) -> bool {
    Url::parse(REPO).is_ok_and(|repo| repo.origin() == url.origin())
}

fn sources(route: UpdateRoute, proxy: &str) -> Vec<ReleaseSource> {
    match route {
        UpdateRoute::Direct => vec![ReleaseSource::GitHub],
        UpdateRoute::Proxy => vec![ReleaseSource::Proxy(proxy.into())],
        UpdateRoute::Auto => {
            let mut all = vec![ReleaseSource::GitHub, ReleaseSource::Proxy(proxy.into())];
            all.extend(
                PROXY_PRESETS
                    .into_iter()
                    .filter(|preset| *preset != proxy)
                    .map(|preset| ReleaseSource::Proxy(preset.into())),
            );
            all
        }
    }
}

/// `url`, through the proxy prefix `source` if there is one. A prefix that
/// makes no address was written into the settings by hand: Alcor saves only
/// those `normalize_proxy` accepts.
fn via(url: &str, source: Option<&str>) -> Result<Url, String> {
    Url::parse(&format!("{}{url}", source.unwrap_or_default())).map_err(|_| match source {
        Some(_) => tr!("updater.proxyInvalid"),
        None => tr!("updater.addressInvalid"),
    })
}

/// Checks that a proxy prefix is an https URL the GitHub URL can follow.
pub fn normalize_proxy(proxy: &str) -> Result<String, String> {
    let proxy = proxy.trim();
    let url = Url::parse(proxy).map_err(|_| tr!("updater.proxyInvalid"))?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err(tr!("updater.proxyNotHttps"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(tr!("updater.proxyQuery"));
    }
    Ok(if proxy.ends_with('/') {
        proxy.to_string()
    } else {
        format!("{proxy}/")
    })
}

fn describe(e: &Error) -> String {
    match e {
        Error::Minisign | Error::MissingSignedVersion => {
            tr!("updater.signatureFailed")
        }
        Error::ReleaseNotFound | Error::Prerelease => tr!("updater.notFound"),
        Error::Reqwest(e) => RequestFailure::of(e).text(),
    }
}

/// What kept a request to a release source from its answer, as far as
/// reqwest tells it: said in the interface's words, never in reqwest's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestFailure {
    Timeout,
    /// The server's name did not resolve.
    Dns,
    /// No connection, a failed TLS handshake included: reqwest tells the
    /// two apart only through the TLS crate's own error type.
    Connect,
    /// The server answered with an error status.
    Status(u16),
    /// The answer broke off or could not be read.
    Interrupted,
    Redirects,
    Other,
}

impl RequestFailure {
    fn of(e: &reqwest::Error) -> Self {
        if e.is_timeout() {
            Self::Timeout
        } else if e.is_dns() {
            Self::Dns
        } else if e.is_connect() {
            Self::Connect
        } else if let Some(status) = e.status() {
            Self::Status(status.as_u16())
        } else if e.is_body() || e.is_decode() {
            Self::Interrupted
        } else if e.is_redirect() {
            Self::Redirects
        } else {
            Self::Other
        }
    }

    fn text(self) -> String {
        match self {
            Self::Timeout => tr!("updater.timeout"),
            Self::Dns => tr!("updater.dnsFailed"),
            Self::Connect => tr!("updater.connectFailed"),
            Self::Status(code) => tr!("updater.httpStatus", code = code),
            Self::Interrupted => tr!("updater.interrupted"),
            Self::Redirects => tr!("updater.redirects"),
            Self::Other => tr!("updater.requestFailed"),
        }
    }
}

/// What the log records about an updater error: fixed English words, never
/// the interface text from `describe` (in Chinese it classifies as nothing
/// but "operation failed").
fn cause(e: &Error) -> Cow<'static, str> {
    match e {
        _ if signature_error(e) => SIGNATURE.into(),
        Error::ReleaseNotFound => "not found".into(),
        Error::Prerelease => "a prerelease for the stable channel".into(),
        Error::Reqwest(e) => format!(
            "http_status={:?}; timeout={}; connect={}; body={}; causes={}",
            e.status().map(|s| s.as_u16()),
            e.is_timeout(),
            e.is_connect(),
            e.is_body(),
            alcor_core::diagnostics::error_chain(e)
        )
        .into(),
        other => alcor_core::diagnostics::failure(&other.to_string()),
    }
}

/// A source that failed: what the dialog says and what the log records.
struct Failed {
    shown: String,
    logged: Cow<'static, str>,
}

impl Failed {
    fn of(e: &Error) -> Self {
        Self {
            shown: describe(e),
            logged: cause(e),
        }
    }

    /// A source address that does not parse (a proxy written into the settings
    /// by hand), or a download address the source does not fetch.
    fn address(shown: String) -> Self {
        Self {
            shown,
            logged: "invalid update address".into(),
        }
    }
}

/// The failures of several sources as one message.
fn join(failures: &[String]) -> String {
    failures
        .iter()
        .cloned()
        .reduce(|first, second| tr!("app.join", first = first, second = second))
        .unwrap_or_default()
}

fn signature_error(e: &Error) -> bool {
    matches!(e, Error::Minisign | Error::MissingSignedVersion)
}

/// The signed release notes a manifest carries, if any. A post-quantum
/// signature that is not text counts as none, as an installer's does
/// (`PlatformEntry::read`): the keys decide whether the notes may show
/// without one.
pub(crate) fn signed_notes(raw: &serde_json::Value) -> Option<SignedNotes> {
    let mut notes = raw.get("alcor")?.clone();
    if let Some(fields) = notes.as_object_mut()
        && let Some(kind) = fields.get("pqSignature").and_then(not_text)
    {
        fields.remove("pqSignature");
        // Each check of the same manifest finds it again.
        alcor_core::diagnostics::warn(
            "update release notes",
            format_args!("pqSignature is {kind}; taken as none"),
        );
    }
    serde_json::from_value(notes).ok()
}

/// What a JSON value that should be text is instead, for the log; `None`
/// for text and null.
fn not_text(value: &serde_json::Value) -> Option<&'static str> {
    use serde_json::Value;
    match value {
        Value::Bool(_) => Some("a boolean"),
        Value::Number(_) => Some("a number"),
        Value::Array(_) => Some("an array"),
        Value::Object(_) => Some("an object"),
        Value::String(_) | Value::Null => None,
    }
}

/// The changelog entries in signed notes, once they pass the signatures. The
/// error is for the log only.
pub(crate) fn open_notes(
    notes: &SignedNotes,
    keys: &TrustedKeys,
    version: &str,
) -> Result<Vec<ReleaseEntry>, &'static str> {
    if notes.release_notes.len() > MAX_NOTES_BYTES {
        return Err(SIGNATURE);
    }
    let signatures = Signatures {
        minisign: &notes.signature,
        pq: notes.pq_signature.as_deref(),
    };
    verify_update(
        notes.release_notes.as_bytes(),
        signatures,
        keys,
        Artifact::ReleaseNotes,
        version,
    )?;
    let payload: NotesPayload =
        serde_json::from_str(&notes.release_notes).map_err(|_| "invalid or unsupported data")?;
    if payload.version != version {
        return Err(SIGNATURE);
    }
    let mut releases = payload.releases;
    releases.truncate(MAX_RELEASES);
    Ok(releases)
}

/// What the dialog may show about `version`: the signed entries, once they
/// pass the signature.
fn notes_for(
    signed: Option<&SignedNotes>,
    keys: &TrustedKeys,
    version: &str,
) -> Option<Vec<ReleaseEntry>> {
    let signed = signed?;
    match open_notes(signed, keys, version) {
        Ok(releases) => Some(releases),
        Err(e) => {
            log::warn!("release notes rejected: {e}");
            None
        }
    }
}

/// The release `source` offers in `channel`. A prerelease the stable
/// channel's manifest names fails the source (`Error::Prerelease`): the next
/// one is asked, and an installer kept meanwhile stays.
async fn find(channel: UpdateChannel, source: &ReleaseSource) -> Result<Option<Update>, Failed> {
    let manifest_result = crate::update_transport::check(
        source.manifest(channel).map_err(Failed::address)?,
        &TrustedKeys::embedded(),
        MANIFEST_TIMEOUT,
        channel == UpdateChannel::Beta,
    )
    .await;
    match manifest_result {
        Ok(update) => Ok(update),
        Err(Error::ReleaseNotFound) if *source == ReleaseSource::GitHub => {
            let api_url =
                Url::parse(GITHUB_RELEASES_API).map_err(|err| Failed::address(err.to_string()))?;
            crate::update_transport::check_github_releases(
                api_url,
                MANIFEST_TIMEOUT,
                channel == UpdateChannel::Beta,
            )
            .await
            .map_err(|err| Failed::of(&err))
        }
        Err(Error::Reqwest(ref req))
            if *source == ReleaseSource::GitHub
                && (req.status() == Some(reqwest::StatusCode::NOT_FOUND)
                    || req.is_timeout()
                    || req.is_connect()) =>
        {
            let api_url =
                Url::parse(GITHUB_RELEASES_API).map_err(|err| Failed::address(err.to_string()))?;
            crate::update_transport::check_github_releases(
                api_url,
                MANIFEST_TIMEOUT,
                channel == UpdateChannel::Beta,
            )
            .await
            .map_err(|err| Failed::of(&err))
        }
        Err(e) => Err(Failed::of(&e)),
    }
}

/// Whether `channel` offers `version`: the stable channel releases alone,
/// the beta channel prereleases as well.
fn offers(channel: UpdateChannel, version: &str) -> bool {
    channel == UpdateChannel::Beta
        || semver::Version::parse(version).is_ok_and(|version| version.pre.is_empty())
}

/// Checks the chosen channel and downloads a newer release. Does nothing while
/// another check, download or install is under way. With an update already
/// downloaded the check runs quietly: that update stays offered unless a
/// newer one replaces it. What it finds after a reset (another channel) is
/// dropped, and it looks again; nothing it finds changes a starting install.
pub async fn check(app: &Host) {
    #[cfg(feature = "offline")]
    {
        let _ = app;
        return;
    }
    #[cfg(not(feature = "offline"))]
    {
        restored(app.updates()).await;
        // A quiet check leaves the state as it is, so the state alone cannot keep
        // two checks from running at once. Release builds abort on a panic, so
        // `checking` needs no guard against unwinding.
        let Some(mut generation) = app.updates().0.lock().unwrap().begin_check() else {
            return;
        };
        loop {
            check_once(app, generation).await;
            let again = app.updates().0.lock().unwrap().end_check(generation);
            match again {
                Some(next) => generation = next,
                None => break,
            }
        }
    }
}

/// Waits until the installer kept from the last run has been read back
/// (`start`). What a check finds decides about that installer: a check
/// before it would not see it, so could not withdraw it, and `restore`,
/// finding that check under way, would leave it on disk to be offered at
/// the next start.
async fn restored(updates: &Updates) {
    // The sender lives as long as `updates`.
    let _ = updates.1.subscribe().wait_for(|done| *done).await;
}

async fn check_once(app: &Host, generation: u64) {
    let mut busy = false;
    let mut quiet = false;
    update_status(app, |inner| {
        // `checking` (a reset during the last pass) and `downloading` are this
        // check's own: `begin_check` lets only one run.
        busy = matches!(
            inner.status.state,
            UpdatePhase::Disabled | UpdatePhase::Installing
        );
        quiet = inner.ready.is_some();
        if !busy && !quiet {
            inner.status = UpdateStatus {
                state: UpdatePhase::Checking,
                portable: inner.status.portable,
                checked_at: inner.status.checked_at,
                ..Default::default()
            };
        }
    });
    if busy {
        return;
    }

    let settings = app.settings().get();
    let sources = sources(settings.update_route, &settings.update_proxy);
    // What each source said: for the dialog, and (`causes`) for the log.
    let mut failures = Vec::new();
    let mut causes = Vec::new();
    let mut found = None;
    for (index, source) in sources.iter().enumerate() {
        match find(settings.update_channel, source).await {
            Ok(update) => {
                found = Some((index, update));
                break;
            }
            Err(e) => {
                failures.push(tr!(
                    "updater.sourceFailed",
                    source = source.label(),
                    error = e.shown
                ));
                causes.push(e.logged);
            }
        }
    }

    let now = now_ms();
    let Some((index, update)) = found else {
        log::warn!("update check failed: {}", causes.join("; "));
        update_found(app, generation, |inner| {
            inner.next_check = now + RETRY_AFTER_MS;
            // A downloaded update can still be installed.
            if inner.ready.is_none() {
                inner.status.state = UpdatePhase::Error;
                inner.status.error = Some(join(&failures));
                inner.status.checked_at = Some(now);
            }
        });
        return;
    };
    let source = sources[index].label();
    let Some(update) = update else {
        // Nothing newer than this version: a kept installer is no longer
        // offered (a withdrawn release).
        let mut had = false;
        update_found(app, generation, |inner| {
            had = inner.ready.take().is_some();
            inner.next_check = now + CHECK_EVERY_MS;
            inner.status = UpdateStatus {
                state: UpdatePhase::UpToDate,
                checked_at: Some(now),
                source: Some(source),
                portable: inner.status.portable,
                ..Default::default()
            };
        });
        if had {
            discard(app);
        }
        return;
    };

    log::info!("update available");
    let date = update.date.map(|d| d.unix_timestamp() * 1000);
    let signed = if update.github_release {
        None
    } else {
        signed_notes(&update.raw_json)
    };
    let releases = if update.github_release {
        let notes_text = update.notes.clone().unwrap_or_default();
        let date_str = update
            .date
            .map(|d| format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day()))
            .unwrap_or_default();
        Some(vec![ReleaseEntry {
            version: update.version.clone(),
            date: date_str,
            notes: notes_text,
            translations: Default::default(),
        }])
    } else {
        notes_for(signed.as_ref(), &TrustedKeys::embedded(), &update.version)
    };
    let found = UpdateStatus {
        version: Some(update.version.clone()),
        releases: releases.clone(),
        date,
        checked_at: Some(now),
        source: Some(source),
        ..Default::default()
    };
    let mut taken = None;
    update_found(app, generation, |inner| {
        inner.next_check = now + CHECK_EVERY_MS;
        let release_page_only = update.github_release && !update.portable_zip;
        taken = Some(take_up(
            inner,
            found,
            &update.signature,
            release_page_only,
            update.portable_zip,
        ));
    });
    let Some(TakenUp {
        download,
        previous,
        withdrawn,
    }) = taken
    else {
        return;
    };
    // Gone before the download, so that a restart cannot offer it again.
    if withdrawn {
        discard(app);
    }
    if !download {
        return;
    }

    // Start with the source that answered, then try the others.
    let original = &update.download_url;
    let mut order: Vec<_> = sources[index..]
        .iter()
        .chain(&sources[..index])
        .cloned()
        .collect();
    order.dedup();
    failures.clear();
    causes.clear();
    for source in order {
        let mut attempt = update.clone();
        let resolved_url = if update.portable_zip {
            source.zip_artifact(original)
        } else {
            source.artifact(original, &update.version)
        };
        attempt.download_url = match resolved_url {
            Ok(url) => url,
            Err(e) => {
                let e = Failed::address(e);
                failures.push(e.shown);
                causes.push(e.logged);
                continue;
            }
        };
        attempt.timeout = Some(DOWNLOAD_TIMEOUT);
        let mut received = 0u64;
        let mut last = Instant::now();
        let result = attempt
            .download(
                |chunk, total| {
                    received += chunk as u64;
                    if last.elapsed() >= PROGRESS_EVERY {
                        last = Instant::now();
                        update_found(app, generation, |inner| {
                            inner.status.received = received;
                            inner.status.total = total;
                        });
                    }
                },
                || {},
            )
            .await;
        match result {
            Ok(bytes) => {
                let host = source.label();
                let pending = Pending {
                    version: update.version.clone(),
                    channel: settings.update_channel,
                    file: String::new(),
                    signature: update.signature.clone(),
                    pq_signature: update.pq_signature.clone(),
                    date,
                    signed_notes: signed.clone().filter(|_| releases.is_some()),
                    plain_notes: update.portable_zip.then(|| releases.clone()).flatten(),
                    portable_zip: update.portable_zip,
                    source: Some(host.clone()),
                };
                match keep(app, pending, &bytes) {
                    Ok(ready) => {
                        let kept = update_found(app, generation, |inner| {
                            inner.ready = Some(ready);
                            inner.status.state = UpdatePhase::Ready;
                            inner.status.received = bytes.len() as u64;
                            inner.status.total = Some(bytes.len() as u64);
                            inner.status.source = Some(host);
                        });
                        if kept {
                            log::info!("update downloaded");
                        } else if app.updates().0.lock().unwrap().generation != generation {
                            // Of the channel before a reset, which removed
                            // the folder already; only this check wrote it
                            // since, and it runs again (`check`).
                            discard(app);
                        }
                        return;
                    }
                    Err(e) => {
                        // An io error keeps its code in any language.
                        causes.push(
                            format!("not kept: {}", alcor_core::diagnostics::failure(&e)).into(),
                        );
                        failures.push(tr!("updater.saveFailed", error = e));
                        break;
                    }
                }
            }
            Err(e) => {
                let failed = Failed::of(&e);
                failures.push(tr!(
                    "updater.sourceFailed",
                    source = source.label(),
                    error = failed.shown
                ));
                causes.push(failed.logged);
                // A bad artifact is bad from every source.
                if signature_error(&e) {
                    break;
                }
            }
        }
    }
    log::warn!("update download failed: {}", causes.join("; "));
    let error = tr!("updater.downloadFailed", error = join(&failures));
    update_found(app, generation, |inner| {
        inner.next_check = now + RETRY_AFTER_MS;
        download_failed(inner, previous, error);
    });
}

/// What offering a release a check found leaves to do.
struct TakenUp {
    /// Download its installer: not the one kept already, and this is an
    /// installation.
    download: bool,
    /// The offer a failed download falls back to: the installer kept for an
    /// older release.
    previous: Option<UpdateStatus>,
    /// The installer kept was of a newer release, withdrawn since: it is no
    /// longer offered, and its files go.
    withdrawn: bool,
}

/// Offers the release a check found: `found` has its version, notes and
/// source, `signature` is its installer's.
fn take_up(
    inner: &mut Inner,
    found: UpdateStatus,
    signature: &str,
    release_page_only: bool,
    portable_zip: bool,
) -> TakenUp {
    let withdrawn = inner.ready.as_ref().is_some_and(|r| {
        found
            .version
            .as_deref()
            .is_some_and(|version| ranks_above(&r.version, version))
    });
    if withdrawn {
        inner.ready = None;
    }
    let kept = !release_page_only
        && inner.ready.as_ref().is_some_and(|r| {
            found.version.as_deref() == Some(r.version.as_str())
                && r.portable_zip == portable_zip
                && (portable_zip || r.signature == signature)
        });
    let previous = (inner.ready.is_some() && !kept && inner.status.state == UpdatePhase::Ready)
        .then(|| inner.status.clone());
    let size = if kept { inner.status.total } else { None };
    let manual_only = (inner.status.portable && !portable_zip) || release_page_only;
    inner.status = UpdateStatus {
        state: if kept {
            UpdatePhase::Ready
        } else if manual_only {
            UpdatePhase::Available
        } else {
            UpdatePhase::Downloading
        },
        received: size.unwrap_or_default(),
        total: size,
        portable: inner.status.portable,
        ..found
    };
    TakenUp {
        download: !kept && !manual_only,
        previous,
        withdrawn,
    }
}

/// The found release's installer did not download: the installer kept for an
/// older release stays offered, or the check failed with `error`.
fn download_failed(inner: &mut Inner, previous: Option<UpdateStatus>, error: String) {
    match previous.filter(|_| inner.ready.is_some()) {
        Some(offer) => inner.status = offer,
        None => {
            inner.status.state = UpdatePhase::Error;
            inner.status.error = Some(error);
        }
    }
}

fn updates_dir(app: &Host) -> Option<PathBuf> {
    app.path()
        .app_local_data_dir()
        .ok()
        .map(|dir| dir.join(UPDATES_DIR))
}

/// A version is only ever part of a file name; anything else stays out.
fn file_name(version: &str) -> Option<String> {
    file_name_for(version, crate::platform::INSTALLER_ARCH)
}

fn file_name_for(version: &str, arch: &str) -> Option<String> {
    (!version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')))
    .then(|| format!("Alcor_{version}_{arch}-setup.exe"))
}

fn portable_zip_file_name(version: &str) -> Option<String> {
    (!version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')))
    .then(|| format!("Alcor_{version}_portable.zip"))
}

/// Saves a verified installer or portable ZIP for later. An older one stays until
/// the new one and its record are written, so a failure leaves the older offer intact.
fn keep(app: &Host, mut pending: Pending, bytes: &[u8]) -> Result<Ready, String> {
    let dir = updates_dir(app).ok_or_else(|| tr!("updater.noDataFolder"))?;
    let name = if pending.portable_zip {
        portable_zip_file_name(&pending.version)
    } else {
        file_name(&pending.version)
    }
    .ok_or_else(|| tr!("updater.invalidVersion"))?;
    fs::create_dir_all(&dir).map_err(|e| {
        alcor_core::diagnostics::file_failure("update cache directory creation", &dir, &e);
        alcor_core::os_message::io_error(&e)
    })?;
    let path = dir.join(&name);
    write_new(&path, bytes)?;
    pending.file = name.clone();
    let record = serde_json::to_vec(&pending).map_err(|e| e.to_string())?;
    if let Err(e) = write_new(&dir.join(PENDING), &record) {
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let other = entry.file_name();
        if other != name.as_str() && other != PENDING {
            let p = entry.path();
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            } else {
                let _ = fs::remove_file(&p);
            }
        }
    }
    Ok(Ready {
        version: pending.version,
        path,
        signature: pending.signature,
        pq_signature: pending.pq_signature,
        portable_zip: pending.portable_zip,
    })
}

/// Writes through a temporary name, so a crash leaves no half file behind.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let partial = path.with_extension("partial");
    let mut stage = "update cache write temporary file";
    fs::write(&partial, bytes)
        .and_then(|_| {
            stage = "update cache replace file";
            fs::rename(&partial, path)
        })
        .map_err(|e| {
            alcor_core::diagnostics::warn(
                stage,
                format!(
                    "{}; temporary_path={}; destination_path={}",
                    alcor_core::diagnostics::io(&e),
                    alcor_core::diagnostics::path(&partial),
                    alcor_core::diagnostics::path(path)
                ),
            );
            let _ = fs::remove_file(&partial);
            alcor_core::os_message::io_error(&e)
        })
}

/// Removes the kept installer or staged portable update. Right after an update
/// the exiting staging process may still hold its image lock for a few dozen
/// milliseconds, so retries briefly before logging a failure.
fn discard(app: &Host) {
    cleanup_old_portable_backup();
    let Some(dir) = updates_dir(app) else { return };
    let mut last_err = None;
    for attempt in 0..15 {
        match fs::remove_dir_all(&dir) {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                last_err = Some(error);
                if attempt + 1 < 15 {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }
    if let Some(error) = last_err {
        alcor_core::diagnostics::file_failure("update cache cleanup", &dir, &error);
    }
}

/// Removes any leftover `alcor.exe.old` created by the rename fallback during a
/// portable self-update.
fn cleanup_old_portable_backup() {
    if let Ok(exe) = std::env::current_exe() {
        let backup = exe.with_extension("exe.old");
        let _ = fs::remove_file(&backup);
    }
}

fn newer(version: &str, than: &str) -> bool {
    match (
        semver::Version::parse(version),
        semver::Version::parse(than),
    ) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

/// Whether release `version` ranks above `than` by SemVer precedence, which
/// leaves build metadata out: of two builds of one release, neither was
/// withdrawn for the other.
fn ranks_above(version: &str, than: &str) -> bool {
    match (
        semver::Version::parse(version),
        semver::Version::parse(than),
    ) {
        (Ok(a), Ok(b)) => a.cmp_precedence(&b).is_gt(),
        _ => false,
    }
}

/// Whether an installer kept from an earlier run may still be offered in
/// `channel`, once it passes its signatures again.
fn restorable(pending: &Pending, channel: UpdateChannel) -> bool {
    let expected = if pending.portable_zip {
        portable_zip_file_name(&pending.version)
    } else {
        file_name(&pending.version)
    };
    pending.channel == channel
        && offers(channel, &pending.version)
        && newer(&pending.version, env!("CARGO_PKG_VERSION"))
        && expected.as_deref() == Some(pending.file.as_str())
}

/// Offers an installer or portable ZIP kept from an earlier run after checking it again,
/// or removes it once its version is installed or no longer belongs to the chosen channel.
fn restore(app: &Host) {
    cleanup_old_portable_backup();
    let Some(dir) = updates_dir(app) else { return };
    let generation = app.updates().0.lock().unwrap().generation;
    let Ok(text) = fs::read_to_string(dir.join(PENDING)) else {
        if dir.exists() {
            discard(app);
        }
        return;
    };
    let channel = app.settings().get().update_channel;
    let kept = serde_json::from_str::<Pending>(&text)
        .ok()
        .filter(|p| restorable(p, channel));
    let Some(pending) = kept else {
        discard(app);
        return;
    };
    let path = dir.join(&pending.file);
    let keys = TrustedKeys::embedded();
    let size = if pending.portable_zip {
        match fs::read(&path) {
            Ok(bytes) if bytes.len() >= 1024 && bytes.starts_with(b"PK\x03\x04") => {
                bytes.len() as u64
            }
            _ => {
                discard(app);
                return;
            }
        }
    } else {
        let signatures = Signatures {
            minisign: &pending.signature,
            pq: pending.pq_signature.as_deref(),
        };
        match fs::read(&path)
            .map_err(|e| {
                alcor_core::diagnostics::file_failure("kept update read", &path, &e);
                Cow::Owned(alcor_core::diagnostics::io(&e))
            })
            .and_then(|bytes| {
                verify_update(&bytes, signatures, &keys, INSTALLER, &pending.version)
                    .map(|_| bytes.len() as u64)
                    .map_err(Cow::from)
            }) {
            Ok(size) => size,
            Err(e) => {
                log::warn!("kept update dropped: {e}");
                discard(app);
                return;
            }
        }
    };
    let releases = if pending.portable_zip {
        pending.plain_notes.clone()
    } else {
        notes_for(pending.signed_notes.as_ref(), &keys, &pending.version)
    };
    update_status(app, |inner| {
        // No check runs before this (`restored`); a reset (another channel)
        // meanwhile removed the installer.
        if inner.status.state != UpdatePhase::Idle || inner.generation != generation {
            return;
        }
        inner.ready = Some(Ready {
            version: pending.version.clone(),
            path,
            signature: pending.signature.clone(),
            pq_signature: pending.pq_signature.clone(),
            portable_zip: pending.portable_zip,
        });
        inner.status = UpdateStatus {
            state: UpdatePhase::Ready,
            version: Some(pending.version),
            releases,
            date: pending.date,
            received: size,
            total: Some(size),
            source: pending.source,
            portable: inner.status.portable,
            ..Default::default()
        };
    });
}

/// Starts the downloaded installer, which exits Alcor and relaunches it.
/// Returns only when it did not start. Must not run on the main thread.
pub fn install(app: &Host) -> Result<(), InstallError> {
    #[cfg(feature = "offline")]
    {
        let _ = app;
        return Err(InstallError::failed(tr!("updater.nothingReady")));
    }
    #[cfg(not(feature = "offline"))]
    {
        let updates = app.updates();
        let ready = {
            let mut inner = updates.0.lock().unwrap();
            let ready = inner
                .start_install()
                .ok_or_else(|| InstallError::failed(tr!("updater.nothingReady")))?;
            let status = inner.status.clone();
            drop(inner);
            publish(app, &status);
            ready
        };

        let marker = app
            .path()
            .app_local_data_dir()
            .map(|dir| dir.join(RELAUNCH_HIDDEN));
        let hidden = app
            .get_window("main")
            .is_some_and(|w| !w.is_visible().unwrap_or(true));
        if hidden && let Ok(marker) = &marker {
            if let Some(dir) = marker.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::write(marker, b"");
        }

        log::info!("installing update");
        let failure = launch(app, &ready);
        if let Ok(marker) = &marker {
            let _ = fs::remove_file(marker);
        }
        let error = match &failure {
            Failure::Cancelled => {
                log::info!("update installation cancelled at the administrator prompt");
                InstallError {
                    cancelled: true,
                    message: tr!("updater.cancelled"),
                }
            }
            Failure::Changed => {
                log::warn!("kept update changed on disk; downloading it again");
                InstallError::failed(tr!("updater.keptChanged"))
            }
            Failure::Other { shown, logged } => {
                log::error!("could not start the update installer: {logged}");
                InstallError::failed(tr!("updater.installerFailed", error = shown))
            }
        };
        let changed = matches!(failure, Failure::Changed);
        update_status(app, |inner| {
            inner.install_failed(changed, (!error.cancelled).then(|| error.message.clone()))
        });
        if changed {
            discard(app);
            let handle = app.clone();
            crate::async_runtime::spawn(async move { check(&handle).await });
        }
        Err(error)
    }
}

/// Why the installer did not start.
enum Failure {
    /// The administrator prompt was declined.
    Cancelled,
    /// The kept installer no longer passes the signature.
    Changed,
    /// What the dialog says, and what the log records.
    Other {
        shown: String,
        logged: Cow<'static, str>,
    },
}

impl Failure {
    /// Rust's text for an io error carries its code ("(os error 5)") in any
    /// language. What it shows is looked up in the interface language where Windows has
    /// it; what it logs keeps only the code.
    fn io(e: &std::io::Error) -> Self {
        Self::Other {
            logged: alcor_core::diagnostics::failure(&e.to_string()),
            shown: alcor_core::os_message::io_error(e),
        }
    }

    /// A Windows error's message is in the system's language; its code is not.
    fn system(e: &windows::core::Error) -> Self {
        let code = e.code().0 as u32;
        Self::Other {
            shown: alcor_core::os_message::hresult_text(code),
            logged: alcor_core::diagnostics::failure(&format!("{:#010x}", e.code().0 as u32)),
        }
    }
}

/// Checks the kept installer once more and runs it as earlier releases did:
/// passive, in update mode, relaunching Alcor as the user with our own
/// arguments (the current ones may carry a one-time task manager handshake).
/// Exits the process when the installer started.
fn launch(app: &Host, ready: &Ready) -> Failure {
    if ready.portable_zip {
        return launch_portable_zip(app, ready);
    }
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    // The folder belongs to the user: hold the file against changes from the
    // check until the installer has started.
    let mut file = match fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(&ready.path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Failure::Changed,
        Err(e) => {
            alcor_core::diagnostics::file_failure("update installer open", &ready.path, &e);
            return Failure::io(&e);
        }
    };
    let mut bytes = Vec::new();
    if let Err(e) = file.read_to_end(&mut bytes) {
        alcor_core::diagnostics::file_failure("update installer read", &ready.path, &e);
        return Failure::io(&e);
    }
    let signatures = Signatures {
        minisign: &ready.signature,
        pq: ready.pq_signature.as_deref(),
    };
    let keys = TrustedKeys::embedded();
    if verify_update(&bytes, signatures, &keys, INSTALLER, &ready.version).is_err() {
        return Failure::Changed;
    }
    drop(bytes);
    let held = match Held::new(file, &ready.path) {
        Ok(held) => held,
        Err(e) => {
            alcor_core::diagnostics::file_failure("update installer path", &ready.path, &e);
            return Failure::io(&e);
        }
    };

    let path = HSTRING::from(held.path.as_os_str());
    let parameters = HSTRING::from(format!("/P /UPDATE /R /ARGS {UPDATED_ARG}"));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(path.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        return if e.code() == ERROR_CANCELLED.to_hresult() {
            Failure::Cancelled
        } else {
            alcor_core::diagnostics::warn(
                "update installer ShellExecuteExW",
                format!(
                    "{}; path={}",
                    alcor_core::diagnostics::code(e.code().0 as u32),
                    // The cache path, which the filter redacts; the real
                    // one may hold an account name it does not know.
                    alcor_core::diagnostics::path(&ready.path)
                ),
            );
            Failure::system(&e)
        };
    }
    drop(held);
    crate::exit_now(app)
}

/// Extracts `Alcor-Enhanced-x64.zip` using Windows' built-in `tar.exe` (`CREATE_NO_WINDOW`)
/// and locates the extracted `alcor.exe` binary, verifying PE (`MZ`) header validity.
fn extract_portable_zip(zip_path: &Path, stage_dir: &Path) -> Result<PathBuf, std::io::Error> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    if stage_dir.exists() {
        let _ = fs::remove_dir_all(stage_dir);
    }
    fs::create_dir_all(stage_dir)?;

    let sys_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let tar_exe = sys_root.join(r"System32\tar.exe");
    let status = std::process::Command::new(&tar_exe)
        .arg("-xf")
        .arg(zip_path)
        .arg("-C")
        .arg(stage_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(format!(
            "tar extraction exited with status {:?}",
            status.code()
        )));
    }

    let candidate = find_staged_alcor_exe(stage_dir).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "alcor.exe missing from update archive",
        )
    })?;
    let mut head = [0u8; 64];
    {
        use std::io::Read;
        let mut f = fs::File::open(&candidate)?;
        let n = f.read(&mut head)?;
        if n < 64 || &head[..2] != b"MZ" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "extracted alcor.exe is not a valid Windows executable",
            ));
        }
    }
    Ok(candidate)
}

fn find_staged_alcor_exe(stage_dir: &Path) -> Option<PathBuf> {
    let direct = stage_dir.join("alcor.exe");
    if direct.is_file() {
        return Some(direct);
    }
    for entry in fs::read_dir(stage_dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let nested = path.join("alcor.exe");
            if nested.is_file() {
                return Some(nested);
            }
        }
    }
    None
}

/// Waits for `pid` to exit using Win32 `OpenProcess(PROCESS_SYNCHRONIZE)` and
/// `WaitForSingleObject`, consuming zero CPU and never spawning console tools.
fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    if pid == 0 {
        return;
    }
    let timeout_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, timeout_ms);
            let _ = CloseHandle(handle);
        }
    }
}

/// Replaces `target_exe` with `staged_exe` atomically on the same volume:
/// copies into `*.exe.new` first so power loss or AV interruption never leaves
/// a half-written `alcor.exe`, then swaps via `*.exe.old` with automatic rollback.
fn replace_portable_binary(staged_exe: &Path, target_exe: &Path) -> Result<(), std::io::Error> {
    let backup = target_exe.with_extension("exe.old");
    let staging_new = target_exe.with_extension("exe.new");
    let _ = fs::remove_file(&staging_new);
    fs::copy(staged_exe, &staging_new)?;

    let mut last_err = None;
    for attempt in 0..40 {
        let _ = fs::remove_file(&backup);
        if !target_exe.exists() {
            match fs::rename(&staging_new, target_exe) {
                Ok(()) => return Ok(()),
                Err(e) => last_err = Some(e),
            }
        } else if fs::rename(target_exe, &backup).is_ok() {
            match fs::rename(&staging_new, target_exe) {
                Ok(()) => {
                    let _ = fs::remove_file(&backup);
                    return Ok(());
                }
                Err(e) => {
                    let _ = fs::rename(&backup, target_exe);
                    last_err = Some(e);
                }
            }
        } else if let Err(e) = fs::copy(&staging_new, target_exe) {
            last_err = Some(e);
        } else {
            let _ = fs::remove_file(&staging_new);
            let _ = fs::remove_file(&backup);
            return Ok(());
        }
        if attempt + 1 < 40 {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let _ = fs::remove_file(&staging_new);
    Err(last_err.unwrap_or_else(|| std::io::Error::other("could not replace target executable")))
}

fn apply_portable_update(
    staged_exe: &Path,
    old_pid: u32,
    target_exe: &Path,
    zip_path: &Path,
    pending_path: &Path,
    relaunch: bool,
    relaunch_hidden: bool,
) -> Result<(), std::io::Error> {
    wait_for_pid_exit(old_pid, Duration::from_secs(30));
    // Give the kernel a brief moment to release the mapped image section.
    std::thread::sleep(Duration::from_millis(150));

    let replaced = replace_portable_binary(staged_exe, target_exe);
    if replaced.is_ok() {
        if let (Some(stage_parent), Some(target_dir)) = (staged_exe.parent(), target_exe.parent()) {
            let staged_bat = stage_parent.join("uninstall-alcor.bat");
            let target_bat = target_dir.join("uninstall-alcor.bat");
            if staged_bat.is_file() && target_bat.is_file() {
                let _ = fs::copy(&staged_bat, &target_bat);
            }
        }
        let _ = fs::remove_file(zip_path);
        let _ = fs::remove_file(pending_path);
    }

    if relaunch {
        let mut cmd = std::process::Command::new(target_exe);
        cmd.arg(UPDATED_ARG);
        if relaunch_hidden {
            cmd.arg("--hidden");
        }
        if let Some(dir) = target_exe.parent() {
            cmd.current_dir(dir);
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let _ = cmd.spawn();
    }

    replaced
}

fn run_portable_apply(args: &[std::ffi::OsString]) -> i32 {
    if args.len() < 4 || args.len() > 5 {
        return 87;
    }
    let Some(old_pid) = args[0].to_str().and_then(|s| s.parse::<u32>().ok()) else {
        return 87;
    };
    let target_exe = PathBuf::from(&args[1]);
    let zip_path = PathBuf::from(&args[2]);
    let pending_path = PathBuf::from(&args[3]);
    let hidden = args.get(4).is_some_and(|a| a == "--hidden");
    let Ok(self_exe) = std::env::current_exe() else {
        return 1;
    };
    if apply_portable_update(
        &self_exe,
        old_pid,
        &target_exe,
        &zip_path,
        &pending_path,
        true,
        hidden,
    )
    .is_ok()
    {
        0
    } else {
        1
    }
}

/// Extracts the downloaded portable ZIP and launches the extracted `alcor.exe`
/// in native `--alcor-apply-update` mode so it waits on our PID via Win32,
/// replaces the target executable without `cmd.exe`/`findstr`, and relaunches.
fn launch_portable_zip(app: &Host, ready: &Ready) -> Failure {
    {
        use std::io::Read;
        let Ok(mut f) = fs::File::open(&ready.path) else {
            return Failure::Changed;
        };
        let Ok(meta) = f.metadata() else {
            return Failure::Changed;
        };
        let mut magic = [0u8; 4];
        if meta.len() < 1024 || f.read_exact(&mut magic).is_err() || &magic != b"PK\x03\x04" {
            return Failure::Changed;
        }
    }

    let id = &app.config().identifier;
    // If running as a protected copy inside Program Files\Alcor Privileged
    // (Administrator startup or Task Manager replacement), replace the user's
    // real portable alcor.exe so the update persists cleanly.
    let target_exe = match crate::native_runtime::resolve_portable_exe(id) {
        Some(p) => p,
        None => match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => return Failure::io(&e),
        },
    };

    let Some(dir) = updates_dir(app) else {
        return Failure::Other {
            shown: tr!("updater.noDataFolder"),
            logged: "missing updates directory".into(),
        };
    };
    let stage_dir = dir.join(format!("stage-{}", ready.version));
    let staged_exe = match extract_portable_zip(&ready.path, &stage_dir) {
        Ok(path) => path,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Failure::io(&e);
        }
    };

    let hidden = app
        .get_window("main")
        .is_some_and(|w| !w.is_visible().unwrap_or(true));
    let mut cmd = std::process::Command::new(&staged_exe);
    cmd.arg(APPLY_PORTABLE_UPDATE_ARG)
        .arg(std::process::id().to_string())
        .arg(&target_exe)
        .arg(&ready.path)
        .arg(dir.join(PENDING));
    if hidden {
        cmd.arg("--hidden");
    }
    if let Some(stage_parent) = staged_exe.parent() {
        cmd.current_dir(stage_parent);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Err(e) = cmd.spawn() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Failure::io(&e);
    }

    crate::exit_now(app)
}

/// The kept installer, from its signature check until it has started. The
/// file stays open without write or delete sharing: it cannot be written,
/// renamed or replaced meanwhile, and no folder above it can be renamed
/// while it is open; a folder with something in it cannot become a
/// junction either. The installer starts from that real path rather than
/// the one it was opened by, where a link (the junction that moving AppData
/// to another drive leaves, say) can be pointed elsewhere at any time.
///
/// Not covered: after the last look (`Held::new`) and before the shell opens
/// the path, the file itself can still be made a reparse point, through a
/// handle that only writes attributes (share modes do not keep that out).
/// One that sends the open elsewhere, a symbolic link, takes the privilege
/// to create symbolic links or developer mode. Closing that gap would mean
/// starting the installer from a place the user cannot write, which only a
/// privileged helper could provide.
struct Held {
    _file: fs::File,
    /// The real path, in the form the shell is given.
    path: PathBuf,
}

impl Held {
    /// Holds `file`, opened by the path `opened`. Fails with
    /// ERROR_STOPPED_ON_SYMLINK where the real path passes a reparse point
    /// (a link's target can change while the file is open), or the file is
    /// no longer what that path leads to.
    fn new(file: fs::File, opened: &Path) -> std::io::Result<Self> {
        let real = final_path(&file)?;
        no_links_on(&real)?;
        let path = opened
            .file_name()
            .and_then(|name| launch_path(&real, name))
            .ok_or_else(linked)?;
        // Again, right before the installer starts.
        if final_path(&file)? != real || reparse_point(&file)? {
            return Err(linked());
        }
        Ok(Self { _file: file, path })
    }
}

/// Where an open file is, every link on the way resolved: `\\?\C:\…`, or
/// `\\?\UNC\…` on a network share.
fn final_path(file: &fs::File) -> std::io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFinalPathNameByHandleW,
        VOLUME_NAME_DOS,
    };
    let mut buffer = vec![0u16; 512];
    loop {
        let length = unsafe {
            GetFinalPathNameByHandleW(
                HANDLE(file.as_raw_handle()),
                &mut buffer,
                GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0),
            )
        } as usize;
        if length == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // A buffer too small gets the length it needs, the null included.
        if length < buffer.len() {
            buffer.truncate(length);
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer)));
        }
        buffer.resize(length, 0);
    }
}

/// Fails where a folder on the real path `real` is a reparse point, a link
/// or a volume mounted on a folder say: the open file keeps the folders from
/// being renamed, not a link's target from changing. Only attributes are
/// read, which takes no access a folder could deny and no handle that could
/// get in another program's way.
fn no_links_on(real: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    for folder in real.ancestors().skip(1) {
        let attributes = fs::symlink_metadata(folder)?.file_attributes();
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        {
            return Err(linked());
        }
    }
    Ok(())
}

/// Whether `file` is a reparse point. One set after the file was opened,
/// through a handle that only writes attributes (share modes do not keep
/// that out), can make its path lead elsewhere.
fn reparse_point(file: &fs::File) -> std::io::Result<bool> {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    Ok(file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
}

/// The real path `real` (`\\?\…`) in the usual form the shell is given:
/// only if that form leads to the same place (it drops the trailing dot of
/// a folder's name, for one) and the file is still called `name`, whose
/// type decides what the shell does with it.
fn launch_path(real: &Path, name: &std::ffi::OsStr) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let mut parts = real.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    let mut path = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            let mut unc = std::ffi::OsString::from(r"\\");
            unc.push(server);
            unc.push(r"\");
            unc.push(share);
            PathBuf::from(unc)
        }
        _ => return None,
    };
    path.extend(parts);
    let same = std::path::absolute(&path).is_ok_and(|usual| usual == path);
    let named = path
        .file_name()
        .is_some_and(|own| own.eq_ignore_ascii_case(name));
    (same && named).then_some(path)
}

/// Why a checked installer is not started: the way to it passes a link.
fn linked() -> std::io::Error {
    use windows::Win32::Foundation::ERROR_STOPPED_ON_SYMLINK;
    std::io::Error::from_raw_os_error(ERROR_STOPPED_ON_SYMLINK.0 as i32)
}

/// Whether the app was relaunched by an update started from the tray; clears the marker.
pub fn take_relaunch_hidden(app: &Host) -> bool {
    app.path()
        .app_local_data_dir()
        .map(|dir| fs::remove_file(dir.join(RELAUNCH_HIDDEN)).is_ok())
        .unwrap_or(false)
}

/// Opens the release page of `version` (the standalone exe updates by hand).
pub fn open_release_page(version: &str) -> Result<(), String> {
    #[cfg(feature = "offline")]
    {
        let _ = version;
        return Ok(());
    }
    #[cfg(not(feature = "offline"))]
    {
        if !version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        {
            return Err(tr!("updater.invalidVersion"));
        }
        crate::shell::open_url(&format!("{REPO}/releases/tag/v{version}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_of_the_installation_update_through_the_installer() {
        let installed = Path::new(r"C:Program FilesAlcoralcor.exe");
        let portable = Path::new(r"C:Downloadsalcor.exe");
        let copy = Path::new(r"C:UsersaAppDataLocaladminalcor-admin-1.exe");
        assert!(installed_image(installed, Some(installed), None, false));
        assert!(installed_image(
            Path::new(r"c:program filesalcorALCOR.EXE"),
            Some(installed),
            None,
            false
        ));
        assert!(!installed_image(portable, Some(installed), None, false));
        assert!(!installed_image(portable, None, None, false));
        assert!(installed_image(
            copy,
            Some(installed),
            Some(installed),
            false
        ));
        assert!(!installed_image(
            copy,
            Some(installed),
            Some(portable),
            false
        ));
        // A Task Manager interface copy follows whether an installation exists:
        // installed builds update through the installer, while portable builds
        // that enabled Task Manager replacement remain portable.
        assert!(installed_image(copy, Some(installed), None, true));
        assert!(!installed_image(copy, None, None, true));
    }

    /// Settings that could not be read at start keep a release build from
    /// looking for updates this run, and say so before any other reason.
    #[test]
    fn settings_unread_hold_back_the_update_checks() {
        assert!(disabled_reason(false, false, false).is_none());
        assert!(disabled_reason(false, false, true).is_some());
        assert_eq!(
            disabled_reason(true, true, true),
            disabled_reason(false, false, true)
        );
        assert_ne!(
            disabled_reason(true, false, false),
            disabled_reason(false, false, true)
        );
    }

    #[test]
    fn sources_follow_the_route() {
        let proxy = "https://example.org/";
        assert_eq!(
            sources(UpdateRoute::Direct, proxy),
            vec![ReleaseSource::GitHub]
        );
        assert_eq!(
            sources(UpdateRoute::Proxy, proxy),
            vec![ReleaseSource::Proxy(proxy.into())]
        );
        let auto = sources(UpdateRoute::Auto, PROXY_PRESETS[1]);
        assert_eq!(auto[0], ReleaseSource::GitHub);
        assert_eq!(auto[1], ReleaseSource::Proxy(PROXY_PRESETS[1].into()));
        assert_eq!(auto.len(), 1 + PROXY_PRESETS.len());
    }

    #[test]
    fn proxies_prefix_the_github_url() {
        let url = via(
            "https://github.com/a/b/x.json",
            Some("https://gh-proxy.com/"),
        )
        .unwrap();
        assert_eq!(
            url.as_str(),
            "https://gh-proxy.com/https://github.com/a/b/x.json"
        );
        assert_eq!(
            ReleaseSource::Proxy("https://gh-proxy.com/".into()).label(),
            "gh-proxy.com"
        );
        assert_eq!(ReleaseSource::GitHub.label(), "GitHub");
    }

    /// A proxy written into the settings by hand that makes no address is
    /// told in the interface's words, not the URL parser's.
    #[test]
    fn a_proxy_that_makes_no_address_is_told_as_such() {
        crate::catalog::register();
        let source = ReleaseSource::Proxy("contoso proxy/".into());
        let error = source.manifest(UpdateChannel::Stable).unwrap_err();
        assert_eq!(error, tr!("updater.proxyInvalid"));
        assert_ne!(error, "updater.proxyInvalid");
        assert_eq!(source.label(), "proxy");
    }

    /// Every kind of failed request has a text of its own in the interface's
    /// words, an error status with its code, never reqwest's English.
    #[test]
    fn a_failed_request_is_told_in_the_interfaces_words() {
        crate::catalog::register();
        let kinds = [
            RequestFailure::Timeout,
            RequestFailure::Dns,
            RequestFailure::Connect,
            RequestFailure::Status(404),
            RequestFailure::Interrupted,
            RequestFailure::Redirects,
            RequestFailure::Other,
        ];
        let texts = kinds.map(RequestFailure::text);
        for (i, (kind, text)) in kinds.iter().zip(&texts).enumerate() {
            assert!(!text.starts_with("updater."), "{kind:?} has no text");
            assert!(!texts[..i].contains(text), "{kind:?} is told like another");
        }
        assert!(RequestFailure::Status(503).text().contains("503"));
        // A request that cannot be built fails at once, offline.
        let error = reqwest::Client::new()
            .get("not an address")
            .build()
            .unwrap_err();
        assert_eq!(RequestFailure::of(&error), RequestFailure::Other);
        let error = Error::Reqwest(error);
        assert_ne!(describe(&error), error.to_string());
    }

    /// An error status from the server, as a proxy that lacks a file
    /// answers, is told by its code.
    #[test]
    fn an_error_status_is_told_by_its_code() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let error = runtime.block_on(async {
            reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .get(format!("http://{address}/"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap_err()
        });
        server.join().unwrap();
        assert_eq!(RequestFailure::of(&error), RequestFailure::Status(404));
    }

    #[test]
    fn mirrored_manifests_and_installers_fall_back_to_the_same_upstream_version() {
        let version = "1.2.3-beta.1";
        for arch in ["x64", "arm64"] {
            let upstream = Url::parse(&format!(
                "{REPO}/releases/download/v{version}/Alcor_{version}_{arch}-setup.exe"
            ))
            .unwrap();
            let mirror = ReleaseSource::Official
                .artifact_for(&upstream, version, arch)
                .unwrap();
            assert_eq!(mirror.host_str(), Some("dl.alcortask.com"));
            assert_eq!(
                ReleaseSource::GitHub
                    .artifact_for(&mirror, version, arch)
                    .unwrap(),
                upstream
            );
            assert_eq!(
                ReleaseSource::Proxy("https://example.org/".into())
                    .artifact_for(&mirror, version, arch)
                    .unwrap()
                    .as_str(),
                format!("https://example.org/{upstream}")
            );
            assert!(
                ReleaseSource::Official
                    .artifact_for(&upstream, "1.2.2", arch)
                    .is_err()
            );
        }
        for (channel, file) in [
            (UpdateChannel::Stable, "latest.json"),
            (UpdateChannel::Beta, "beta.json"),
        ] {
            assert_eq!(
                ReleaseSource::Official.manifest(channel).unwrap().as_str(),
                format!("{OFFICIAL_FEEDS}/{file}")
            );
            assert_eq!(
                ReleaseSource::GitHub.manifest(channel).unwrap().as_str(),
                format!("{REPO}/releases/latest/download/{file}")
            );
        }
    }

    /// The direct route connects to GitHub alone. A manifest that names
    /// another host (one a proxy answered with, say) fails on it, before any
    /// request; proxies keep their own host.
    #[test]
    fn a_direct_download_goes_to_github_only() {
        let (version, arch) = ("1.2.3", "x64");
        let file = format!("Alcor_{version}_{arch}-setup.exe");
        let upstream = Url::parse(&format!("{REPO}/releases/download/v{version}/{file}")).unwrap();
        let mirror = Url::parse(&format!("{OFFICIAL_DOWNLOADS}/v{version}/{file}")).unwrap();
        for original in [&upstream, &mirror] {
            assert_eq!(
                ReleaseSource::GitHub
                    .artifact_for(original, version, arch)
                    .unwrap(),
                upstream
            );
        }
        let foreign = [
            format!("https://downloads.example.net/v{version}/{file}"),
            format!("https://github.com.example.net/v{version}/{file}"),
            // The mirror, but not this release's entry there.
            format!("{OFFICIAL_DOWNLOADS}/v1.2.2/{file}"),
        ];
        for original in foreign.map(|url| Url::parse(&url).unwrap()) {
            assert!(
                ReleaseSource::GitHub
                    .artifact_for(&original, version, arch)
                    .is_err(),
                "{original}"
            );
            assert!(
                ReleaseSource::Official
                    .artifact_for(&original, version, arch)
                    .is_err()
            );
            let proxied = ReleaseSource::Proxy("https://example.org/".into())
                .artifact_for(&original, version, arch)
                .unwrap();
            assert_eq!(proxied.host_str(), Some("example.org"));
        }
    }

    #[test]
    fn proxy_addresses_are_checked() {
        assert_eq!(
            normalize_proxy(" https://p.example ").unwrap(),
            "https://p.example/"
        );
        assert_eq!(
            normalize_proxy("https://p.example/gh/").unwrap(),
            "https://p.example/gh/"
        );
        assert!(normalize_proxy("http://p.example/").is_err());
        assert!(normalize_proxy("https://p.example/?u=").is_err());
        assert!(normalize_proxy("p.example").is_err());
    }

    #[test]
    fn kept_installers_have_plain_names() {
        assert_eq!(
            file_name_for("0.2.0-beta.1", "x64").as_deref(),
            Some("Alcor_0.2.0-beta.1_x64-setup.exe")
        );
        assert_eq!(
            file_name_for("0.2.0-beta.1", "arm64").as_deref(),
            Some("Alcor_0.2.0-beta.1_arm64-setup.exe")
        );
        assert_eq!(file_name("../x"), None);
        assert_eq!(file_name("1.0\\x"), None);
        assert_eq!(file_name(""), None);
    }

    // Signed with throwaway keys, never a release key.
    use crate::update_signature::tests::{DATA, DATA_SIG, TEST_KEY, keys, pq_key};
    use crate::update_signature::verify_signed;
    /// `DATA`, signed without a version.
    const DATA_SIG_UNVERSIONED: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRUTFnZVdheU5zTEUvbURUZlN0SGlaRGdENVVoNkhHR0N2WDhFeTNQTXc4d2w1YWowTER1QmpvL0pNck51L3YxTmkwOUtid0ZWa0tmL1JxRFA2MlFXR3pBU3IwNGhXUWd3PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkyMTg2NDgwCWZpbGU6ZGF0YS5iaW4KMW56UFRSTUlyNC9wcFI5aS8wd09xcVZPemp5K2c2VFVwU09CMWRpelpEMlFlSG0yc1ZEMnoxanNYcmROUUd4VFhKeTM2YkxhRTRyMjQyOUFuM0lHRGc9PQo=";
    const NOTES: &str = r####"{"version":"1.2.3","releases":[{"version":"1.2.3","date":"2026-10-20","notes":"### Fixes\n\n- A fix"},{"version":"1.2.2","date":"2026-10-01","notes":"- Older"}]}"####;
    /// `NOTES`, signed for version 1.2.3.
    const NOTES_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRUTFnZVdheU5zTE5IZ3o5cVhFN0RzaEV0U2dYM0ZsMXlQMHZodjhlNThjdG9NT2Fnb1JDSEVROWpTRG9CWWwrY0RZd1hkeWhZOHlYVmJnUklaaFRXZjFJcEt2UHZLbXdVPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkyMTg2NDkxCWZpbGU6bm90ZXMuanNvbgl2ZXJzaW9uOjEuMi4zCjlrWXp3SUNUazB3MGJ2ZmI5L1psVUtKUkhHMjFRQ1Z3SzhJOVlUT05rUWl5Zmg2Z2VHaU52aFE3YXY3RG9TYm5yNEYxWHJiQWhONUxJc21oMWkrSEFnPT0K";

    #[test]
    fn signatures_cover_the_data_and_the_version() {
        assert!(verify_signed(DATA, DATA_SIG, TEST_KEY, "1.2.3").is_ok());
        assert!(verify_signed(DATA, DATA_SIG, TEST_KEY, "v1.2.3").is_ok());
        assert!(verify_signed(b"argus signed datA", DATA_SIG, TEST_KEY, "1.2.3").is_err());
        // Another version's signature cannot vouch for this one.
        assert!(verify_signed(DATA, DATA_SIG, TEST_KEY, "1.2.4").is_err());
        assert!(verify_signed(DATA, DATA_SIG_UNVERSIONED, TEST_KEY, "1.2.3").is_err());
        assert!(verify_signed(DATA, "not base64", TEST_KEY, "1.2.3").is_err());
    }

    fn notes(text: &str, pq_signature: Option<String>) -> SignedNotes {
        SignedNotes {
            release_notes: text.into(),
            signature: NOTES_SIG.into(),
            pq_signature,
        }
    }

    #[test]
    fn release_notes_show_only_when_signed() {
        let keys = keys(None, false);
        let signed = notes(NOTES, None);
        let releases = open_notes(&signed, &keys, "1.2.3").unwrap();
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].version, "1.2.3");
        assert_eq!(releases[1].notes, "- Older");
        assert!(open_notes(&signed, &keys, "1.2.4").is_err());

        let altered = notes(&NOTES.replace("A fix", "A fiX"), None);
        assert!(open_notes(&altered, &keys, "1.2.3").is_err());
        assert!(notes_for(Some(&signed), &keys, "1.2.3").is_some());
        assert!(notes_for(Some(&altered), &keys, "1.2.3").is_none());
        assert!(notes_for(None, &keys, "1.2.3").is_none());

        let manifest = serde_json::json!({
            "version": "1.2.3",
            "alcor": { "releaseNotes": NOTES, "signature": NOTES_SIG },
        });
        let found = signed_notes(&manifest).unwrap();
        assert_eq!(found.release_notes, NOTES);
        assert_eq!(found.pq_signature, None);
        assert!(signed_notes(&serde_json::json!({ "version": "1.2.3" })).is_none());
    }

    #[test]
    fn release_notes_carry_their_post_quantum_signature() {
        let pq = pq_key();
        let required = keys(Some(&pq), true);
        let signature = pq
            .sign(Artifact::ReleaseNotes, "1.2.3", NOTES.as_bytes())
            .unwrap();
        let manifest = serde_json::json!({
            "version": "1.2.3",
            "alcor": { "releaseNotes": NOTES, "signature": NOTES_SIG, "pqSignature": signature },
        });
        let found = signed_notes(&manifest).unwrap();
        assert!(open_notes(&found, &required, "1.2.3").is_ok());
        // An installer's signature does not vouch for the notes.
        let installer = pq.sign(INSTALLER, "1.2.3", NOTES.as_bytes()).unwrap();
        assert!(open_notes(&notes(NOTES, Some(installer)), &required, "1.2.3").is_err());
        assert!(open_notes(&notes(NOTES, None), &required, "1.2.3").is_err());
        // Until they are required, notes without one still show.
        assert!(open_notes(&notes(NOTES, None), &keys(Some(&pq), false), "1.2.3").is_ok());
    }

    /// A post-quantum signature that is not text counts as none, as an
    /// installer's does: the notes still show while such signatures are
    /// optional, and not once they are required. The notes and their
    /// minisign signature must still be text.
    #[test]
    fn a_malformed_optional_post_quantum_signature_leaves_the_notes() {
        use serde_json::json;
        let pq = pq_key();
        for wrong in [json!(true), json!(1), json!(["x"]), json!({}), json!(null)] {
            let manifest = json!({
                "version": "1.2.3",
                "alcor": { "releaseNotes": NOTES, "signature": NOTES_SIG, "pqSignature": wrong },
            });
            let found = signed_notes(&manifest);
            assert!(
                found
                    .as_ref()
                    .is_some_and(|notes| notes.pq_signature.is_none()),
                "{wrong}"
            );
            assert!(notes_for(found.as_ref(), &keys(Some(&pq), false), "1.2.3").is_some());
            assert!(notes_for(found.as_ref(), &keys(Some(&pq), true), "1.2.3").is_none());
        }
        for alcor in [
            json!({ "releaseNotes": 1, "signature": NOTES_SIG }),
            json!({ "releaseNotes": NOTES, "signature": true }),
            json!({ "releaseNotes": NOTES }),
            json!("notes"),
        ] {
            let manifest = json!({ "version": "1.2.3", "alcor": alcor });
            assert!(signed_notes(&manifest).is_none(), "{alcor}");
        }
    }

    #[test]
    fn kept_installer_records_keep_their_signatures() {
        // Written by a release before post-quantum signatures: still read.
        let old: Pending = serde_json::from_str(
            r#"{"version":"1.2.3","channel":"stable","file":"Alcor_1.2.3_x64-setup.exe","signature":"s","date":null,"signedNotes":null,"source":null}"#,
        )
        .unwrap();
        assert_eq!(old.pq_signature, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("pqSignature"));
        let kept = Pending {
            pq_signature: Some("pq".into()),
            signed_notes: Some(notes(NOTES, Some("notes pq".into()))),
            ..old
        };
        let again: Pending = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
        assert_eq!(again.pq_signature.as_deref(), Some("pq"));
        assert_eq!(
            again.signed_notes.unwrap().pq_signature.as_deref(),
            Some("notes pq")
        );
    }

    #[test]
    fn release_notes_carry_their_translations() {
        let payload: NotesPayload = serde_json::from_str(
            r#"{"version":"1.2.3","releases":[
                {"version":"1.2.3","date":"2026-10-21","notes":"- 修复","translations":{"en-US":"- A fix"}},
                {"version":"1.2.2","date":"2026-10-12","notes":"- 旧版"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(payload.releases[0].translations["en-US"], "- A fix");
        // Notes signed before translations existed still read.
        assert!(payload.releases[1].translations.is_empty());
        // The interface gets them; an entry without any has no field for them.
        let sent = serde_json::to_value(&payload.releases).unwrap();
        assert_eq!(sent[0]["translations"]["en-US"], "- A fix");
        assert!(sent[1].get("translations").is_none());
    }

    #[test]
    fn the_log_gets_fixed_words_in_any_interface_language() {
        // The dialog's text (`describe`) is in the interface language; the log
        // classifies the error itself.
        for (error, logged) in [
            (Error::MissingSignedVersion, SIGNATURE),
            (Error::Minisign, SIGNATURE),
            (Error::ReleaseNotFound, "not found"),
            (Error::Prerelease, "a prerelease for the stable channel"),
        ] {
            assert_eq!(cause(&error), logged);
        }
        assert_eq!(
            verify_signed(DATA, DATA_SIG, TEST_KEY, "1.2.4"),
            Err(SIGNATURE)
        );
        let altered = notes(&NOTES.replace("A fix", "A fiX"), None);
        assert_eq!(
            open_notes(&altered, &keys(None, false), "1.2.3").err(),
            Some(SIGNATURE)
        );

        // An installer that did not start: its error code, never the system's
        // message around it.
        let Failure::Other { logged, .. } = Failure::io(&std::io::Error::from_raw_os_error(5))
        else {
            panic!("an io error is another failure");
        };
        assert_eq!(logged, "access denied (os error 5)");
        let e = windows::core::Error::from_hresult(windows::core::HRESULT(0x8007_0002_u32 as i32));
        let Failure::Other { logged, .. } = Failure::system(&e) else {
            panic!("a Windows error is another failure");
        };
        assert_eq!(logged, "not found (os error 2)");
    }

    fn ready(version: &str) -> Inner {
        let mut inner = Inner::new(UpdateStatus {
            state: UpdatePhase::Ready,
            version: Some(version.into()),
            ..Default::default()
        });
        inner.ready = Some(Ready {
            version: version.into(),
            path: PathBuf::from(version),
            signature: String::new(),
            pq_signature: None,
            portable_zip: false,
        });
        inner
    }

    #[test]
    fn a_check_drops_what_it_finds_after_a_channel_switch_and_looks_again() {
        let mut inner = ready("0.2.0");
        let first = inner.begin_check().unwrap();
        assert_eq!(inner.begin_check(), None, "one check at a time");
        // Switching channels while it fetches: the kept update goes, and the
        // check's result for the old channel no longer applies.
        assert!(inner.reset());
        assert!(inner.ready.is_none());
        assert_eq!(inner.status.state, UpdatePhase::Checking);
        assert!(!inner.current(first));
        // It runs again for the new channel, then ends.
        let second = inner.end_check(first).unwrap();
        assert!(inner.current(second));
        assert_eq!(inner.end_check(second), None);
        assert_eq!(inner.begin_check(), Some(second));
        assert_eq!(inner.end_check(second), None);
        // With no check running, a reset just goes idle.
        assert!(inner.reset());
        assert_eq!(inner.status.state, UpdatePhase::Idle);
    }

    #[test]
    fn checks_and_resets_leave_a_starting_installer_alone() {
        let mut inner = ready("0.2.0");
        let generation = inner.begin_check().unwrap();
        let installing = inner.start_install().unwrap();
        assert_eq!(installing.version, "0.2.0");
        assert_eq!(inner.status.state, UpdatePhase::Installing);
        assert!(inner.start_install().is_none(), "installing already");
        // A newer release found by the quiet check meanwhile is not applied,
        // nor taken as the offer to fall back to.
        assert!(!inner.current(generation));
        assert!(!inner.reset());
        assert_eq!(inner.end_check(generation), None);
        // The administrator prompt declined: the same update offered again.
        inner.install_failed(false, None);
        assert_eq!(inner.status.state, UpdatePhase::Ready);
        assert_eq!(inner.status.version.as_deref(), Some("0.2.0"));
        assert_eq!(inner.ready.as_ref().unwrap().version, "0.2.0");
        // Only an installing state is ended by the install.
        inner.install_failed(true, Some("changed".into()));
        assert_eq!(inner.status.state, UpdatePhase::Ready);
        inner.start_install().unwrap();
        inner.install_failed(true, Some("changed".into()));
        assert_eq!(inner.status.state, UpdatePhase::Error);
        assert!(inner.ready.is_none());
    }

    /// A check that finds an older release than the installer kept, still
    /// newer than this copy (the manifest went back: the kept release was
    /// withdrawn), offers the kept one no more, even when the older release
    /// then fails to download. A newer release's failed download leaves the
    /// kept one offered.
    #[test]
    fn a_withdrawn_release_is_not_offered_again() {
        let found = |version: &str| UpdateStatus {
            version: Some(version.into()),
            ..Default::default()
        };
        let mut inner = ready("0.9.0");
        let taken = take_up(&mut inner, found("0.8.0"), "", false, false);
        assert!(taken.download);
        assert!(taken.withdrawn, "its files go too");
        download_failed(&mut inner, taken.previous, "failed".into());
        assert_eq!(
            (inner.status.state, inner.status.version.as_deref()),
            (UpdatePhase::Error, Some("0.8.0"))
        );
        assert!(inner.ready.is_none());
        assert!(inner.start_install().is_none());

        let mut inner = ready("0.8.0");
        let taken = take_up(&mut inner, found("0.9.0"), "", false, false);
        assert!(taken.download);
        assert!(!taken.withdrawn);
        download_failed(&mut inner, taken.previous, "failed".into());
        assert_eq!(
            (inner.status.state, inner.status.version.as_deref()),
            (UpdatePhase::Ready, Some("0.8.0"))
        );
        assert_eq!(inner.start_install().unwrap().version, "0.8.0");

        // The kept release found again: nothing to download.
        let mut inner = ready("0.8.0");
        let taken = take_up(&mut inner, found("0.8.0"), "", false, false);
        assert!(!taken.download && !taken.withdrawn);
        assert_eq!(inner.status.state, UpdatePhase::Ready);

        // Portable copy with a portable ZIP asset downloads in-app instead of opening browser.
        let mut portable = Inner::new(UpdateStatus {
            portable: true,
            ..Default::default()
        });
        let taken = take_up(&mut portable, found("1.1.0"), "", false, true);
        assert!(taken.download);
        assert_eq!(portable.status.state, UpdatePhase::Downloading);

        // Portable copy without a portable ZIP asset still offers release-page Available.
        let mut portable_page = Inner::new(UpdateStatus {
            portable: true,
            ..Default::default()
        });
        let taken = take_up(&mut portable_page, found("1.1.0"), "", true, false);
        assert!(!taken.download);
        assert_eq!(portable_page.status.state, UpdatePhase::Available);

        // Another build of the kept release, which ranks the same: not a
        // withdrawal, so the kept one stays offered should it fail.
        let mut inner = ready("0.9.0+2");
        let taken = take_up(&mut inner, found("0.9.0+1"), "", false, false);
        assert!(taken.download);
        assert!(!taken.withdrawn);
        download_failed(&mut inner, taken.previous, "failed".into());
        assert_eq!(
            (inner.status.state, inner.status.version.as_deref()),
            (UpdatePhase::Ready, Some("0.9.0+2"))
        );
    }

    /// A check waits until the installer kept from the last run is read
    /// back (`start`), so that it can withdraw that installer as well.
    #[test]
    fn checks_wait_for_the_kept_installer() {
        use futures_util::FutureExt;
        let updates = Updates(
            Mutex::new(Inner::new(UpdateStatus::default())),
            tokio::sync::watch::Sender::new(false),
        );
        let mut waiting = Box::pin(restored(&updates));
        assert!(waiting.as_mut().now_or_never().is_none());
        *updates.0.lock().unwrap() = ready("0.9.0");
        updates.1.send_replace(true);
        assert!(waiting.now_or_never().is_some());
        let mut inner = updates.0.lock().unwrap();
        let found = UpdateStatus {
            version: Some("0.8.0".into()),
            ..Default::default()
        };
        assert!(take_up(&mut inner, found, "", false, false).withdrawn);
        drop(inner);
        // Later checks do not wait.
        assert!(Box::pin(restored(&updates)).now_or_never().is_some());
    }

    /// Without the updater's thread (none could be made), nothing reads the
    /// kept installer back, so checks do not wait for it.
    #[test]
    fn checks_do_not_wait_without_the_updater_thread() {
        use futures_util::FutureExt;
        let updates = Updates(
            Mutex::new(Inner::new(UpdateStatus::default())),
            tokio::sync::watch::Sender::new(false),
        );
        // No thread can reserve a stack this large.
        let builder = std::thread::Builder::new().stack_size(1 << 62);
        spawn_worker(builder, &updates, || {});
        assert!(Box::pin(restored(&updates)).now_or_never().is_some());
    }

    #[test]
    fn versions_compare_as_semver() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("0.2.0", "0.2.0-beta.2"));
        assert!(newer("0.2.0-beta.10", "0.2.0-beta.2"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
        assert!(!newer("x", "0.1.0"));
    }

    /// The stable channel offers releases alone: an installer kept for a
    /// prerelease is not offered there either (a manifest naming one fails
    /// its source, `update_transport`). The beta channel takes both.
    #[test]
    fn the_stable_channel_takes_no_prereleases() {
        let (stable, beta) = (UpdateChannel::Stable, UpdateChannel::Beta);
        assert!(offers(stable, "1.2.3"));
        assert!(offers(stable, "1.2.3+583.g4c638d7"));
        assert!(!offers(stable, "1.2.3-beta.1"));
        assert!(!offers(stable, "1.2.3-583"));
        assert!(offers(beta, "1.2.3-beta.1"));
        assert!(offers(beta, "1.2.3"));

        let kept = |version: &str, channel| Pending {
            version: version.into(),
            channel,
            file: file_name(version).unwrap(),
            signature: String::new(),
            pq_signature: None,
            date: None,
            signed_notes: None,
            plain_notes: None,
            portable_zip: false,
            source: None,
        };
        assert!(restorable(&kept("999.0.0", stable), stable));
        assert!(!restorable(&kept("999.0.0-beta.1", stable), stable));
        assert!(restorable(&kept("999.0.0-beta.1", beta), beta));
        assert!(restorable(&kept("999.0.0", beta), beta));
        // Kept in the other channel, or no newer than this copy.
        assert!(!restorable(&kept("999.0.0", beta), stable));
        assert!(!restorable(&kept("0.0.1", stable), stable));
    }

    /// A folder of its own for one test, removed with what is in it.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let root = std::env::temp_dir().join(format!("alcor-{test}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        /// `<folder>\updates\<name>`, written with `content`.
        fn installer(&self, folder: &str, name: &str, content: &[u8]) -> PathBuf {
            let updates = self.0.join(folder).join("updates");
            fs::create_dir_all(&updates).unwrap();
            let path = updates.join(name);
            fs::write(&path, content).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            // Links are removed, never followed.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn set_reparse_point(path: &Path, access: u32, data: &[u8]) {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::IO::DeviceIoControl;
        let handle = fs::OpenOptions::new()
            .access_mode(access)
            // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
            .custom_flags(0x0220_0000)
            .open(path)
            .unwrap();
        let mut returned = 0;
        unsafe {
            DeviceIoControl(
                HANDLE(handle.as_raw_handle()),
                // FSCTL_SET_REPARSE_POINT
                0x0009_00a4,
                Some(data.as_ptr().cast()),
                data.len() as u32,
                None,
                0,
                Some(&mut returned),
                None,
            )
        }
        .unwrap();
    }

    /// Makes `link` a directory junction to `target`, or points it there
    /// again: a junction needs no privilege, unlike a symbolic link.
    fn junction(link: &Path, target: &Path) {
        let _ = fs::create_dir(link);
        let substitute: Vec<u16> = format!(r"\??\{}", target.display())
            .encode_utf16()
            .collect();
        let length = (substitute.len() * 2) as u16;
        // IO_REPARSE_TAG_MOUNT_POINT, then the name offsets and lengths.
        let mut data = 0xa000_0003u32.to_le_bytes().to_vec();
        for value in [length + 12, 0, 0, length, length + 2, 0] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        for value in substitute.into_iter().chain([0, 0]) {
            data.extend_from_slice(&value.to_le_bytes());
        }
        // GENERIC_WRITE
        set_reparse_point(link, 0x4000_0000, &data);
    }

    /// Opens the installer as `launch` does.
    fn open_installer(path: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0)
            .open(path)
            .unwrap()
    }

    /// The installer starts from where the checked file is: a link on the
    /// way there (the junction that moving AppData leaves, say) can be
    /// pointed elsewhere after the check. The open file keeps itself and
    /// the folders on its real path in place, with no handle on them.
    #[test]
    fn the_installer_that_starts_is_the_one_checked() {
        let scratch = Scratch::new("update-launch");
        let name = "Alcor_1.2.3_x64-setup.exe";
        scratch.installer("real", name, b"checked");
        scratch.installer("other", name, b"swapped");
        let link = scratch.0.join("link");
        junction(&link, &scratch.0.join("real"));
        let opened = link.join("updates").join(name);
        let held = Held::new(open_installer(&opened), &opened).unwrap();

        junction(&link, &scratch.0.join("other"));
        assert_eq!(fs::read(&opened).unwrap(), b"swapped");
        assert_eq!(fs::read(&held.path).unwrap(), b"checked");
        assert!(fs::rename(scratch.0.join("real"), scratch.0.join("moved")).is_err());
        let updates = held.path.parent().unwrap();
        assert!(fs::rename(updates, updates.with_file_name("moved")).is_err());
        assert!(
            fs::OpenOptions::new()
                .append(true)
                .open(&held.path)
                .is_err()
        );
    }

    /// A folder on the real path that is a link fails: its target could
    /// change while the file is open.
    #[test]
    fn folders_that_are_links_are_refused() {
        let scratch = Scratch::new("update-folders");
        let name = "Alcor_1.2.3_x64-setup.exe";
        let real = fs::canonicalize(scratch.installer("real", name, b"checked")).unwrap();
        no_links_on(&real).unwrap();
        junction(&scratch.0.join("link"), &scratch.0.join("real"));
        let through = fs::canonicalize(&scratch.0)
            .unwrap()
            .join("link")
            .join("updates")
            .join(name);
        assert_eq!(
            no_links_on(&through).unwrap_err().raw_os_error(),
            linked().raw_os_error()
        );
    }

    /// The shell gets the real path in its usual form, as long as that form
    /// leads to the same place and still names the installer.
    #[test]
    fn the_shell_gets_the_real_path_in_its_usual_form() {
        let name = std::ffi::OsStr::new("Alcor_1.2.3_x64-setup.exe");
        let usual = |real: &str| launch_path(Path::new(real), name);
        for (real, expected) in [
            (
                r"\\?\C:\Users\a\AppData\Local\dev.alcor.taskmanager\updates\Alcor_1.2.3_x64-setup.exe",
                r"C:\Users\a\AppData\Local\dev.alcor.taskmanager\updates\Alcor_1.2.3_x64-setup.exe",
            ),
            // AppData moved to another drive, or kept on a network share.
            (
                r"\\?\D:\Local\updates\Alcor_1.2.3_x64-setup.exe",
                r"D:\Local\updates\Alcor_1.2.3_x64-setup.exe",
            ),
            (
                r"\\?\UNC\server\share\Local\updates\Alcor_1.2.3_x64-setup.exe",
                r"\\server\share\Local\updates\Alcor_1.2.3_x64-setup.exe",
            ),
            (
                r"\\?\C:\updates\alcor_1.2.3_X64-SETUP.EXE",
                r"C:\updates\alcor_1.2.3_X64-SETUP.EXE",
            ),
        ] {
            assert_eq!(usual(real).as_deref(), Some(Path::new(expected)), "{real}");
        }
        for real in [
            // Another name: the shell would take it for another type of file.
            r"\\?\C:\updates\Alcor_1.2.3_x64-setup.scr",
            // In the usual form the folder "a." is "a", another folder.
            r"\\?\C:\a.\updates\Alcor_1.2.3_x64-setup.exe",
            // No usual form.
            r"\\?\Volume{6ec3ebe2-0000-0000-0000-100000000000}\updates\Alcor_1.2.3_x64-setup.exe",
            r"C:\updates\Alcor_1.2.3_x64-setup.exe",
        ] {
            assert_eq!(usual(real), None, "{real}");
        }
    }

    /// A file that became a reparse point after it was opened may lead
    /// elsewhere by its path: it is not started.
    #[test]
    fn an_installer_turned_into_a_link_is_not_started() {
        let scratch = Scratch::new("update-tagged");
        let path = scratch.installer("real", "Alcor_1.2.3_x64-setup.exe", b"checked");
        let file = open_installer(&path);
        // A third-party tag no filter handles, set through a handle that
        // only writes attributes: share modes do not keep that out.
        let mut data = 0x0000_1234u32.to_le_bytes().to_vec();
        data.extend_from_slice(&4u16.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&[0x41; 16]);
        data.extend_from_slice(b"test");
        // FILE_WRITE_ATTRIBUTES
        set_reparse_point(&path, 0x0100, &data);
        assert!(Held::new(file, &path).is_err());
    }

    #[test]
    fn replace_portable_binary_handles_read_locked_target() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

        let scratch = Scratch::new("portable-locked");
        let staged = scratch.0.join("staged.exe");
        let target = scratch.0.join("alcor.exe");
        fs::write(&staged, b"MZ_NEW_BINARY").unwrap();
        fs::write(&target, b"MZ_OLD_BINARY").unwrap();

        // Simulate a transient reader/AV scanner blocking overwrite but permitting rename.
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
            .open(&target)
            .unwrap();
        replace_portable_binary(&staged, &target).unwrap();
        drop(lock);

        assert_eq!(fs::read(&target).unwrap(), b"MZ_NEW_BINARY");
    }

    #[test]
    fn portable_zip_extract_and_hot_replace_end_to_end() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let scratch = Scratch::new("portable-e2e");
        // Include Chinese characters, spaces, and '&' to prove native Win32 paths
        // never suffer from cmd.exe quoting or code-page corruption.
        let app_dir = scratch.0.join("Alcor 更新 & 测试");
        let updates_dir = app_dir.join("data").join("updates");
        let pkg_src = scratch.0.join("pkg-src");
        fs::create_dir_all(&updates_dir).unwrap();
        fs::create_dir_all(&pkg_src).unwrap();

        // Seed existing portable installation + user settings that must survive the update.
        let target_exe = app_dir.join("alcor.exe");
        let target_bat = app_dir.join("uninstall-alcor.bat");
        let user_settings = app_dir.join("data").join("settings.json");
        let mut old_pe = b"MZ_OLD_V100".to_vec();
        old_pe.resize(128, b'A');
        fs::write(&target_exe, &old_pe).unwrap();
        fs::write(&target_bat, b"OLD_UNINSTALL").unwrap();
        fs::write(&user_settings, br#"{"keep":true}"#).unwrap();

        // Build a real ZIP archive containing the new portable payload.
        let mut new_pe = b"MZ_NEW_V101".to_vec();
        new_pe.resize(128, b'B');
        fs::write(pkg_src.join("alcor.exe"), &new_pe).unwrap();
        fs::write(pkg_src.join("uninstall-alcor.bat"), b"NEW_UNINSTALL").unwrap();
        let zip_path = updates_dir.join("Alcor_1.0.1_portable.zip");
        let pending_path = updates_dir.join(PENDING);
        fs::write(&pending_path, b"{}").unwrap();

        let sys_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let tar_exe = sys_root.join(r"System32\tar.exe");
        let pack_status = std::process::Command::new(&tar_exe)
            .args(["-a", "-cf"])
            .arg(&zip_path)
            .arg("-C")
            .arg(&pkg_src)
            .args(["alcor.exe", "uninstall-alcor.bat"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        assert!(pack_status.success(), "tar pack failed");

        // 1. Verify real extraction & PE validation via `extract_portable_zip`.
        let stage_dir = updates_dir.join("stage-1.0.1");
        let staged_exe = extract_portable_zip(&zip_path, &stage_dir).unwrap();
        assert_eq!(fs::read(&staged_exe).unwrap(), new_pe);

        // 2. Spawn a short-lived dummy process, wait on its PID via Win32
        //    OpenProcess(SYNCHRONIZE) + WaitForSingleObject, and apply natively.
        let mut dummy = std::process::Command::new(sys_root.join(r"System32\ping.exe"))
            .args(["-n", "2", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let dummy_pid = dummy.id();
        let waiter = std::thread::spawn(move || {
            let _ = dummy.wait();
        });

        apply_portable_update(
            &staged_exe,
            dummy_pid,
            &target_exe,
            &zip_path,
            &pending_path,
            false,
            false,
        )
        .unwrap();
        waiter.join().unwrap();

        // 3. Assert hot-swap succeeded cleanly with Chinese + space + '&' path
        //    and preserved user data without spawning cmd.exe or findstr.
        assert_eq!(fs::read(&target_exe).unwrap(), new_pe);
        assert_eq!(fs::read(&target_bat).unwrap(), b"NEW_UNINSTALL");
        assert_eq!(fs::read(&user_settings).unwrap(), br#"{"keep":true}"#);
        assert!(!zip_path.exists());
        assert!(!pending_path.exists());
    }
}
