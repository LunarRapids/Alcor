//! Application services and local notifications, independent of a browser runtime.
use crate::{
    AppState, HistoryDir, Latest,
    hotkey::HotkeyState,
    settings::SettingsStore,
    update_state::{UpdateStatus, Updates},
};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI32, AtomicIsize, Ordering},
    },
};
pub use url::Url;
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

pub type Result<T> = anyhow::Result<T>;
pub use alcor_app::channel::Channel;
pub struct Config {
    pub identifier: String,
}
pub struct Package {
    pub name: String,
}
#[derive(Clone)]
pub struct Paths {
    id: String,
}
impl Paths {
    pub(crate) fn new(identifier: String) -> Self {
        Self { id: identifier }
    }
}
/// Test identities may keep their folders below a root of their own, so that a
/// sandbox without access to the real application-data folders can run them.
const TEST_DATA_ROOT: &str = "ALCOR_TEST_DATA_ROOT";
/// Persists or loads the portable Alcor root directory under `HKCU\Software\Alcor\PortableRoot`
/// so elevated/Task Manager copies (`alcor-admin.exe`, `alcor-taskmgr-ui.exe`) always resolve
/// the user's real portable `data/` folder instead of creating a separate empty `data/` folder
/// inside `Program Files\Alcor Privileged`.
pub(crate) fn portable_root_registry(write: Option<&std::path::Path>) -> Option<PathBuf> {
    use windows::Win32::System::Registry::*;
    use windows::core::PCWSTR;
    let subkey: Vec<u16> = "Software\\Alcor\0".encode_utf16().collect();
    let value_name: Vec<u16> = "PortableRoot\0".encode_utf16().collect();
    if let Some(dir) = write {
        let mut hkey = HKEY::default();
        let ok = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
            .is_ok()
        };
        if ok {
            let mut wide: Vec<u16> = dir.to_string_lossy().encode_utf16().collect();
            wide.push(0);
            let bytes =
                unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
            let _ = unsafe {
                RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), None, REG_SZ, Some(bytes))
            };
            let _ = unsafe { RegCloseKey(hkey) };
        }
        return Some(dir.to_path_buf());
    }
    let mut hkey = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
        .is_err()
    } {
        return None;
    }
    let mut kind = REG_NONE;
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
        .is_ok()
    };
    let _ = unsafe { RegCloseKey(hkey) };
    if !ok || !matches!(kind, REG_SZ | REG_EXPAND_SZ) || size < 2 {
        return None;
    }
    let words = (size as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..words])
        .trim_end_matches('\0')
        .to_owned();
    let path = PathBuf::from(text);
    path.is_dir().then_some(path)
}

/// Resolves the user's real portable `alcor.exe` path even when running from a
/// protected copy (`alcor-admin.exe` or `alcor-taskmgr-ui.exe`).
pub(crate) fn resolve_portable_exe(id: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let is_protected_copy =
        alcor_service::admin::is_copy(&exe, id) || alcor_service::taskmgr::is_interface_copy(&exe);
    if !is_protected_copy {
        if let Some(parent) = exe.parent() {
            let _ = portable_root_registry(Some(parent));
        }
        return Some(exe);
    }
    if let Some(src) = alcor_service::admin::source(id).filter(|p| p.is_file()) {
        return Some(src);
    }
    if let Some(root) = portable_root_registry(None) {
        let candidate = root.join("alcor.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(inst) = installed_exe_from_registry(alcor_app::config::product_name()) {
        return Some(inst);
    }
    Some(exe)
}

/// Reads an installed `alcor.exe` path from HKLM Uninstall metadata without
/// coupling `native_runtime` to `autostart`.
fn installed_exe_from_registry(product: &str) -> Option<PathBuf> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_NONE, REG_SZ, RegCloseKey,
        RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::PCWSTR;
    let subkey: Vec<u16> =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{product}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
    let mut hkey = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
    } {
        return None;
    }
    let read_val = |name: &str| -> Option<String> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut kind = REG_NONE;
        let mut buf = [0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wide.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut size),
            )
            .is_ok()
        };
        if !ok || !matches!(kind, REG_SZ | REG_EXPAND_SZ) || size < 2 {
            return None;
        }
        let words = (size as usize / 2).min(buf.len());
        Some(
            String::from_utf16_lossy(&buf[..words])
                .trim_end_matches('\0')
                .to_owned(),
        )
    };
    let dir = read_val("InstallLocation");
    let bin = read_val("MainBinaryName");
    let _ = unsafe { RegCloseKey(hkey) };
    let dir = dir?;
    let bin = bin?;
    if dir.is_empty() || bin.is_empty() || bin.contains(['\\', '/']) {
        return None;
    }
    let path = PathBuf::from(dir).join(bin);
    path.is_file().then_some(path)
}

impl Paths {
    fn portable_data_dir(&self) -> Option<PathBuf> {
        if cfg!(test)
            || self.id.starts_with("dev.alcor.taskmanager.test.")
            || self.id.starts_with("dev.alcor.app.test.")
            || self.id.contains(".devbuild.")
        {
            return None;
        }
        let base_exe = resolve_portable_exe(&self.id)?;
        let dir = base_exe.parent()?.join("data");
        std::fs::create_dir_all(&dir).ok()?;
        // Verify actual write access (an existing read-only `Program Files\Alcor\data`
        // passes `create_dir_all`, which would otherwise abort startup on log/settings save).
        let probe = dir.join(format!(".alcor-write-probe-{}", std::process::id()));
        if std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
            .is_ok()
        {
            let _ = std::fs::remove_file(&probe);
            Some(dir)
        } else {
            None
        }
    }
    fn directory(&self, base: &str) -> Result<PathBuf> {
        if let Some(portable) = self.portable_data_dir() {
            return Ok(portable);
        }
        self.directory_in(base, |name| std::env::var_os(name))
    }
    /// `<base>\<identifier>`, or `<ALCOR_TEST_DATA_ROOT>\<base>\<identifier>`
    /// for a test identity when that root is set; other identities never move.
    fn directory_in(
        &self,
        base: &str,
        variable: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Result<PathBuf> {
        if self.id.starts_with("dev.alcor.taskmanager.test.")
            && let Some(root) = variable(TEST_DATA_ROOT).filter(|root| !root.is_empty())
        {
            return Ok(PathBuf::from(root).join(base).join(&self.id));
        }
        Ok(PathBuf::from(
            variable(base)
                .ok_or_else(|| anyhow::anyhow!("application data directory unavailable"))?,
        )
        .join(&self.id))
    }
    pub fn app_config_dir(&self) -> Result<PathBuf> {
        self.directory("APPDATA")
    }
    pub fn app_local_data_dir(&self) -> Result<PathBuf> {
        self.directory("LOCALAPPDATA")
    }
    pub fn app_log_dir(&self) -> Result<PathBuf> {
        Ok(self.app_local_data_dir()?.join("logs"))
    }
}
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RestoredInfo {
    pub from: String,
    pub away_ms: u64,
    pub first_show: Option<bool>,
}

#[derive(Clone, Debug)]
pub enum DesktopMonitorEvent {
    Moved {
        position: [i32; 2],
        anchor: alcor_core::monitors::DeskAnchor,
    },
    /// The pointer rests on a group of readings (`shell::desk_hovered`), or
    /// moved on to another after resting: the card of its device opens
    /// beside the monitor, or takes the place of the one open.
    Rest,
    /// A button went down on the monitor: the card that resting there
    /// opened goes.
    Press,
}

#[derive(Clone, Debug)]
pub enum WindowPickOutcome {
    Clicked,
    Cancelled,
    Picked {
        pid: u64,
        create_time: Option<i64>,
        hwnd: Option<isize>,
    },
}

#[derive(Clone, Debug)]
pub enum HostEvent {
    UpdateStatus(UpdateStatus),
    ThemeChanged {
        dark: bool,
    },
    LanguageChanged,
    Blur,
    Restored(RestoredInfo),
    HotkeyChanged,
    AlcorSettingsChanged,
    /// Lightweight 1 Hz tick while manual recording is active so only the Components
    /// page refreshes its elapsed timer without triggering `GetSettings` or monitor sync.
    RecordProgressTick,
    /// Restores the main window to the Processes page filtered to `name` (used by DC drain alert toast).
    RevealProcessByName(String),
    ShowUpdate,
    TrayPanel(crate::tray_anchor::Anchor),
    TrayCard {
        open: bool,
        anchor: Option<crate::tray_anchor::Anchor>,
    },
    TrayDismiss,
    TrayWarm {
        soon: bool,
    },
    DesktopMonitor(DesktopMonitorEvent),
    TaskbarMonitor(crate::tray_anchor::Anchor),
    AlcorMediaPanel(crate::tray_anchor::Anchor),
    /// The pointer rests on a reading of the taskbar monitor or on the mark
    /// counting those it has no room for (true, `shell::taskbar_hovered`):
    /// that reading's card or the card listing them opens, or takes the
    /// place of the one open; or it clicked there, or the monitor went
    /// (false). A card the pointer leaves for elsewhere goes by itself.
    TaskbarCard(bool),
    /// The readings the taskbar monitor has no room for changed
    /// (`shell::taskbar_cut`).
    TaskbarCut,
    /// Where the taskbar monitor lies changed while the settings page
    /// asks (`shell::taskbar_reach`).
    TaskbarReach,
    /// The taskbar monitor being moved along the taskbar changed, or
    /// stopped being moved (`shell::taskbar_adjusted`).
    TaskbarAdjust,
    FilesDropped(Vec<String>),
    TaskManagerReady,
    WindowPicked(WindowPickOutcome),
    /// A change `command` made in effect at once was not saved (saved off
    /// the interface thread, after the command answered).
    SettingsNotSaved {
        command: &'static str,
        error: String,
    },
    MainWindowHidden,
    DesignerClosePrompt,
    TestControl(serde_json::Value),
}

impl HostEvent {
    pub fn trace_name(&self) -> &'static str {
        match self {
            Self::UpdateStatus(_) => "update-status",
            Self::ThemeChanged { .. } => "alcor-theme",
            Self::LanguageChanged => "alcor-language",
            Self::Blur => "alcor-blur",
            Self::Restored(_) => "alcor-restored",
            Self::HotkeyChanged => "alcor-hotkey-changed",
            Self::AlcorSettingsChanged => "alcor-settings-changed",
            Self::RecordProgressTick => "alcor-record-progress-tick",
            Self::RevealProcessByName(_) => "alcor-reveal-process",
            Self::ShowUpdate => "alcor-show-update",
            Self::TrayPanel(_) => "alcor-tray-panel",
            Self::TrayCard { .. } => "alcor-tray-card",
            Self::TrayDismiss => "alcor-tray-dismiss",
            Self::TrayWarm { .. } => "alcor-tray-warm",
            Self::DesktopMonitor(_) => "alcor-desktop-monitor",
            Self::TaskbarMonitor(_) => "alcor-taskbar-monitor",
            Self::AlcorMediaPanel(_) => "alcor-media-panel",
            Self::TaskbarCard(_) => "alcor-taskbar-card",
            Self::TaskbarCut => "alcor-taskbar-cut",
            Self::TaskbarReach => "alcor-taskbar-reach",
            Self::TaskbarAdjust => "alcor-taskbar-adjust",
            Self::FilesDropped(_) => "alcor-files-dropped",
            Self::TaskManagerReady => "alcor-taskmgr-ready",
            Self::WindowPicked(_) => "alcor-window-picked",
            Self::SettingsNotSaved { .. } => "alcor-settings-not-saved",
            Self::MainWindowHidden => "alcor-main-hidden",
            Self::DesignerClosePrompt => "alcor-designer-close-prompt",
            Self::TestControl(_) => "test-control",
        }
    }

    fn dedup_matches(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::UpdateStatus(_), Self::UpdateStatus(_))
                | (Self::ThemeChanged { .. }, Self::ThemeChanged { .. })
                | (Self::LanguageChanged, Self::LanguageChanged)
                | (Self::TaskbarCut, Self::TaskbarCut)
                | (Self::TaskbarReach, Self::TaskbarReach)
                | (Self::TaskbarAdjust, Self::TaskbarAdjust)
        )
    }
}

type MainTask = Box<dyn FnOnce() + Send>;
struct Shared {
    config: Config,
    package: Package,
    app: AppState,
    settings: SettingsStore,
    hotkey: HotkeyState,
    latest: Latest,
    history_dir: HistoryDir,
    updates: Updates,
    instance_hwnd: AtomicIsize,
    hwnd: AtomicIsize,
    events: Mutex<VecDeque<HostEvent>>,
    main: Mutex<VecDeque<MainTask>>,
    wake: smol::channel::Sender<()>,
    receiver: smol::channel::Receiver<()>,
    exit: AtomicI32,
}

pub type Host = HostServices;

#[derive(Clone)]
pub struct HostServices(Arc<Shared>);

impl HostServices {
    pub fn new(
        identifier: String,
        app: AppState,
        settings: SettingsStore,
        hotkey: HotkeyState,
        latest: Latest,
        history_dir: HistoryDir,
        updates: Updates,
    ) -> Self {
        let (wake, receiver) = smol::channel::bounded(1);
        let name = if identifier == alcor_app::config::identifier() {
            alcor_app::config::product_name().to_owned()
        } else {
            format!("{} {identifier}", alcor_app::config::product_name())
        };
        Self(Arc::new(Shared {
            config: Config { identifier },
            package: Package { name },
            app,
            settings,
            hotkey,
            latest,
            history_dir,
            updates,
            instance_hwnd: AtomicIsize::new(0),
            hwnd: AtomicIsize::new(0),
            events: Mutex::default(),
            main: Mutex::default(),
            wake,
            receiver,
            exit: AtomicI32::new(i32::MIN),
        }))
    }

    #[cfg(test)]
    pub fn for_test(identifier: impl Into<String>, root: &std::path::Path) -> Self {
        let app = AppState {
            sampler: crate::sampler::Sampler::inactive(),
            elevated: false,
            task_manager_start: false,
            meta: alcor_core::meta::MetaStore::inactive(),
            signatures: alcor_core::signatures::SignatureStore::inactive(),
            signature_checks: false,
            services: alcor_core::services::ServiceCatalog::default(),
            rules: Arc::new(alcor_service::RuleRunner::inactive()),
        };
        Self::for_test_with(identifier, &root.join("settings.json"), root, true, app)
    }

    #[cfg(test)]
    pub fn for_test_with(
        identifier: impl Into<String>,
        settings_path: &std::path::Path,
        history_path: &std::path::Path,
        recording_allowed: bool,
        app: AppState,
    ) -> Self {
        let identifier = identifier.into();
        let settings = SettingsStore::load(settings_path.to_path_buf());
        let default = history_path.to_path_buf();
        let history_dir = HistoryDir {
            path: std::sync::RwLock::new(default.clone()),
            default,
            recording_allowed,
        };
        let (updates, _) = crate::updater::init_updates(&identifier, settings.unread());
        Self::new(
            identifier,
            app,
            settings,
            HotkeyState::default(),
            Latest::default(),
            history_dir,
            updates,
        )
    }

    pub fn config(&self) -> &Config {
        &self.0.config
    }
    pub fn package_info(&self) -> &Package {
        &self.0.package
    }
    pub fn path(&self) -> Paths {
        Paths::new(self.0.config.identifier.clone())
    }
    pub fn app(&self) -> &AppState {
        &self.0.app
    }
    pub fn settings(&self) -> &SettingsStore {
        &self.0.settings
    }
    pub fn hotkey(&self) -> &HotkeyState {
        &self.0.hotkey
    }
    pub fn latest(&self) -> &Latest {
        &self.0.latest
    }
    pub fn history_dir(&self) -> &HistoryDir {
        &self.0.history_dir
    }
    pub fn updates(&self) -> &Updates {
        &self.0.updates
    }
    pub fn set_instance_hwnd(&self, hwnd: isize) {
        self.0.instance_hwnd.store(hwnd, Ordering::Release);
    }
    pub fn take_instance_hwnd(&self) -> Option<HWND> {
        let value = self.0.instance_hwnd.swap(0, Ordering::AcqRel);
        (value != 0).then_some(HWND(value as _))
    }
    pub fn bind_window(&self, hwnd: HWND) {
        self.0.hwnd.store(hwnd.0 as isize, Ordering::Release);
    }
    pub fn hwnd(&self) -> Option<HWND> {
        let value = self.0.hwnd.load(Ordering::Acquire);
        (value != 0).then_some(HWND(value as _))
    }
    pub fn get_window(&self, label: &str) -> Option<NativeWindow> {
        (label == "main" && self.0.hwnd.load(Ordering::Acquire) != 0)
            .then(|| NativeWindow { host: self.clone() })
    }
    pub fn emit(&self, event: HostEvent) {
        let mut queue = self.0.events.lock().unwrap();
        queue.retain(|queued| !event.dedup_matches(queued));
        queue.push_back(event);
        drop(queue);
        self.wake();
    }
    pub fn wake(&self) {
        let _ = self.0.wake.try_send(());
    }
    pub fn notifications(&self) -> smol::channel::Receiver<()> {
        self.0.receiver.clone()
    }
    pub fn drain(&self) -> Vec<HostEvent> {
        let tasks: Vec<_> = self.0.main.lock().unwrap().drain(..).collect();
        for task in tasks {
            task();
        }
        self.0.events.lock().unwrap().drain(..).collect()
    }
    pub fn run_on_main_thread(&self, task: impl FnOnce() + Send + 'static) -> Result<()> {
        self.0.main.lock().unwrap().push_back(Box::new(task));
        self.wake();
        Ok(())
    }
    pub fn exit(&self, code: i32) {
        self.0.exit.store(code, Ordering::Release);
        self.wake();
    }
    pub fn exit_code(&self) -> Option<i32> {
        let code = self.0.exit.load(Ordering::Acquire);
        (code != i32::MIN).then_some(code)
    }
}
#[derive(Clone)]
pub struct NativeWindow {
    host: Host,
}
impl NativeWindow {
    /// GPUI defers hidden-window placement until activation. Size it without showing or activating it.
    pub fn prepare_hidden_size(&self, width: f32, height: f32) -> Result<()> {
        use windows::Win32::{Foundation::RECT, UI::HiDpi::GetDpiForWindow};
        unsafe {
            let hwnd = self.hwnd()?;
            let mut client = RECT::default();
            let mut frame = RECT::default();
            GetClientRect(hwnd, &mut client)?;
            GetWindowRect(hwnd, &mut frame)?;
            let scale = GetDpiForWindow(hwnd) as f32 / 96.;
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                (width * scale).round() as i32 + frame.right - frame.left - client.right,
                (height * scale).round() as i32 + frame.bottom - frame.top - client.bottom,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE,
            )?;
        }
        Ok(())
    }
    pub fn hwnd(&self) -> Result<HWND> {
        let value = self.host.0.hwnd.load(Ordering::Acquire);
        anyhow::ensure!(value != 0, "window unavailable");
        Ok(HWND(value as _))
    }
    pub fn app_handle(&self) -> &Host {
        &self.host
    }

    pub fn is_visible(&self) -> Result<bool> {
        Ok(unsafe { IsWindowVisible(self.hwnd()?).as_bool() })
    }
    pub fn is_minimized(&self) -> Result<bool> {
        Ok(unsafe { IsIconic(self.hwnd()?).as_bool() })
    }

    pub fn set_title(&self, title: &str) -> Result<()> {
        let text: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        unsafe {
            SetWindowTextW(self.hwnd()?, windows::core::PCWSTR(text.as_ptr()))?;
        }
        Ok(())
    }
    pub fn set_focus(&self) -> Result<()> {
        crate::activation::focus(self.hwnd()?);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::Paths;
    use std::{ffi::OsString, path::PathBuf};

    fn lookup(root: Option<&str>) -> impl Fn(&str) -> Option<OsString> {
        let root = root.map(OsString::from);
        move |name| match name {
            "APPDATA" => Some(r"C:\Users\a\AppData\Roaming".into()),
            "ALCOR_TEST_DATA_ROOT" => root.clone(),
            _ => None,
        }
    }

    #[test]
    fn only_test_identities_follow_the_test_data_root() {
        let test = Paths {
            id: "dev.alcor.taskmanager.test.shots".into(),
        };
        let real = Paths {
            id: "dev.alcor.taskmanager".into(),
        };
        assert_eq!(
            test.directory_in("APPDATA", lookup(Some(r"D:\work\target\test-profiles")))
                .unwrap(),
            PathBuf::from(r"D:\work\target\test-profiles\APPDATA\dev.alcor.taskmanager.test.shots")
        );
        assert_eq!(
            real.directory_in("APPDATA", lookup(Some(r"D:\work\target\test-profiles")))
                .unwrap(),
            PathBuf::from(r"C:\Users\a\AppData\Roaming\dev.alcor.taskmanager")
        );
        for root in [None, Some("")] {
            assert_eq!(
                test.directory_in("APPDATA", lookup(root)).unwrap(),
                PathBuf::from(r"C:\Users\a\AppData\Roaming\dev.alcor.taskmanager.test.shots")
            );
        }
        assert!(test.directory_in("LOCALAPPDATA", lookup(None)).is_err());
    }
}
