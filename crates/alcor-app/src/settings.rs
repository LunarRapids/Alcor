//! User settings that the native side needs before the UI loads (language,
//! theme, hotkey, close behavior, autostart, process rules, history recording,
//! updates and what a new version shows first, onboarding), persisted as JSON
//! in the app config dir.
//!
//! A save writes only what differs from the defaults (`saved`): a setting
//! never changed follows the default of whichever version reads it, so a
//! changed default needs no migration. Files earlier versions wrote in full
//! shrink to that with their next save, and every version saves on its first
//! start (`seen_version`).

mod graphics;
mod monitors;
mod store;

use std::path::{Path, PathBuf};
use std::time::Duration;

use alcor_core::history::{HistoryDetail, HistoryLimit, HistoryOptions, RecordGroups, Recording};
use alcor_core::i18n::Locale;
use alcor_core::rules::ProcessRule;
pub use graphics::{GraphicsAdapter, SelectedAdapter, adapter_ordinals};
pub use monitors::{DesktopMonitorPatch, TaskbarMonitorPatch, ThresholdsPatch};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use store::saved;
pub use store::{SettingsStore, SettingsView, Unsaved};

pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Escape";
/// The cadences on offer while minimized or in the tray, ms (Settings and the
/// onboarding offer the same list).
pub const BACKGROUND_INTERVALS: [u64; 6] = [500, 1000, 2000, 5000, 10_000, 30_000];
pub const DEFAULT_BACKGROUND_INTERVAL: u64 = 5000;

/// The UI language: a locale, or the Windows display language. Stored as the
/// tag; one this version does not know (from a newer Alcor) reads as `System`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Language {
    #[default]
    System,
    Locale(Locale),
}

impl Language {
    pub fn resolve(self) -> Locale {
        match self {
            Language::System => Locale::system(),
            Language::Locale(locale) => locale,
        }
    }
}

impl From<String> for Language {
    fn from(tag: String) -> Self {
        Locale::from_tag(&tag).map_or(Language::System, Language::Locale)
    }
}

impl From<Language> for String {
    fn from(language: Language) -> Self {
        match language {
            Language::System => "system".into(),
            Language::Locale(locale) => locale.tag().into(),
        }
    }
}

/// The color theme: light, dark, or the Windows app mode. Stored as its name;
/// one this version does not know reads as `System`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl From<String> for Theme {
    fn from(name: String) -> Self {
        match name.as_str() {
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => Theme::System,
        }
    }
}

impl From<Theme> for String {
    fn from(theme: Theme) -> Self {
        match theme {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
        .into()
    }
}

/// What the tray icon shows: the app's icon, or the CPU load live as the
/// recent samples (`Load`), as the share of a hundred dots, as a figure, or
/// as a runner whose pace follows the load. Stored as its name; one this
/// version does not know reads as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TrayIcon {
    Logo,
    Load,
    Share,
    Number,
    Runner,
    #[default]
    Hidden,
}

impl From<String> for TrayIcon {
    fn from(name: String) -> Self {
        match name.as_str() {
            "logo" => TrayIcon::Logo,
            "load" => TrayIcon::Load,
            "share" => TrayIcon::Share,
            "number" => TrayIcon::Number,
            "runner" => TrayIcon::Runner,
            "hidden" => TrayIcon::Hidden,
            _ => Self::default(),
        }
    }
}

impl From<TrayIcon> for String {
    fn from(icon: TrayIcon) -> Self {
        match icon {
            TrayIcon::Logo => "logo",
            TrayIcon::Load => "load",
            TrayIcon::Share => "share",
            TrayIcon::Number => "number",
            TrayIcon::Runner => "runner",
            TrayIcon::Hidden => "hidden",
        }
        .into()
    }
}

/// Percentage readings supported by every live tray style. Older settings
/// and unknown choices keep the original CPU reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrayMetric {
    Memory,
    Gpu,
    GpuMemory,
    DiskActive,
    Npu,
    #[default]
    #[serde(other)]
    Cpu,
}

impl TrayMetric {
    pub const ALL: [Self; 6] = [
        Self::Cpu,
        Self::Memory,
        Self::Gpu,
        Self::GpuMemory,
        Self::DiskActive,
        Self::Npu,
    ];

    /// Shares the corresponding monitor's label and thresholds.
    pub fn metric(self) -> Metric {
        match self {
            Self::Cpu => Metric::Cpu,
            Self::Memory => Metric::Memory,
            Self::Gpu => Metric::Gpu,
            Self::Npu => Metric::Npu,
            Self::GpuMemory => Metric::GpuMemory,
            Self::DiskActive => Metric::DiskActive,
        }
    }
}

/// What a right click on the tray icon opens. Stored as its name; one this
/// version does not know reads as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TrayMenu {
    /// The quick panel: readings, the busiest processes and common actions.
    #[default]
    Panel,
    /// The system menu with the common actions only.
    Menu,
}

impl From<String> for TrayMenu {
    fn from(name: String) -> Self {
        match name.as_str() {
            "menu" => TrayMenu::Menu,
            _ => TrayMenu::Panel,
        }
    }
}

impl From<TrayMenu> for String {
    fn from(menu: TrayMenu) -> Self {
        match menu {
            TrayMenu::Panel => "panel",
            TrayMenu::Menu => "menu",
        }
        .into()
    }
}

/// A change to the tray's settings (`commands::set_tray`): each one given
/// changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayPatch {
    /// Whether the icon shows (`Settings::tray_visible`).
    pub visible: Option<bool>,
    pub icon: Option<TrayIcon>,
    pub metric: Option<TrayMetric>,
    pub card: Option<bool>,
    pub menu: Option<TrayMenu>,
}

pub use alcor_core::game_detect::{FpsDetectMode, GameRules};
pub use alcor_core::monitors::{
    Align, BarGraph, BarPlate, ColorMode, DEFAULT_CORNER, DEFAULT_LABEL_COLOR,
    DEFAULT_TASKBAR_CARD_WIDTH, DEFAULT_TILES_WIDTH, DEFAULT_VALUE_COLOR, DESK_ZOOM, Decimals,
    Density, DeskAnchor, DeskArrange, DeskColumns, DeskGraph, DeskGrouping, DeskLayout, DeskStyle,
    DesktopLook, DesktopMonitor, Gap, Gaps, LIMIT_HOLDS, Limit, MAX_AVERAGE, MAX_CORNER,
    MAX_LOOK_NAME, MAX_LOOKS, MAX_TASKBAR_NAME, MAX_TASKBAR_OFFSET, MONITOR_OPACITIES, Metric,
    MonitorGroup, Rate, Reading, SavedLook, Separator, TASKBAR_CARD_WIDTH, TASKBAR_FONT_WEIGHTS,
    TILES_WIDTH, TaskbarLook, TaskbarMonitor, TaskbarOffsets, TaskbarPlace, TaskbarSize,
    TaskbarStyle, TaskbarWidthMode, Thresholds, ValueFormat, desk_name_of, font_family,
    lenient_metrics, lenient_monitor, lenient_order, look_name, normalize_hex_color, own_of,
    parse_hex_color, taskbar_name, taskbar_names, taskbar_swapped,
};

/// Which releases count as updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    /// Prereleases as well as stable releases.
    Beta,
}

/// How update requests reach GitHub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateRoute {
    /// GitHub first, then the proxies.
    #[default]
    Auto,
    Direct,
    /// Only the chosen proxy.
    Proxy,
}

/// Groups of settings in it (the monitors, what history records) are saved
/// without their defaults too: their structs read a missing field as its
/// default (`#[serde(default)]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub language: Language,
    pub theme: Theme,
    /// The onboarding version last completed or skipped; 0 before the first.
    /// The UI owns the numbering (`onboardingVersion` in resources/desktop.json).
    pub onboarding: u32,
    /// The version whose first start has been dealt with: its changes shown
    /// or announced, or nothing to show (a fresh install). Empty until a
    /// version that records it has run.
    pub seen_version: String,
    /// Closing the window keeps Alcor running in the tray.
    pub close_to_tray: bool,
    /// What the tray icon shows.
    pub tray_icon: TrayIcon,
    /// Which reading live tray icon styles track.
    pub tray_metric: TrayMetric,
    /// Hovering the tray icon shows a card of live readings; off, the
    /// system tooltip shows them.
    pub tray_card: bool,
    /// What a right click on the tray icon opens.
    pub tray_menu: TrayMenu,
    /// How often to sample while the window is minimized, ms; one of
    /// `BACKGROUND_INTERVALS`.
    pub minimized_interval: u64,
    /// How often to sample while Alcor is in the tray, ms.
    pub tray_interval: u64,
    #[serde(deserialize_with = "lenient_monitor")]
    pub desktop_monitor: DesktopMonitor,
    #[serde(deserialize_with = "lenient_monitor")]
    pub taskbar_monitor: TaskbarMonitor,
    /// When the readings of the monitors and the tray icon count as high or
    /// critical; only the limits changed from the built-in ones.
    #[serde(deserialize_with = "lenient_monitor")]
    pub thresholds: Thresholds,
    /// Global shortcut that shows/hides the window, e.g. `Ctrl+Alt+Escape`
    /// (see hotkey.rs); empty disables it.
    #[serde(deserialize_with = "lenient_hotkey")]
    pub hotkey: String,
    /// Whether `hotkey` is registered; turning it off keeps the combination.
    pub hotkey_enabled: bool,
    /// Priority and efficiency mode rules, applied as programs start.
    pub rules: Vec<ProcessRule>,
    /// Record history for the history page.
    pub history: bool,
    pub history_keep_days: Option<u32>,
    pub history_keep_bytes: Option<u64>,
    #[serde(deserialize_with = "lenient_monitor")]
    pub history_detail: HistoryDetail,
    pub history_dir: Option<PathBuf>,
    #[serde(deserialize_with = "lenient_monitor")]
    pub history_record: RecordGroups,
    pub history_processes: u32,
    /// Opt-in CPU sensors; an explicit enable action prepares PawnIO if needed.
    pub kernel_sensors: bool,
    /// Answer AI clients' read-only questions (`alcor --mcp`) over the
    /// user's local pipe; off, the pipe does not exist.
    pub ai_access: bool,
    /// Check for updates in the background.
    pub update_check: bool,
    /// Say in a Windows notification that an update waits while the window
    /// is not the one in use; off, only the window says it once shown.
    pub update_notify: bool,
    pub update_channel: UpdateChannel,
    pub update_route: UpdateRoute,
    /// GitHub proxy prefix, e.g. `https://gh-proxy.com/`.
    pub update_proxy: String,
    /// Show what a new version changed on its first start; off, a notice
    /// says it was updated instead.
    pub whats_new: bool,
    /// Draw the interface with the graphics card; off, the system's software
    /// rasterizer draws it on the processor.
    pub hardware_acceleration: bool,
    /// Which graphics card draws the interface while `hardware_acceleration` is on.
    #[serde(deserialize_with = "lenient_monitor")]
    pub graphics_adapter: GraphicsAdapter,
    /// Alcor enhanced features: FluentFlyout taskbar media widget, lock keys, Xbox Game Bar & Instant Replay.
    #[serde(default)]
    pub alcor: AlcorSettings,
}

/// Returns the opposite side of the taskbar so Taskbar Monitor and Taskbar Media Player
/// never occupy the same side simultaneously.
pub const fn opposite_taskbar_place(place: TaskbarPlace) -> TaskbarPlace {
    match place {
        TaskbarPlace::Start => TaskbarPlace::Tray,
        TaskbarPlace::Tray => TaskbarPlace::Start,
    }
}

const fn default_media_place() -> TaskbarPlace {
    TaskbarPlace::Tray
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlcorMediaSettings {
    pub enabled: bool,
    /// Which side of the taskbar the media player sits on (opposite to `taskbar_monitor.place`
    /// whenever both are on the same display).
    #[serde(default = "default_media_place")]
    pub place: TaskbarPlace,
    /// Per-side horizontal offset from the tray or taskbar start edge (logical px).
    #[serde(default)]
    pub offsets: TaskbarOffsets,
    /// Target monitor GDI device name (`""` = primary display).
    #[serde(default)]
    pub display: String,
    pub show_artwork: bool,
    pub show_title: bool,
    pub show_artist: bool,
    pub controls_enabled: bool,
    pub show_prev_next: bool,
    pub show_pause_overlay: bool,
    pub show_media_player_icon: bool,
    pub hide_when_idle: bool,
    pub seekbar_enabled: bool,
    pub player_info_enabled: bool,
    pub repeat_enabled: bool,
    pub shuffle_enabled: bool,
    pub acrylic_enabled: bool,
    pub acrylic_blur_opacity: u8,
    pub disable_hover_flyout: bool,
    pub disable_left_click_switch: bool,
    pub disable_right_click_panel: bool,
    pub blocked_apps: Vec<String>,
}

impl Default for AlcorMediaSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            place: default_media_place(),
            offsets: TaskbarOffsets::default(),
            display: String::new(),
            show_artwork: true,
            show_title: true,
            show_artist: true,
            controls_enabled: true,
            show_prev_next: true,
            show_pause_overlay: true,
            show_media_player_icon: true,
            hide_when_idle: false,
            seekbar_enabled: true,
            player_info_enabled: true,
            repeat_enabled: true,
            shuffle_enabled: true,
            acrylic_enabled: true,
            acrylic_blur_opacity: 225,
            disable_hover_flyout: false,
            disable_left_click_switch: false,
            disable_right_click_panel: false,
            blocked_apps: vec!["Google Chrome for Testing".into(), "Riot Client".into()],
        }
    }
}

/// Screen anchor position for floating status and lock-key popups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PopupPosition {
    #[default]
    TopCenter,
    TopLeft,
    TopRight,
    BottomCenter,
    BottomLeft,
    BottomRight,
}

impl PopupPosition {
    pub const ALL: [Self; 6] = [
        Self::TopCenter,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomCenter,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    pub fn is_bottom(self) -> bool {
        matches!(
            self,
            Self::BottomCenter | Self::BottomLeft | Self::BottomRight
        )
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::TopCenter => 0,
            Self::TopLeft => 1,
            Self::TopRight => 2,
            Self::BottomCenter => 3,
            Self::BottomLeft => 4,
            Self::BottomRight => 5,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::TopLeft,
            2 => Self::TopRight,
            3 => Self::BottomCenter,
            4 => Self::BottomLeft,
            5 => Self::BottomRight,
            _ => Self::TopCenter,
        }
    }
}

/// Supported popup stay durations (ms).
pub const POPUP_DURATIONS_MS: [u32; 6] = [500, 1000, 1500, 2000, 3000, 5000];

/// Docking side for the Desktop Monitor curve zone relative to the numbers zone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChartDock {
    Off,
    #[default]
    Right,
    Left,
    Top,
    Bottom,
}

impl ChartDock {
    pub const ALL: [Self; 5] = [Self::Off, Self::Right, Self::Left, Self::Top, Self::Bottom];

    pub fn is_horizontal_split(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    pub fn is_vertical_split(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    pub fn is_enabled(self) -> bool {
        self != Self::Off
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Right => 1,
            Self::Left => 2,
            Self::Top => 3,
            Self::Bottom => 4,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Off,
            2 => Self::Left,
            3 => Self::Top,
            4 => Self::Bottom,
            _ => Self::Right,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlcorLockKeysSettings {
    pub enabled: bool,
    pub duration_ms: u32,
    pub position: PopupPosition,
    pub animated: bool,
    pub acrylic_enabled: bool,
    pub suppress_in_fullscreen: bool,
}

impl Default for AlcorLockKeysSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            duration_ms: 2000,
            position: PopupPosition::BottomCenter,
            animated: true,
            acrylic_enabled: true,
            suppress_in_fullscreen: true,
        }
    }
}

/// How Alcor switches between AC (plugged-in) and DC (battery) policies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PowerPolicyMode {
    /// Follow physical OS AC/DC status automatically (desktops stay on AC).
    #[default]
    Auto,
    /// Always run full-power AC policies regardless of battery state.
    AlwaysAc,
    /// Always run battery-saving DC policies even while plugged in.
    AlwaysDc,
}

impl PowerPolicyMode {
    pub fn as_qos_u8(self) -> u8 {
        match self {
            Self::Auto => alcor_core::qos::POWER_POLICY_AUTO,
            Self::AlwaysAc => alcor_core::qos::POWER_POLICY_ALWAYS_AC,
            Self::AlwaysDc => alcor_core::qos::POWER_POLICY_ALWAYS_DC,
        }
    }
}

/// Action taken for an active Instant Replay session when running on battery policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplayBatteryPolicy {
    /// Keep running and show the once-daily interactive reminder toast (v1.0.1 default).
    #[default]
    KeepAndRemind,
    /// Pause and fully release GPU/audio capture on DC; auto-resume when back on AC.
    PauseAndRelease,
    /// Keep running silently with relaxed idle keepalive and audio polling.
    KeepSilent,
}

/// Click behavior on the "Saved Screenshot / Saved Replay" status toast.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToastClickMode {
    /// Pure click-through toast; never intercepts mouse clicks (default).
    #[default]
    Off,
    /// Clickable on normal desktop to reveal the saved file in Explorer; click-through in fullscreen games.
    DesktopOnly,
    /// Globally clickable everywhere (including fullscreen games) to reveal the saved file in Explorer.
    Always,
}

/// How pure FPS-only modules behave on Desktop Monitor when no live game/FPS is active.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FpsIdleMode {
    /// Keep FPS cards visible with `-- FPS` placeholder (default).
    #[default]
    AlwaysShow,
    /// Hide FPS-only modules and shrink the Desktop Monitor window tightly around remaining cards
    /// (hides the whole window if the preset contains only FPS modules).
    HideAndShrink,
    /// Hide FPS-only modules while keeping remaining modules at their exact grid coordinates.
    HideKeepSlot,
}

/// Sensitivity threshold for the optional DC high-drain process alert toast.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrainAlertSensitivity {
    /// >= 45% CPU sustained for 60 seconds.
    Gentle,
    /// >= 30% CPU sustained for 30 seconds (default).
    #[default]
    Standard,
    /// >= 20% CPU sustained for 20 seconds.
    Sensitive,
}

impl DrainAlertSensitivity {
    pub const fn thresholds(self) -> (f64, u32) {
        match self {
            Self::Gentle => (45.0, 60),
            Self::Standard => (30.0, 30),
            Self::Sensitive => (20.0, 20),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlcorPowerSettings {
    pub mode: PowerPolicyMode,
    pub replay_battery_policy: ReplayBatteryPolicy,
    /// Slow background polling (>=2.5s), throttle slow sensors (3-5s), and avoid waking sleeping dGPUs on DC.
    pub dc_hardware_power_save: bool,
    /// Pause idle ETW FPS sessions and stop Alcor-managed RTSS on DC.
    pub dc_sleep_fps_monitor: bool,
    /// Step curves 120->60 FPS, popups 125->60 Hz, marquee 60->30 FPS on DC while keeping visual materials intact.
    pub dc_balanced_animations: bool,
    /// Optional DC high-power background process toast alert (default OFF).
    pub drain_alert_enabled: bool,
    pub drain_alert_sensitivity: DrainAlertSensitivity,
    pub drain_alert_position: PopupPosition,
    pub drain_alert_duration_ms: u32,
    /// Hide DC high-drain alert completely while a fullscreen game/app is active (default true).
    pub drain_alert_suppress_in_fullscreen: bool,
    /// Optional game-triggered Windows power plan auto-switch (default OFF).
    pub game_power_plan_enabled: bool,
    /// Target Windows power scheme GUID to activate while a recognized game runs.
    pub game_power_plan_guid: String,
    /// When true (default), only switch power plans while plugged into AC power.
    pub game_power_plan_ac_only: bool,
}

impl Default for AlcorPowerSettings {
    fn default() -> Self {
        Self {
            mode: PowerPolicyMode::Auto,
            replay_battery_policy: ReplayBatteryPolicy::KeepAndRemind,
            dc_hardware_power_save: true,
            dc_sleep_fps_monitor: false,
            dc_balanced_animations: true,
            drain_alert_enabled: false,
            drain_alert_sensitivity: DrainAlertSensitivity::Standard,
            drain_alert_position: PopupPosition::TopCenter,
            drain_alert_duration_ms: 2000,
            drain_alert_suppress_in_fullscreen: true,
            game_power_plan_enabled: false,
            game_power_plan_guid: String::new(),
            game_power_plan_ac_only: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlcorRtssSettings {
    /// Read FPS/Frametime/API from `RTSSSharedMemoryV2` when RTSS is running (UI remains native Alcor).
    pub enabled: bool,
    /// Let Alcor start RTSS silently on AC and gracefully stop Alcor-launched RTSS on DC/display-off/lid/exit.
    pub auto_manage: bool,
    /// Attempt to hide the tray icon of an Alcor-launched RTSS instance via `NIM_DELETE`.
    pub hide_tray_icon: bool,
    /// Optional custom path to `RTSS.exe` (empty = auto-detect from registry / standard install path).
    pub exe_path: String,
    /// RTSS-exclusive Desktop Monitor metrics (editable only while RTSS is enabled and running).
    pub show_frametime: bool,
    pub show_low_01_fps: bool,
    pub show_avg_fps: bool,
    pub show_api: bool,
}

impl Default for AlcorRtssSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_manage: true,
            hide_tray_icon: true,
            exe_path: String::new(),
            show_frametime: true,
            show_low_01_fps: false,
            show_avg_fps: false,
            show_api: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlcorScreenshotSettings {
    pub enabled: bool,
    pub hotkey: String,
    pub save_dir: String,
    /// "cursor" | "primary" | "device:\\.\DISPLAY1"
    pub target_monitor: String,
    /// "hidden" | "followScreen"
    pub cursor_mode: String,
    /// "toneMap" (SDR PNG, default) | "nativeHdr" (16-bit HDR PNG with cICP BT.2020 PQ when HDR active)
    pub hdr_mode: String,
    /// Save into `<save_dir>\<AppName>\` (or `Desktop\`) when true, else directly in `<save_dir>\`.
    pub organize_by_app: bool,
    pub copy_to_clipboard: bool,
    pub toast_click_mode: ToastClickMode,
    pub toast_position: PopupPosition,
    pub toast_duration_ms: u32,
    /// Hide screenshot status toasts while a fullscreen game/app is active (default false = pure click-through).
    pub suppress_in_fullscreen: bool,
}

/// Resolves the current user's Windows Pictures known folder (`FOLDERID_Pictures`),
/// falling back to `%USERPROFILE%\Pictures`.
pub fn default_pictures_dir() -> PathBuf {
    #[cfg(windows)]
    {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_CREATE, SHGetKnownFolderPath};
        if let Ok(pwstr) = unsafe { SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_CREATE, None) }
        {
            let s = unsafe { pwstr.to_string().ok() };
            unsafe { CoTaskMemFree(Some(pwstr.0 as *const _)) };
            if let Some(dir) = s.filter(|v| !v.trim().is_empty()) {
                return PathBuf::from(dir);
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Pictures");
    }
    std::env::temp_dir().join("AlcorPictures")
}

/// Default Instant Replay top-level export directory (`Videos\Alcor`).
pub fn default_replay_export_dir() -> PathBuf {
    default_videos_dir().join("Alcor")
}

/// Default Quick Screenshot top-level save directory (`Pictures\Alcor`).
pub fn default_screenshot_save_dir() -> PathBuf {
    default_pictures_dir().join("Alcor")
}

impl Default for AlcorScreenshotSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hotkey: "Ctrl+F11".into(),
            save_dir: default_screenshot_save_dir().to_string_lossy().into_owned(),
            target_monitor: "cursor".into(),
            cursor_mode: "hidden".into(),
            hdr_mode: "toneMap".into(),
            organize_by_app: false,
            copy_to_clipboard: false,
            toast_click_mode: ToastClickMode::Off,
            toast_position: PopupPosition::TopCenter,
            toast_duration_ms: 2000,
            suppress_in_fullscreen: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlcorReplaySettings {
    /// Persists whether Instant Replay was active before shutdown/restart so it auto-resumes at logon.
    pub enabled: bool,
    pub hotkey_toggle: String,
    pub hotkey_save: String,
    /// Manual screen recording start/stop hotkey (default `Ctrl+F9`).
    pub record_hotkey_toggle: String,
    /// Manual screen recording pause/resume hotkey (default `Ctrl+Shift+F9`).
    pub record_hotkey_pause: String,
    /// Global hotkey to mute/unmute microphone in recording/replay streams (empty = unbound).
    pub mic_mute_hotkey: String,
    pub export_dir: String,
    pub temp_dir: String,
    pub duration_secs: u32,
    /// "native" | "2160p" | "1440p" | "1080p" | "720p"
    pub resolution: String,
    pub fps: u32,
    pub bitrate_mbps: u32,
    /// "autoToneMapSdr" | "native10BitPq"
    pub hdr_mode: String,
    /// Capture Windows system playback audio via WASAPI loopback (default true).
    pub capture_system_audio: bool,
    /// Specific Windows render endpoint ID for system audio loopback (empty = system default).
    pub system_audio_device_id: String,
    /// System audio recording volume percentage (`0..=150`, default `100`, live-adjustable).
    pub system_audio_volume_pct: u16,
    pub capture_mic: bool,
    /// Specific Windows capture endpoint ID for microphone input (empty = default console mic).
    pub mic_device_id: String,
    /// Microphone input gain percentage (`0..=200`, default `100`, live-adjustable).
    pub mic_gain_pct: u16,
    /// Lightweight local envelope noise gate for microphone input (default false).
    pub mic_noise_gate_enabled: bool,
    /// Noise gate threshold percentage (`10..=80`, default `35`).
    pub mic_noise_gate_pct: u8,
    /// Automatically duck system/game audio while speaking into microphone (default false).
    pub mic_ducking_enabled: bool,
    /// Target percentage to duck system audio to while speaking (`10..=80`, default `30`).
    pub mic_ducking_target_pct: u8,
    /// Save system audio and microphone as two separate AAC tracks in MP4 (default false).
    pub dual_audio_tracks: bool,
    /// Composite the mouse cursor onto recorded frames (default true).
    pub capture_cursor: bool,
    /// Show a 3-second centered countdown before starting manual screen recording (default true).
    pub record_countdown: bool,
    /// Show the WDA_EXCLUDEFROMCAPTURE corner recording timer badge while recording (default true).
    pub record_indicator: bool,
    /// Corner placement for the recording timer badge (default TopRight).
    pub record_indicator_position: PopupPosition,
    /// "auto" | "memoryRing" | "diskSegments"
    pub buffer_mode: String,
    /// RAM budget in MiB for Auto buffer mode before falling back to SSD segments.
    pub memory_budget_mb: u32,
    pub disk_segment_secs: u8,
    /// "primary" | "device:\\.\DISPLAY1"
    pub target_monitor: String,
    /// Save into `<export_dir>\<AppName>\` (or `Desktop\`) when true, else directly in `<export_dir>\`.
    pub organize_by_app: bool,
    pub toast_click_mode: ToastClickMode,
    pub toast_position: PopupPosition,
    pub toast_duration_ms: u32,
    /// Hide recording/replay status toasts while a fullscreen game/app is active (default false = pure click-through).
    pub suppress_in_fullscreen: bool,
    pub dc_toast_suppressed_date: Option<String>,
    /// Automatically start Instant Replay when entering a recognized game and stop when leaving
    /// (always subordinated to DC power policy and manual user overrides).
    pub auto_with_game: bool,
}

/// Resolves the current user's Windows Videos known folder (`FOLDERID_Videos`),
/// falling back to `%USERPROFILE%\Videos`, so moving Alcor to another PC never breaks paths.
pub fn default_videos_dir() -> PathBuf {
    #[cfg(windows)]
    {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{FOLDERID_Videos, KF_FLAG_CREATE, SHGetKnownFolderPath};
        if let Ok(pwstr) = unsafe { SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_CREATE, None) } {
            let s = unsafe { pwstr.to_string().ok() };
            unsafe { CoTaskMemFree(Some(pwstr.0 as *const _)) };
            if let Some(dir) = s.filter(|v| !v.trim().is_empty()) {
                return PathBuf::from(dir);
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Videos");
    }
    std::env::temp_dir().join("AlcorVideos")
}

static PORTABLE_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Sets the portable application data directory (`<alcor.exe dir>\data`) once at startup
/// so Instant Replay cache and settings stay strictly inside the Alcor folder.
pub fn set_portable_data_dir(dir: PathBuf) {
    let _ = PORTABLE_DATA_DIR.set(dir);
}

/// Resolves the portable application data root (`<alcor.exe dir>\data`).
pub fn portable_data_root() -> PathBuf {
    if let Some(dir) = PORTABLE_DATA_DIR.get() {
        return dir.clone();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            return parent.join("data");
        }
    }
    std::env::temp_dir().join("AlcorData")
}

/// Resolves the default Instant Replay disk-segment cache folder (`<alcor.exe dir>\data\cache`).
pub fn default_replay_cache_dir() -> PathBuf {
    portable_data_root().join("cache")
}

/// Resolves the Fault Trace storage folder (`<alcor.exe dir>\data\fault-trace`).
pub fn fault_trace_dir() -> PathBuf {
    portable_data_root().join("fault-trace")
}

/// Resolves the Game Stutter Trace storage folder (`<alcor.exe dir>\data\stutter-trace`).
pub fn stutter_trace_dir() -> PathBuf {
    portable_data_root().join("stutter-trace")
}

/// Returns true when two taskbar display selectors refer to the same display.
pub fn same_taskbar_display(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Sanitizes an application/game name into a safe Windows single-segment folder name.
/// Falls back to `"Desktop"` if empty or a Windows reserved device name.
pub fn sanitize_folder_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.trim().chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
        if out.chars().count() >= 64 {
            break;
        }
    }
    let cleaned = out.trim().trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        return "Desktop".into();
    }
    let upper = cleaned.to_ascii_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        format!("{cleaned}_")
    } else {
        cleaned.to_string()
    }
}

/// Detects the current foreground application/game folder name (`"Desktop"` when on the
/// Windows desktop shell, taskbar, or Alcor itself). Zero background cost: called only
/// at the exact moment a user saves a replay or takes a screenshot.
pub fn detect_foreground_app_folder_name() -> String {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
        };
        unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                return "Desktop".into();
            }
            let mut cls = [0u16; 64];
            let n = GetClassNameW(fg, &mut cls) as usize;
            let cls_name = String::from_utf16_lossy(&cls[..n]);
            if matches!(
                cls_name.as_str(),
                "WorkerW" | "Progman" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return "Desktop".into();
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            if pid == 0 || pid == std::process::id() {
                return "Desktop".into();
            }
            if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut buf = [0u16; 1024];
                let mut len = buf.len() as u32;
                let ok = QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    windows::core::PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok();
                let _ = CloseHandle(handle);
                if ok && len > 0 {
                    let full = String::from_utf16_lossy(&buf[..len as usize]);
                    let path = PathBuf::from(&full);
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Desktop");
                    if stem.eq_ignore_ascii_case("explorer")
                        || stem.eq_ignore_ascii_case("shellexperiencehost")
                        || stem.eq_ignore_ascii_case("searchhost")
                        || stem.eq_ignore_ascii_case("startmenuexperiencehost")
                        || stem.eq_ignore_ascii_case("alcor")
                    {
                        return "Desktop".into();
                    }
                    return sanitize_folder_name(stem);
                }
            }
        }
    }
    "Desktop".into()
}

/// Resolves the output directory for a replay clip or screenshot.
/// When `organize_by_app` is `false`, returns `base_dir` directly;
/// when `true`, creates and returns `base_dir/<AppName>` (or `Desktop`).
pub fn resolve_app_archive_dir(
    base_dir: &Path,
    organize_by_app: bool,
    override_app_name: Option<&str>,
) -> PathBuf {
    if !organize_by_app {
        let _ = std::fs::create_dir_all(base_dir);
        return base_dir.to_path_buf();
    }
    let folder = match override_app_name {
        Some(name) => sanitize_folder_name(name),
        None => detect_foreground_app_folder_name(),
    };
    let target = base_dir.join(folder);
    if std::fs::create_dir_all(&target).is_ok() {
        target
    } else {
        let _ = std::fs::create_dir_all(base_dir);
        base_dir.to_path_buf()
    }
}

/// Ensures a replay folder path is valid on the current machine and exists on disk.
/// If `configured` is empty or points to a missing drive / another PC's user profile,
/// automatically remaps to `fallback` and creates the directory.
pub fn ensure_portable_replay_dir(configured: &str, fallback: PathBuf) -> String {
    let trimmed = configured.trim();
    let candidate = if trimmed.is_empty() {
        fallback.clone()
    } else {
        let p = PathBuf::from(trimmed);
        // Check whether path already exists or its parent/root is accessible on this machine.
        // If someone copied settings.json from another PC (`C:\Users\OtherName\Videos`),
        // `create_dir_all` under another user's profile would fail or create a bogus folder;
        // detect mismatched `%USERPROFILE%` root cleanly and remap to this PC's Videos folder.
        let mismatched_user_root = std::env::var("USERPROFILE")
            .ok()
            .is_some_and(|cur_profile| {
                let cur_lower = cur_profile
                    .replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_ascii_lowercase();
                let p_lower = trimmed.replace('/', "\\").to_ascii_lowercase();
                if let Some(users_idx) = cur_lower.find("\\users\\") {
                    let users_prefix = &cur_lower[..users_idx + 7]; // e.g. "c:\users\"
                    let same_user =
                        p_lower == cur_lower || p_lower.starts_with(&format!("{cur_lower}\\"));
                    p_lower.starts_with(users_prefix) && !same_user
                } else {
                    false
                }
            });
        let root_missing = p.ancestors().last().is_some_and(|root| !root.exists());
        if mismatched_user_root || root_missing {
            fallback.clone()
        } else {
            p
        }
    };
    if std::fs::create_dir_all(&candidate).is_ok() {
        candidate.to_string_lossy().into_owned()
    } else {
        let _ = std::fs::create_dir_all(&fallback);
        fallback.to_string_lossy().into_owned()
    }
}

impl Default for AlcorReplaySettings {
    fn default() -> Self {
        let export_dir = default_replay_export_dir().to_string_lossy().into_owned();
        let temp_dir = default_replay_cache_dir().to_string_lossy().into_owned();
        Self {
            enabled: false,
            hotkey_toggle: "Ctrl+Shift+F10".into(),
            hotkey_save: "Ctrl+F10".into(),
            record_hotkey_toggle: "Ctrl+F9".into(),
            record_hotkey_pause: "Ctrl+Shift+F9".into(),
            mic_mute_hotkey: String::new(),
            export_dir,
            temp_dir,
            duration_secs: 300,
            resolution: "native".into(),
            fps: 60,
            bitrate_mbps: 0,
            hdr_mode: "autoToneMapSdr".into(),
            capture_system_audio: true,
            system_audio_device_id: String::new(),
            system_audio_volume_pct: 100,
            capture_mic: false,
            mic_device_id: String::new(),
            mic_gain_pct: 100,
            mic_noise_gate_enabled: false,
            mic_noise_gate_pct: 35,
            mic_ducking_enabled: false,
            mic_ducking_target_pct: 30,
            dual_audio_tracks: false,
            capture_cursor: true,
            record_countdown: true,
            record_indicator: true,
            record_indicator_position: PopupPosition::TopRight,
            buffer_mode: "auto".into(),
            memory_budget_mb: 1024,
            disk_segment_secs: 3,
            target_monitor: "primary".into(),
            organize_by_app: false,
            toast_click_mode: ToastClickMode::Off,
            toast_position: PopupPosition::TopCenter,
            toast_duration_ms: 2000,
            suppress_in_fullscreen: false,
            dc_toast_suppressed_date: None,
            auto_with_game: false,
        }
    }
}

/// Default initial column width for the modular Desktop Monitor Bento canvas.
pub const DESK_GRID_COLS: u8 = 12;
/// Maximum columns when expanding the Bento canvas horizontally.
pub const DESK_GRID_MAX_COLS: u8 = 32;
/// Maximum width in grid columns for a single module card.
pub const DESK_GRID_MAX_W: u8 = 16;
/// Maximum height in grid rows for a single module on the dense Bento canvas.
pub const DESK_GRID_MAX_H: u8 = 12;
/// Maximum vertical rows supported on the Bento canvas.
pub const DESK_GRID_MAX_ROWS: u8 = 36;
/// Maximum number of modules allowed on the Bento canvas simultaneously.
pub const DESK_MAX_MODULES: usize = 24;

/// Kind of independently placeable module on the modular Desktop Monitor canvas.
fn default_group_cols() -> u8 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DeskModuleKind {
    /// Grouped numeric card aggregating all checked metrics in one category
    /// (`"cpu"`, `"gpu"`, `"memory"`, `"disk"`, `"network"`, `"fps"`, `"other"`).
    Group {
        cat: String,
        /// Number of metric columns inside this card (`1..=4`, default `1`).
        #[serde(default = "default_group_cols")]
        cols: u8,
    },
    /// Standalone live 60-second curve for any metric (independent of numeric checkboxes).
    Curve { metric: String },
    /// Standalone bold single-metric KPI tile.
    Kpi { metric: String },
}

/// Computes the minimum `(min_w, min_h)` Bento grid cells required for a
/// `Group` card with `item_count` checked metrics laid out across `cols`
/// columns (`1..=4`) on the dense 12-column / 26px-row grid so no configured
/// metric is ever clipped or dropped, while keeping single-column cards compact.
pub fn desk_group_min_size(item_count: usize, cols: u8) -> (u8, u8) {
    let cols = cols.clamp(1, 4);
    let n = item_count.max(1);
    let rows = n.div_ceil(cols as usize);
    let min_w: u8 = match cols {
        1 => 3,
        2 => 5,
        3 => 7,
        _ => 9,
    };
    let min_h: u8 = match rows {
        0..=1 => 2,
        2 => 3,
        3..=4 => 4,
        5 => 5,
        6..=7 => 6,
        8 => 7,
        _ => 8,
    };
    (min_w, min_h)
}

/// Expands any `Group` card that is smaller than its dynamic minimum size for
/// the current checked-metric counts, then resolves collisions if any changed.
pub fn enforce_desk_group_min_sizes(
    modules: &mut [DeskModule],
    count_for_cat: impl Fn(&str) -> usize,
) -> bool {
    let mut changed = false;
    for m in modules.iter_mut() {
        if let DeskModuleKind::Group { cat, cols } = &mut m.kind {
            *cols = (*cols).clamp(1, 4);
            let (min_w, min_h) = desk_group_min_size(count_for_cat(cat), *cols);
            if m.w < min_w {
                m.w = min_w.min(DESK_GRID_MAX_W);
                m.x = m.x.min(DESK_GRID_MAX_COLS.saturating_sub(m.w));
                changed = true;
            }
            if m.h < min_h {
                m.h = min_h.min(DESK_GRID_MAX_H);
                changed = true;
            }
        }
    }
    if changed {
        resolve_desk_collisions(modules, None);
    }
    changed
}

/// One modular card on the Desktop Monitor Bento grid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeskModule {
    pub id: String,
    #[serde(flatten)]
    pub kind: DeskModuleKind,
    /// Grid column origin (`0..DESK_GRID_COLS`).
    pub x: u8,
    /// Grid row origin (`0..`).
    pub y: u8,
    /// Width in grid cells (`3..=DESK_GRID_COLS`).
    pub w: u8,
    /// Height in grid cells (`2..=DESK_GRID_MAX_H`).
    pub h: u8,
}

impl DeskModule {
    pub fn overlaps(&self, other: &Self) -> bool {
        self.x < other.x.saturating_add(other.w)
            && self.x.saturating_add(self.w) > other.x
            && self.y < other.y.saturating_add(other.h)
            && self.y.saturating_add(self.h) > other.y
    }
}

/// Default modular layout for the Desktop Monitor dense 12-column Bento canvas:
/// Left compact single-column CPU / GPU / Memory cards aligned cleanly alongside
/// Live FPS + CPU Utilization live curves on the right.
pub fn desk_template_modules(_template: &str) -> Vec<DeskModule> {
    let g = |id: &str, cat: &str, cols: u8, x, y, w, h| DeskModule {
        id: id.into(),
        kind: DeskModuleKind::Group {
            cat: cat.into(),
            cols,
        },
        x,
        y,
        w,
        h,
    };
    let c = |id: &str, metric: &str, x, y, w, h| DeskModule {
        id: id.into(),
        kind: DeskModuleKind::Curve {
            metric: metric.into(),
        },
        x,
        y,
        w,
        h,
    };
    vec![
        g("m1", "cpu", 1, 0, 0, 3, 4),
        g("m2", "gpu", 1, 0, 4, 3, 4),
        g("m3", "memory", 1, 0, 8, 3, 3),
        c("m4", "fps", 3, 0, 6, 4),
        c("m5", "cpu", 3, 4, 6, 7),
    ]
}

fn is_pre_version(version: &str, target: (u32, u32, u32)) -> bool {
    let mut parts = version
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|p| p.parse::<u32>().ok());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Some(maj)), Some(Some(min)), Some(Some(pat))) => (maj, min, pat) < target,
        _ => false,
    }
}

fn is_pre_1_0_2_version(version: &str) -> bool {
    is_pre_version(version, (1, 0, 2))
}

fn is_pre_1_0_4_version(version: &str) -> bool {
    is_pre_version(version, (1, 0, 4))
}

fn is_pre_1_2_0_version(version: &str) -> bool {
    !version.trim().is_empty() && is_pre_version(version, (1, 2, 0))
}

fn metric_category(m: alcor_core::monitors::Metric) -> &'static str {
    use alcor_core::monitors::Metric;
    match m {
        Metric::Cpu | Metric::CpuTemperature | Metric::CpuClock | Metric::CpuPower => "cpu",
        Metric::Memory | Metric::MemoryUsed | Metric::MemoryTemperature => "memory",
        Metric::Gpu
        | Metric::GpuTemperature
        | Metric::GpuHotspot
        | Metric::GpuMemoryTemperature
        | Metric::GpuMemory
        | Metric::GpuClock
        | Metric::GpuPower
        | Metric::GpuFan => "gpu",
        Metric::Npu => "npu",
        Metric::Disk | Metric::DiskActive | Metric::DiskTemperature => "disk",
        Metric::Network => "network",
        Metric::BoardFan => "board",
        Metric::Battery | Metric::BatteryPower | Metric::BatteryRemaining => "battery",
        Metric::Clock => "time",
        Metric::Uptime => "other",
        Metric::Frametime => "fps",
    }
}

/// Synthesizes a 12-column modular Desktop Monitor layout from a v1.0.0/v1.0.1
/// `settings.json` only if the user had customized categories, disabled charts,
/// or selected a non-default featured curve.
fn synthesize_v101_desk_modules(settings: &Settings) -> Option<Vec<DeskModule>> {
    let mut cats: Vec<&'static str> = Vec::new();
    let has_cat = |cat: &str| -> bool {
        settings
            .desktop_monitor
            .metrics
            .iter()
            .any(|r| metric_category(r.metric) == cat)
    };
    for m in &settings.desktop_monitor.order {
        let cat = metric_category(*m);
        if has_cat(cat) && !cats.contains(&cat) {
            cats.push(cat);
        }
    }
    for cat in [
        "cpu", "gpu", "memory", "disk", "network", "board", "battery", "time", "other", "fps",
    ] {
        if has_cat(cat) && !cats.contains(&cat) {
            cats.push(cat);
        }
    }
    let show_chart = settings.alcor.desktop_show_chart;
    let featured = settings.alcor.gamebar_featured.trim();
    let show_fps = settings.alcor.gamebar_show_fps || settings.alcor.gamebar_show_low_fps;
    let is_classic_cats = cats == ["cpu", "gpu", "memory"];
    if is_classic_cats && show_chart && show_fps && (featured.is_empty() || featured == "cpu") {
        return None;
    }

    let mut out = Vec::new();
    let mut next_id = 1u32;
    let mut y = 0u8;
    for cat in cats {
        let count = settings
            .desktop_monitor
            .metrics
            .iter()
            .filter(|r| metric_category(r.metric) == cat)
            .count();
        let h = (count as u8 + 1).clamp(2, 5);
        out.push(DeskModule {
            id: format!("m{next_id}"),
            kind: DeskModuleKind::Group {
                cat: cat.into(),
                cols: 1,
            },
            x: 0,
            y,
            w: 3,
            h,
        });
        next_id += 1;
        y = y.saturating_add(h);
    }
    if show_chart {
        let mut cy = 0u8;
        if show_fps {
            out.push(DeskModule {
                id: format!("m{next_id}"),
                kind: DeskModuleKind::Curve {
                    metric: "fps".into(),
                },
                x: 3,
                y: cy,
                w: 7,
                h: 6,
            });
            next_id += 1;
            cy = cy.saturating_add(6);
        }
        let curve_metric = if featured.is_empty() { "cpu" } else { featured };
        out.push(DeskModule {
            id: format!("m{next_id}"),
            kind: DeskModuleKind::Curve {
                metric: curve_metric.into(),
            },
            x: 3,
            y: cy,
            w: 7,
            h: 5,
        });
    } else if show_fps {
        out.push(DeskModule {
            id: format!("m{next_id}"),
            kind: DeskModuleKind::Group {
                cat: "fps".into(),
                cols: 1,
            },
            x: 0,
            y,
            w: 3,
            h: 3,
        });
    }
    (!out.is_empty()).then_some(out)
}

/// Removes empty leading top rows and leading left columns so the Bento grid
/// always anchors cleanly at `(0, 0)` without invisible dead margins.
pub fn compact_desk_top_rows(modules: &mut [DeskModule]) {
    if let Some(min_y) = modules.iter().map(|m| m.y).min()
        && min_y > 0
    {
        for m in modules.iter_mut() {
            m.y = m.y.saturating_sub(min_y);
        }
    }
    if let Some(min_x) = modules.iter().map(|m| m.x).min()
        && min_x > 0
    {
        for m in modules.iter_mut() {
            m.x = m.x.saturating_sub(min_x);
        }
    }
}

/// Deterministically pushes overlapping modules downward so no two modules collide.
pub fn resolve_desk_collisions(modules: &mut [DeskModule], moved_id: Option<&str>) {
    for _ in 0..32 {
        let mut changed = false;
        if let Some(mid) = moved_id
            && let Some(mi) = modules.iter().position(|m| m.id == mid)
        {
            let moved = modules[mi].clone();
            for (i, other) in modules.iter_mut().enumerate() {
                if i != mi && moved.overlaps(other) {
                    other.y = moved.y.saturating_add(moved.h).min(DESK_GRID_MAX_ROWS);
                    changed = true;
                }
            }
        }
        let len = modules.len();
        for i in 0..len {
            for j in (i + 1)..len {
                if moved_id.is_some_and(|mid| modules[i].id == mid || modules[j].id == mid) {
                    continue;
                }
                if modules[i].overlaps(&modules[j]) {
                    if modules[i].y <= modules[j].y {
                        let next_y = modules[i]
                            .y
                            .saturating_add(modules[i].h)
                            .min(DESK_GRID_MAX_ROWS);
                        if modules[j].y != next_y {
                            modules[j].y = next_y;
                            changed = true;
                        }
                    } else {
                        let next_y = modules[j]
                            .y
                            .saturating_add(modules[j].h)
                            .min(DESK_GRID_MAX_ROWS);
                        if modules[i].y != next_y {
                            modules[i].y = next_y;
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    compact_desk_top_rows(modules);
}

/// Finds the top-leftmost non-overlapping slot `(x, y)` within the active Bento
/// canvas span (at least `DESK_GRID_COLS`, up to `DESK_GRID_MAX_COLS`).
pub fn find_free_desk_slot(modules: &[DeskModule], w: u8, h: u8) -> (u8, u8) {
    let w = w.clamp(2, DESK_GRID_MAX_W);
    let h = h.clamp(2, DESK_GRID_MAX_H);
    let active_cols = modules
        .iter()
        .map(|m| m.x.saturating_add(m.w))
        .max()
        .unwrap_or(DESK_GRID_COLS)
        .max(DESK_GRID_COLS)
        .max(w)
        .min(DESK_GRID_MAX_COLS);
    for y in 0..DESK_GRID_MAX_ROWS {
        for x in 0..=(active_cols - w) {
            let cand = DeskModule {
                id: String::new(),
                kind: DeskModuleKind::Group {
                    cat: String::new(),
                    cols: 1,
                },
                x,
                y,
                w,
                h,
            };
            if !modules.iter().any(|m| m.overlaps(&cand)) {
                return (x, y);
            }
        }
    }
    let max_y = modules
        .iter()
        .map(|m| m.y.saturating_add(m.h))
        .max()
        .unwrap_or(0);
    (0, max_y.min(DESK_GRID_MAX_ROWS))
}

/// Clamps coordinates/sizes, upgrades the legacy 8-column default layout to the
/// dense 12-column default, assigns missing IDs, resolves collisions, and caps module count.
pub fn sanitize_desk_modules(modules: &mut Vec<DeskModule>) {
    // Detect exact legacy 8-column default layout (5 cards: CPU 2x2, GPU 2x2, Mem 2x1, FPS 5x3, CPU 5x2)
    // and upgrade seamlessly to the dense 12-column default layout.
    let is_legacy_8col_default = modules.len() == 5
        && modules[0].x == 0
        && modules[0].y == 0
        && modules[0].w == 2
        && modules[0].h == 2
        && modules[1].x == 0
        && modules[1].y == 2
        && modules[1].w == 2
        && modules[1].h == 2
        && modules[2].x == 0
        && modules[2].y == 4
        && modules[2].w == 2
        && modules[2].h == 1
        && modules[3].x == 2
        && modules[3].y == 0
        && modules[3].w == 5
        && modules[3].h == 3
        && modules[4].x == 2
        && modules[4].y == 3
        && modules[4].w == 5
        && modules[4].h == 2;
    if is_legacy_8col_default {
        *modules = desk_template_modules("classic");
        return;
    }

    modules.truncate(DESK_MAX_MODULES);
    let mut seen_ids = std::collections::HashSet::with_capacity(modules.len());
    for (idx, m) in modules.iter_mut().enumerate() {
        if m.id.trim().is_empty() || !seen_ids.insert(m.id.clone()) {
            let mut n = idx + 1;
            while !seen_ids.insert(format!("m{n}")) {
                n += 1;
            }
            m.id = format!("m{n}");
        }
        let (min_w, min_h) = match &mut m.kind {
            DeskModuleKind::Group { cols, .. } => {
                *cols = (*cols).clamp(1, 4);
                (3, 2)
            }
            DeskModuleKind::Curve { .. } => (4, 4),
            DeskModuleKind::Kpi { .. } => (3, 2),
        };
        m.w = m.w.clamp(min_w, DESK_GRID_MAX_W);
        m.h = m.h.clamp(min_h, DESK_GRID_MAX_H);
        m.x = m.x.min(DESK_GRID_MAX_COLS - m.w);
        m.y = m.y.min(DESK_GRID_MAX_ROWS);
    }
    resolve_desk_collisions(modules, None);
}

/// Built-in default preset identifier.
pub const DEFAULT_DESK_PRESET_ID: &str = "default";

/// Named custom Desktop Monitor preset storing modular Bento layout, scale, spacing,
/// and background appearance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeskPreset {
    pub id: String,
    /// Display name (empty for `"default"` means use localized default preset label).
    pub name: String,
    pub modules: Vec<DeskModule>,
    pub font_scale_pct: u8,
    pub section_gap: u8,
    pub opacity: u8,
    pub transparent: bool,
    pub text_shadow: bool,
    pub bg_theme: String,
}

impl Default for DeskPreset {
    fn default() -> Self {
        Self {
            id: DEFAULT_DESK_PRESET_ID.into(),
            name: String::new(),
            modules: desk_template_modules("classic"),
            font_scale_pct: 100,
            section_gap: 4,
            opacity: 15,
            transparent: true,
            text_shadow: true,
            bg_theme: "dark".into(),
        }
    }
}

impl DeskPreset {
    pub fn sanitized(&mut self) {
        if self.id.trim().is_empty() {
            self.id = DEFAULT_DESK_PRESET_ID.into();
        }
        self.name = self.name.trim().chars().take(48).collect();
        self.font_scale_pct = self.font_scale_pct.clamp(65, 180);
        self.section_gap = self.section_gap.min(24);
        self.opacity = self.opacity.clamp(5, 100);
        if !matches!(self.bg_theme.as_str(), "system" | "dark" | "light") {
            self.bg_theme = "dark".into();
        }
        if self.modules.is_empty() {
            self.modules = desk_template_modules("classic");
        }
        sanitize_desk_modules(&mut self.modules);
    }
}

/// Layout form inside Desktop Monitor Minimal Mode (Scheme 1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MinimalLayoutForm {
    /// 2D free-assembly grid cards with icons on the left and unit-only values on the right.
    #[default]
    Grid,
    /// Compact single-row horizontal OSD bar (top-bar style).
    Strip,
}

/// One hardware group inside Minimal Mode's Single-Row Horizontal Strip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MinimalStripGroup {
    /// Hardware group key: `"cpu"`, `"gpu:0"`, `"gpu:1"`, `"memory"`, `"disk"`, `"network"`, `"fps"`, `"battery"`.
    pub cat: String,
    /// Ordered metric keys shown after this hardware icon (e.g. `["cpu", "cpuTemperature", "cpuPower"]`).
    pub metrics: Vec<String>,
}

impl Default for MinimalStripGroup {
    fn default() -> Self {
        Self {
            cat: "cpu".into(),
            metrics: vec!["cpu".into(), "cpuTemperature".into()],
        }
    }
}

/// Default single-row strip groups for Minimal Mode.
pub fn default_minimal_strip_groups() -> Vec<MinimalStripGroup> {
    vec![
        MinimalStripGroup {
            cat: "cpu".into(),
            metrics: vec!["cpu".into(), "cpuTemperature".into(), "cpuPower".into()],
        },
        MinimalStripGroup {
            cat: "gpu:0".into(),
            metrics: vec![
                "gpu".into(),
                "gpuTemperature".into(),
                "gpuMemory".into(),
                "gpuPower".into(),
            ],
        },
        MinimalStripGroup {
            cat: "memory".into(),
            metrics: vec!["memoryUsed".into()],
        },
        MinimalStripGroup {
            cat: "fps".into(),
            metrics: vec!["fps".into(), "fps_low".into()],
        },
    ]
}

/// Default 2D grid modules for Minimal Mode (compact single-column icon+value stack).
pub fn default_minimal_grid_modules() -> Vec<DeskModule> {
    let g = |id: &str, cat: &str, cols: u8, x, y, w, h| DeskModule {
        id: id.into(),
        kind: DeskModuleKind::Group {
            cat: cat.into(),
            cols,
        },
        x,
        y,
        w,
        h,
    };
    vec![
        g("m-cpu", "cpu", 2, 0, 0, 5, 3),
        g("m-gpu0", "gpu:0", 2, 0, 3, 5, 3),
        g("m-mem", "memory", 2, 0, 6, 5, 2),
        g("m-fps", "fps", 2, 0, 8, 5, 2),
    ]
}

/// Saved preset inside Desktop Monitor Minimal Mode (remembers Grid vs Strip form & appearance).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MinimalDeskPreset {
    pub id: String,
    pub name: String,
    pub form: MinimalLayoutForm,
    pub modules: Vec<DeskModule>,
    pub strip_groups: Vec<MinimalStripGroup>,
    pub strip_separator: bool,
    pub font_scale_pct: u8,
    pub section_gap: u8,
    pub opacity: u8,
    pub transparent: bool,
    pub text_shadow: bool,
    pub bg_theme: String,
}

impl Default for MinimalDeskPreset {
    fn default() -> Self {
        Self {
            id: DEFAULT_DESK_PRESET_ID.into(),
            name: String::new(),
            form: MinimalLayoutForm::Grid,
            modules: default_minimal_grid_modules(),
            strip_groups: default_minimal_strip_groups(),
            strip_separator: true,
            font_scale_pct: 100,
            section_gap: 4,
            opacity: 20,
            transparent: true,
            text_shadow: true,
            bg_theme: "dark".into(),
        }
    }
}

impl MinimalDeskPreset {
    pub fn sanitized(&mut self) {
        if self.id.trim().is_empty() {
            self.id = DEFAULT_DESK_PRESET_ID.into();
        }
        self.name = self.name.trim().chars().take(48).collect();
        self.font_scale_pct = self.font_scale_pct.clamp(65, 180);
        self.section_gap = self.section_gap.min(24);
        self.opacity = self.opacity.clamp(5, 100);
        if !matches!(self.bg_theme.as_str(), "system" | "dark" | "light") {
            self.bg_theme = "dark".into();
        }
        if self.modules.is_empty() {
            self.modules = default_minimal_grid_modules();
        }
        sanitize_desk_modules(&mut self.modules);
        self.strip_groups.retain(|g| !g.cat.trim().is_empty());
        if self.strip_groups.is_empty() {
            self.strip_groups = default_minimal_strip_groups();
        }
    }
}

/// Quick action triggered by middle-clicking the system tray icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrayMiddleAction {
    #[default]
    None,
    ToggleDesktopMonitor,
    QuickScreenshot,
    ToggleRecord,
    SaveReplay,
}

/// System Fault Trace (`系统 → 故障追踪`) settings (OFF by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FaultTraceSettings {
    pub enabled: bool,
    /// Sampling interval in seconds (`1..=5`, default `2`).
    pub interval_secs: u8,
    /// Rolling ring log size cap in MiB (`32..=512`, default `128`).
    pub max_size_mb: u16,
    /// Collect Windows System & Application fault events (WHEA, Kernel-Power, TDR, disk).
    pub include_event_logs: bool,
    /// Scan & attach small Minidump crash metadata when exporting.
    pub include_minidump: bool,
}

impl Default for FaultTraceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_secs: 2,
            max_size_mb: 128,
            include_event_logs: true,
            include_minidump: true,
        }
    }
}

/// Trigger mode for the Desktop Monitor visibility hotkey.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DesktopHotkeyMode {
    /// Press once to toggle visibility on/off (default).
    #[default]
    Toggle,
    /// Hold to peek while pressed, release to hide (suppresses toggle toast).
    Hold,
}

/// System & Game Stutter Trace (`系统 → 卡顿追踪`) settings (OFF by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StutterTraceSettings {
    pub enabled: bool,
    /// Enable game frametime spike tracking inside System Stutter Trace (effective when
    /// both `enabled` and global `game_features_enabled` are true; default true).
    pub game_stutter_enabled: bool,
    /// Frametime spike trigger threshold in milliseconds (`30..=500`, default `80`).
    pub threshold_ms: u16,
    /// Manual mark stutter hotkey (empty = unbound by default).
    pub mark_stutter_hotkey: String,
    /// Manual mark game-entered hotkey (empty = unbound by default).
    pub mark_game_start_hotkey: String,
    /// Record matching Instant Replay timestamp when Replay is active.
    pub link_replay_timestamp: bool,
    /// User-defined A/B test label for current session.
    pub experiment_tag: String,
    /// Depth driver trace duration in minutes (`10..=180`, or `0` = unlimited / manual stop).
    pub deep_trace_minutes: u16,
    /// Automatically stop depth driver trace when the tracked game exits.
    pub deep_trace_stop_on_exit: bool,
}

impl Default for StutterTraceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            game_stutter_enabled: false,
            threshold_ms: 80,
            mark_stutter_hotkey: String::new(),
            mark_game_start_hotkey: String::new(),
            link_replay_timestamp: true,
            experiment_tag: String::new(),
            deep_trace_minutes: 30,
            deep_trace_stop_on_exit: true,
        }
    }
}

/// Proactive hardware overheat & high-RAM popup alerts (independent thresholds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlcorHardwareAlertSettings {
    pub cpu_temp_enabled: bool,
    pub cpu_temp_c: u16,
    pub gpu_temp_enabled: bool,
    pub gpu_temp_c: u16,
    pub ram_enabled: bool,
    pub ram_pct: u8,
    pub toast_position: PopupPosition,
    pub toast_duration_ms: u32,
    /// Hide hardware alert toasts in fullscreen (default false = pure click-through).
    pub suppress_in_fullscreen: bool,
}

impl Default for AlcorHardwareAlertSettings {
    fn default() -> Self {
        Self {
            cpu_temp_enabled: false,
            cpu_temp_c: 90,
            gpu_temp_enabled: false,
            gpu_temp_c: 85,
            ram_enabled: false,
            ram_pct: 90,
            toast_position: PopupPosition::TopCenter,
            toast_duration_ms: 2000,
            suppress_in_fullscreen: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlcorSettings {
    /// Master switch controlling execution of all game-specific features
    /// (default OFF for fresh installs; auto-enabled during upgrade migration if any game feature was configured).
    pub game_features_enabled: bool,
    /// When true (with `game_features_enabled` true), game features remain active at runtime
    /// while their scattered UI controls and process menu items are hidden outside the Game Features card.
    pub game_features_hide_elsewhere: bool,
    /// Desktop Monitor visibility hotkey trigger mode (`Toggle` vs `Hold`).
    pub desktop_hotkey_mode: DesktopHotkeyMode,
    pub media: AlcorMediaSettings,
    pub lock_keys: AlcorLockKeysSettings,
    pub replay: AlcorReplaySettings,
    pub power: AlcorPowerSettings,
    pub rtss: AlcorRtssSettings,
    pub screenshot: AlcorScreenshotSettings,
    /// Proactive CPU/GPU overheat & high RAM popup alert settings.
    pub hardware_alert: AlcorHardwareAlertSettings,
    /// Unified game recognition rules (FPS mode, custom game whitelist & blacklist).
    pub game_rules: GameRules,
    /// Unlimited user-defined Desktop Monitor presets (always contains at least 1 preset).
    pub desktop_presets: Vec<DeskPreset>,
    /// Currently active Desktop Monitor preset ID.
    pub desktop_active_preset_id: String,
    /// Automatically open Desktop Monitor when entering a recognized game (and close on game exit if auto-opened).
    pub desktop_auto_open_with_game: bool,
    /// Automatically switch Desktop Monitor presets when entering/exiting recognized games.
    pub desktop_auto_switch_preset: bool,
    /// Preset ID applied automatically while a recognized game is in the foreground.
    pub desktop_game_preset_id: String,
    /// Preset ID applied automatically when returning to desktop / non-game apps.
    pub desktop_idle_preset_id: String,
    /// Optional global hotkey to cycle through saved Desktop Monitor presets (empty = disabled).
    pub desktop_preset_hotkey: String,
    /// Optional global hotkey to cycle Desktop Monitor styles (Standard -> Minimal Grid -> Minimal Strip, empty = disabled).
    pub desktop_style_cycle_hotkey: String,
    /// Show seconds (`HH:MM:SS` vs `HH:MM`) in Desktop Monitor's real-time Clock module.
    pub desktop_clock_show_seconds: bool,
    /// Behavior of FPS-only Desktop Monitor modules when no active game/FPS is detected.
    pub desktop_fps_idle_mode: FpsIdleMode,
    /// Optional read-only local shared memory telemetry API (`Local\AlcorTelemetryV1`, default OFF).
    pub telemetry_shm_enabled: bool,
    /// Page displayed when launching Alcor or reopening the main window from the tray
    /// (`"last"`, `"processes"`, `"performance"`, `"services"`, `"startup"`, `"network"`,
    /// `"components"`, `"settings"`, `"system"`, or `"about"`).
    pub default_page: String,
    /// Modular Bento grid modules rendered by the Desktop Monitor window.
    pub desktop_modules: Vec<DeskModule>,
    /// Featured metric shown in the Desktop Monitor 1st 60s graph (legacy mirror of `desktop_featured_charts[0]`).
    pub gamebar_featured: String,
    /// Up to 4 simultaneous curve metrics shown in the Desktop Monitor curve zone.
    pub desktop_featured_charts: Vec<String>,
    pub gamebar_show_fps: bool,
    pub gamebar_show_low_fps: bool,
    /// When true, Desktop Monitor uses 100% pure transparency (NO Acrylic blur) and locks opacity.
    pub desktop_transparent: bool,
    /// When true (and `desktop_transparent` is enabled), adds a subtle 1 px inverse
    /// text shadow behind Desktop Monitor labels & values for high legibility on bright/dark scenes.
    pub desktop_text_shadow: bool,
    /// Legacy mirror of `desktop_chart_dock != ChartDock::Off`.
    pub desktop_show_chart: bool,
    /// Docking side of the curve zone (`Off` / `Right` / `Left` / `Top` / `Bottom`).
    pub desktop_chart_dock: ChartDock,
    /// Numbers zone column count (`0` = Auto, `1..=4` = fixed columns).
    pub desktop_metrics_cols: u8,
    /// Spacing (DIPs, 0..=24) between the Numbers zone and Curves zone.
    pub desktop_section_gap: u8,
    /// "system" | "dark" | "light"
    pub desktop_bg_theme: String,
    /// Primary pane ratio percentage (30..=70) for the numbers zone.
    pub desktop_left_ratio_pct: u8,
    /// Optional manually resized overall panel size (logical DIPs).
    pub desktop_custom_width: Option<f32>,
    pub desktop_custom_height: Option<f32>,
    /// Font / UI scale inside Desktop Monitor (65..=180).
    pub desktop_font_scale_pct: u8,
    /// Status toast position, stay duration & fullscreen behavior when toggling Desktop Monitor.
    pub desktop_toast_position: PopupPosition,
    pub desktop_toast_duration_ms: u32,
    pub desktop_toast_suppress_in_fullscreen: bool,
    pub gamebar_hotkey: String,
    /// Disable hovering the Taskbar Monitor to pop up the floating detail panel
    /// (hover highlight visual effect on the widget itself is preserved).
    pub taskbar_disable_hover_panel: bool,
    /// Disable left-clicking the Taskbar Monitor to open/toggle the main window.
    pub taskbar_disable_left_click: bool,
    /// Disable right-clicking the Taskbar Monitor to open its control panel.
    pub taskbar_disable_right_click: bool,
    /// Display order of Desktop Monitor metric groups ("cpu", "gpu", "memory", "disk", "network", "other", "fps").
    pub desktop_cat_order: Vec<String>,
    /// Display order of FPS metrics inside the Frame Rate group ("fps", "fps_low").
    pub desktop_fps_order: Vec<String>,
    /// Master switch for high/critical alert coloring across Desktop Monitor, Taskbar Monitor, and Tray Icon.
    pub thresholds_enabled: bool,
    // ---- Desktop Monitor Minimal Mode (completely isolated from Standard Mode) ----
    /// When true, Desktop Monitor renders Minimal Mode (zero text labels, unit-only values).
    pub desktop_minimal_mode: bool,
    /// Active layout form inside Minimal Mode: `Grid` or `Strip` (single-row horizontal bar).
    pub desktop_minimal_form: MinimalLayoutForm,
    /// Independent 2D Bento modules for Minimal Grid form.
    pub desktop_minimal_modules: Vec<DeskModule>,
    /// Independent ordered hardware groups for Minimal Single-Row Strip form.
    pub desktop_minimal_strip_groups: Vec<MinimalStripGroup>,
    /// Show thin vertical separator `|` between hardware groups in Minimal Strip form.
    pub desktop_minimal_strip_separator: bool,
    /// Independent unlimited presets for Minimal Mode (each belongs strictly to Grid or Strip).
    pub desktop_minimal_presets: Vec<MinimalDeskPreset>,
    /// Legacy/active Minimal Mode preset ID (kept synced with the currently active Minimal form).
    pub desktop_minimal_active_preset_id: String,
    /// Independent active preset ID for Minimal Grid form.
    pub desktop_minimal_grid_active_preset_id: String,
    /// Independent active preset ID for Minimal Strip form.
    pub desktop_minimal_strip_active_preset_id: String,
    /// Independent font scale for Minimal Grid form (`65..=180`).
    pub desktop_minimal_font_scale_pct: u8,
    /// Independent module spacing for Minimal Grid form (`0..=24`).
    pub desktop_minimal_section_gap: u8,
    /// Independent background opacity for Minimal Grid form (`5..=100`).
    pub desktop_minimal_opacity: u8,
    /// Independent pure-transparent flag for Minimal Grid form.
    pub desktop_minimal_transparent: bool,
    /// Independent inverse text-shadow flag for Minimal Grid form.
    pub desktop_minimal_text_shadow: bool,
    /// Independent background theme (`"system"` | `"dark"` | `"light"`) for Minimal Grid form.
    pub desktop_minimal_bg_theme: String,
    /// Independent font scale for Minimal Strip form (`65..=180`).
    pub desktop_minimal_strip_font_scale_pct: u8,
    /// Independent module spacing for Minimal Strip form (`0..=24`).
    pub desktop_minimal_strip_section_gap: u8,
    /// Independent background opacity for Minimal Strip form (`5..=100`).
    pub desktop_minimal_strip_opacity: u8,
    /// Independent pure-transparent flag for Minimal Strip form.
    pub desktop_minimal_strip_transparent: bool,
    /// Independent inverse text-shadow flag for Minimal Strip form.
    pub desktop_minimal_strip_text_shadow: bool,
    /// Independent background theme (`"system"` | `"dark"` | `"light"`) for Minimal Strip form.
    pub desktop_minimal_strip_bg_theme: String,
    /// Independent saved screen position & edge anchor for Minimal Grid form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop_minimal_grid_position: Option<[i32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop_minimal_grid_anchor: Option<DeskAnchor>,
    /// Independent saved screen position & edge anchor for Minimal Single-Row Strip form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop_minimal_strip_position: Option<[i32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop_minimal_strip_anchor: Option<DeskAnchor>,
    // ---- MCP Scheme B 3-Tier Opt-in Permissions (all OFF by default) ----
    /// Allow MCP AI clients to configure Desktop/Minimal/Taskbar monitors, presets, media & capture.
    pub mcp_allow_components: bool,
    /// Allow MCP AI clients to adjust non-system process priority/efficiency/rules & game lists.
    pub mcp_allow_processes: bool,
    /// High-risk: allow MCP AI clients to terminate non-system processes and start/stop third-party services.
    pub mcp_allow_destructive: bool,
    // ---- Tray Middle-Click Quick Action & Status Dot ----
    pub tray_middle_action: TrayMiddleAction,
    /// Show a priority-ordered solid status dot at the top-right corner of the
    /// tray icon (Red = Recording, Yellow = Instant Replay, Blue = Update).
    pub tray_status_dot: bool,
    // ---- System Fault Trace & Game Stutter Trace ----
    pub fault_trace: FaultTraceSettings,
    pub stutter_trace: StutterTraceSettings,
}

impl AlcorSettings {
    /// Whether game-specific runtime features (FPS sampling, game presets, game power plans,
    /// game replay auto-trigger, game stutter trace) are active.
    pub fn game_features_active(&self) -> bool {
        self.game_features_enabled
    }

    /// Whether game-specific UI entries outside the unified Settings → Game Features card
    /// (per-page cards, Desktop Monitor FPS/preset controls, Thresholds frametime, process context menu)
    /// should be visible.
    pub fn game_features_shown_elsewhere(&self) -> bool {
        self.game_features_enabled && !self.game_features_hide_elsewhere
    }
}

impl Default for AlcorSettings {
    fn default() -> Self {
        Self {
            game_features_enabled: false,
            game_features_hide_elsewhere: false,
            desktop_hotkey_mode: DesktopHotkeyMode::Toggle,
            media: AlcorMediaSettings::default(),
            lock_keys: AlcorLockKeysSettings::default(),
            replay: AlcorReplaySettings::default(),
            power: AlcorPowerSettings::default(),
            rtss: AlcorRtssSettings::default(),
            screenshot: AlcorScreenshotSettings::default(),
            hardware_alert: AlcorHardwareAlertSettings::default(),
            game_rules: GameRules::default(),
            desktop_presets: vec![DeskPreset::default()],
            desktop_active_preset_id: DEFAULT_DESK_PRESET_ID.into(),
            desktop_auto_open_with_game: false,
            desktop_auto_switch_preset: false,
            desktop_game_preset_id: String::new(),
            desktop_idle_preset_id: String::new(),
            desktop_preset_hotkey: String::new(),
            desktop_style_cycle_hotkey: String::new(),
            desktop_clock_show_seconds: false,
            desktop_fps_idle_mode: FpsIdleMode::AlwaysShow,
            telemetry_shm_enabled: false,
            default_page: "processes".into(),
            desktop_modules: desk_template_modules("classic"),
            gamebar_featured: "cpu".into(),
            desktop_featured_charts: vec!["cpu".into()],
            gamebar_show_fps: true,
            gamebar_show_low_fps: true,
            desktop_transparent: true,
            desktop_text_shadow: true,
            desktop_show_chart: true,
            desktop_chart_dock: ChartDock::Right,
            desktop_metrics_cols: 0,
            desktop_section_gap: 4,
            desktop_bg_theme: "dark".into(),
            desktop_left_ratio_pct: 42,
            desktop_custom_width: None,
            desktop_custom_height: None,
            desktop_font_scale_pct: 100,
            desktop_toast_position: PopupPosition::TopCenter,
            desktop_toast_duration_ms: 2000,
            desktop_toast_suppress_in_fullscreen: false,
            gamebar_hotkey: "Ctrl+KeyI".into(),
            taskbar_disable_hover_panel: false,
            taskbar_disable_left_click: false,
            taskbar_disable_right_click: false,
            desktop_cat_order: vec![
                "cpu".into(),
                "gpu".into(),
                "memory".into(),
                "disk".into(),
                "network".into(),
                "time".into(),
                "other".into(),
                "fps".into(),
            ],
            desktop_fps_order: vec!["fps".into(), "fps_low".into()],
            thresholds_enabled: true,
            desktop_minimal_mode: false,
            desktop_minimal_form: MinimalLayoutForm::Grid,
            desktop_minimal_modules: default_minimal_grid_modules(),
            desktop_minimal_strip_groups: default_minimal_strip_groups(),
            desktop_minimal_strip_separator: true,
            desktop_minimal_presets: vec![
                MinimalDeskPreset::default(),
                MinimalDeskPreset {
                    id: "default-strip".into(),
                    form: MinimalLayoutForm::Strip,
                    ..MinimalDeskPreset::default()
                },
            ],
            desktop_minimal_active_preset_id: DEFAULT_DESK_PRESET_ID.into(),
            desktop_minimal_grid_active_preset_id: DEFAULT_DESK_PRESET_ID.into(),
            desktop_minimal_strip_active_preset_id: "default-strip".into(),
            desktop_minimal_font_scale_pct: 100,
            desktop_minimal_section_gap: 4,
            desktop_minimal_opacity: 20,
            desktop_minimal_transparent: true,
            desktop_minimal_text_shadow: true,
            desktop_minimal_bg_theme: "dark".into(),
            desktop_minimal_strip_font_scale_pct: 100,
            desktop_minimal_strip_section_gap: 4,
            desktop_minimal_strip_opacity: 20,
            desktop_minimal_strip_transparent: true,
            desktop_minimal_strip_text_shadow: true,
            desktop_minimal_strip_bg_theme: "dark".into(),
            desktop_minimal_grid_position: None,
            desktop_minimal_grid_anchor: None,
            desktop_minimal_strip_position: None,
            desktop_minimal_strip_anchor: None,
            mcp_allow_components: false,
            mcp_allow_processes: false,
            mcp_allow_destructive: false,
            tray_middle_action: TrayMiddleAction::None,
            tray_status_dot: true,
            fault_trace: FaultTraceSettings::default(),
            stutter_trace: StutterTraceSettings::default(),
        }
    }
}

/// Cross-mode resolved Desktop Monitor preset reference (`Standard` vs `Minimal` Grid/Strip).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResolvedDeskPreset<'a> {
    Standard(&'a DeskPreset),
    Minimal(&'a MinimalDeskPreset),
}

impl AlcorSettings {
    /// Encodes a Standard Mode preset ID into a cross-mode reference (`"std:<id>"`).
    pub fn encode_std_preset_ref(id: &str) -> String {
        format!("std:{id}")
    }

    /// Encodes a Minimal Mode preset ID into a cross-mode reference (`"min:<id>"`).
    pub fn encode_min_preset_ref(id: &str) -> String {
        format!("min:{id}")
    }

    /// Returns the cross-mode reference for the currently active Desktop Monitor preset.
    pub fn current_desk_preset_ref(&self) -> String {
        if self.desktop_minimal_mode {
            Self::encode_min_preset_ref(self.active_minimal_preset_id(self.desktop_minimal_form))
        } else {
            Self::encode_std_preset_ref(&self.desktop_active_preset_id)
        }
    }

    /// Returns the active preset ID for the specified Minimal form (`Grid` or `Strip`).
    pub fn active_minimal_preset_id(&self, form: MinimalLayoutForm) -> &str {
        let per_form = match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_grid_active_preset_id.as_str(),
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_active_preset_id.as_str(),
        };
        if !per_form.is_empty() {
            per_form
        } else {
            self.desktop_minimal_active_preset_id.as_str()
        }
    }

    /// Updates the active preset ID for `form` and keeps the legacy mirror synced when `form` is active.
    pub fn set_active_minimal_preset_id(&mut self, form: MinimalLayoutForm, id: String) {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_grid_active_preset_id = id.clone(),
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_active_preset_id = id.clone(),
        }
        if self.desktop_minimal_form == form {
            self.desktop_minimal_active_preset_id = id;
        }
    }

    /// Returns the number of saved presets strictly belonging to the currently active mode
    /// (`Standard`, `Minimal Grid`, or `Minimal Strip`).
    pub fn current_mode_preset_count(&self) -> usize {
        if self.desktop_minimal_mode {
            let form = self.desktop_minimal_form;
            self.desktop_minimal_presets
                .iter()
                .filter(|p| p.form == form)
                .count()
        } else {
            self.desktop_presets.len()
        }
    }

    pub fn minimal_font_scale_pct(&self, form: MinimalLayoutForm) -> u8 {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_font_scale_pct,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_font_scale_pct,
        }
    }

    pub fn set_minimal_font_scale_pct(&mut self, form: MinimalLayoutForm, val: u8) {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_font_scale_pct = val,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_font_scale_pct = val,
        }
    }

    pub fn minimal_section_gap(&self, form: MinimalLayoutForm) -> u8 {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_section_gap,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_section_gap,
        }
    }

    pub fn set_minimal_section_gap(&mut self, form: MinimalLayoutForm, val: u8) {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_section_gap = val,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_section_gap = val,
        }
    }

    pub fn minimal_opacity(&self, form: MinimalLayoutForm) -> u8 {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_opacity,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_opacity,
        }
    }

    pub fn set_minimal_opacity(&mut self, form: MinimalLayoutForm, val: u8) {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_opacity = val,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_opacity = val,
        }
    }

    pub fn minimal_transparent(&self, form: MinimalLayoutForm) -> bool {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_transparent,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_transparent,
        }
    }

    pub fn set_minimal_transparent(&mut self, form: MinimalLayoutForm, val: bool) {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_transparent = val,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_transparent = val,
        }
    }

    pub fn minimal_text_shadow(&self, form: MinimalLayoutForm) -> bool {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_text_shadow,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_text_shadow,
        }
    }

    pub fn set_minimal_text_shadow(&mut self, form: MinimalLayoutForm, val: bool) {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_text_shadow = val,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_text_shadow = val,
        }
    }

    pub fn minimal_bg_theme(&self, form: MinimalLayoutForm) -> &str {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_bg_theme.as_str(),
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_bg_theme.as_str(),
        }
    }

    pub fn set_minimal_bg_theme(&mut self, form: MinimalLayoutForm, val: String) {
        match form {
            MinimalLayoutForm::Grid => self.desktop_minimal_bg_theme = val,
            MinimalLayoutForm::Strip => self.desktop_minimal_strip_bg_theme = val,
        }
    }

    /// Resolves a cross-mode preset reference (`"std:<id>"`, `"min:<id>"`, or legacy plain `"<id>"`)
    /// against both Standard and Minimal preset lists without losing legacy configurations.
    pub fn resolve_desk_preset_ref(&self, raw: &str) -> Option<ResolvedDeskPreset<'_>> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(id) = trimmed.strip_prefix("std:") {
            return self
                .desktop_presets
                .iter()
                .find(|p| p.id == id)
                .map(ResolvedDeskPreset::Standard);
        }
        if let Some(id) = trimmed.strip_prefix("min:") {
            return self
                .desktop_minimal_presets
                .iter()
                .find(|p| p.id == id)
                .map(ResolvedDeskPreset::Minimal);
        }
        // Legacy plain ID fallback: prefer active mode first, then search the other mode.
        if self.desktop_minimal_mode {
            self.desktop_minimal_presets
                .iter()
                .find(|p| p.id == trimmed)
                .map(ResolvedDeskPreset::Minimal)
                .or_else(|| {
                    self.desktop_presets
                        .iter()
                        .find(|p| p.id == trimmed)
                        .map(ResolvedDeskPreset::Standard)
                })
        } else {
            self.desktop_presets
                .iter()
                .find(|p| p.id == trimmed)
                .map(ResolvedDeskPreset::Standard)
                .or_else(|| {
                    self.desktop_minimal_presets
                        .iter()
                        .find(|p| p.id == trimmed)
                        .map(ResolvedDeskPreset::Minimal)
                })
        }
    }

    /// Returns `true` if `stored_ref` (which may be `"std:<id>"`, `"min:<id>"`, or a legacy plain ID)
    /// matches the canonical cross-mode reference `candidate_ref`.
    pub fn matches_desk_preset_ref(&self, stored_ref: &str, candidate_ref: &str) -> bool {
        if stored_ref == candidate_ref {
            return true;
        }
        match (
            self.resolve_desk_preset_ref(stored_ref),
            self.resolve_desk_preset_ref(candidate_ref),
        ) {
            (Some(ResolvedDeskPreset::Standard(a)), Some(ResolvedDeskPreset::Standard(b))) => {
                a.id == b.id
            }
            (Some(ResolvedDeskPreset::Minimal(a)), Some(ResolvedDeskPreset::Minimal(b))) => {
                a.id == b.id
            }
            _ => false,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::default(),
            theme: Theme::default(),
            onboarding: 0,
            seen_version: String::new(),
            close_to_tray: true,
            tray_icon: TrayIcon::Hidden,
            tray_metric: TrayMetric::default(),
            tray_card: false,
            tray_menu: TrayMenu::default(),
            minimized_interval: 1000,
            tray_interval: 1000,
            desktop_monitor: DesktopMonitor::default(),
            taskbar_monitor: TaskbarMonitor::default(),
            thresholds: Thresholds::default(),
            hotkey: DEFAULT_HOTKEY.into(),
            hotkey_enabled: false,
            rules: Vec::new(),
            history: false,
            history_keep_days: HistoryLimit::default().days,
            history_keep_bytes: HistoryLimit::default().bytes,
            history_detail: HistoryDetail::default(),
            history_dir: None,
            history_record: RecordGroups::default(),
            history_processes: Recording::default().processes,
            kernel_sensors: true,
            ai_access: false,
            update_check: true,
            update_notify: true,
            update_channel: UpdateChannel::default(),
            update_route: UpdateRoute::default(),
            update_proxy: crate::config::PROXY_PRESETS[0].into(),
            whats_new: true,
            hardware_acceleration: true,
            graphics_adapter: GraphicsAdapter::default(),
            alcor: AlcorSettings::default(),
        }
    }
}

/// A missing limit is unchanged. An explicit JSON null clears that limit.
fn nullable_limit<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryOptionsPatch {
    #[serde(deserialize_with = "nullable_limit")]
    keep_days: Option<Option<u32>>,
    #[serde(deserialize_with = "nullable_limit")]
    keep_bytes: Option<Option<u64>>,
    detail: Option<HistoryDetail>,
    record: Option<RecordPatch>,
    processes: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct RecordPatch {
    cpu_extra: Option<bool>,
    sensors: Option<bool>,
    memory_detail: Option<bool>,
    counts: Option<bool>,
    disks: Option<bool>,
    nics: Option<bool>,
    gpus: Option<bool>,
    battery_detail: Option<bool>,
    process_disk: Option<bool>,
    process_network: Option<bool>,
    process_gpu: Option<bool>,
}
impl HistoryOptionsPatch {
    pub fn valid(&self) -> bool {
        self.processes.is_none_or(|p| matches!(p, 0 | 20 | 40))
    }
    pub fn apply(self, s: &mut Settings) {
        if let Some(n) = self.keep_days {
            s.history_keep_days = n;
        }
        if let Some(n) = self.keep_bytes {
            s.history_keep_bytes = n;
        }
        if let Some(detail) = self.detail {
            s.history_detail = detail;
        }
        if let Some(n) = self.processes {
            s.history_processes = n;
        }
        if let Some(p) = self.record {
            if let Some(on) = p.cpu_extra {
                s.history_record.cpu_extra = on;
            }
            if let Some(on) = p.sensors {
                s.history_record.sensors = on;
            }
            if let Some(on) = p.memory_detail {
                s.history_record.memory_detail = on;
            }
            if let Some(on) = p.counts {
                s.history_record.counts = on;
            }
            if let Some(on) = p.disks {
                s.history_record.disks = on;
            }
            if let Some(on) = p.nics {
                s.history_record.nics = on;
            }
            if let Some(on) = p.gpus {
                s.history_record.gpus = on;
            }
            if let Some(on) = p.battery_detail {
                s.history_record.battery_detail = on;
            }
            if let Some(on) = p.process_disk {
                s.history_record.process_disk = on;
            }
            if let Some(on) = p.process_network {
                s.history_record.process_network = on;
            }
            if let Some(on) = p.process_gpu {
                s.history_record.process_gpu = on;
            }
        }
    }
}

impl Settings {
    pub fn history_options(&self) -> HistoryOptions {
        HistoryOptions {
            limit: HistoryLimit {
                days: self.history_keep_days,
                bytes: self.history_keep_bytes,
            },
            detail: self.history_detail,
            recording: Recording {
                groups: self.history_record,
                processes: self.history_processes,
            },
        }
    }

    /// Brings settings saved by an older version up to date, in memory; they
    /// are written back with the next change. It runs with every load, so it
    /// only puts right what no version saves on purpose.
    fn migrate(&mut self) {
        if !matches!(self.history_processes, 0 | 20 | 40) {
            self.history_processes = 20;
        }
        if self.history_dir.as_ref().is_some_and(|p| !p.is_absolute()) {
            self.history_dir = None;
        }
        if self.hotkey.trim().is_empty() {
            self.hotkey = DEFAULT_HOTKEY.into();
        }
        // A hand edit to an interval on offer nowhere.
        for ms in [&mut self.minimized_interval, &mut self.tray_interval] {
            if !BACKGROUND_INTERVALS.contains(ms) {
                *ms = DEFAULT_BACKGROUND_INTERVAL;
            }
        }
        self.desktop_monitor.opacity = self.desktop_monitor.opacity.clamp(5, 100);
        self.taskbar_monitor.opacity = self.taskbar_monitor.opacity.clamp(0, 100);
        self.taskbar_monitor.rows = self.taskbar_monitor.rows.clamp(1, 2);
        self.taskbar_monitor.format = self.taskbar_monitor.format.sanitized();
        self.taskbar_monitor.names = taskbar_names(&self.taskbar_monitor.names);
        self.taskbar_monitor.swapped = taskbar_swapped(&self.taskbar_monitor.swapped);
        self.taskbar_monitor.font = font_family(&self.taskbar_monitor.font).unwrap_or_default();
        // A hand edit to a limit: values that cannot be used, holds on offer
        // nowhere.
        self.thresholds = std::mem::take(&mut self.thresholds).sanitized();
        // Auto-map & create Instant Replay Videos export dir and local portable Cache dir.
        let legacy_videos_cache = default_videos_dir().join("Cache");
        if !self.alcor.replay.temp_dir.trim().is_empty()
            && self
                .alcor
                .replay
                .temp_dir
                .trim()
                .eq_ignore_ascii_case(&legacy_videos_cache.to_string_lossy())
        {
            self.alcor.replay.temp_dir.clear();
        }
        // Clean up legacy empty/segment-only `<Videos>\Cache` folder if present.
        if legacy_videos_cache.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&legacy_videos_cache) {
                let mut can_remove = true;
                let mut segs = Vec::new();
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("alcorseg") {
                        segs.push(p);
                    } else {
                        can_remove = false;
                        break;
                    }
                }
                if can_remove {
                    for s in segs {
                        let _ = std::fs::remove_file(s);
                    }
                    let _ = std::fs::remove_dir(&legacy_videos_cache);
                }
            }
        }
        self.alcor.replay.export_dir =
            ensure_portable_replay_dir(&self.alcor.replay.export_dir, default_replay_export_dir());
        self.alcor.replay.temp_dir =
            ensure_portable_replay_dir(&self.alcor.replay.temp_dir, default_replay_cache_dir());
        self.alcor.screenshot.save_dir = ensure_portable_replay_dir(
            &self.alcor.screenshot.save_dir,
            default_screenshot_save_dir(),
        );
        // v1.0.4: default Recording & Replay target monitor is Primary ("primary" | "device:...").
        if self
            .alcor
            .replay
            .target_monitor
            .eq_ignore_ascii_case("foregroundWindow")
            || self.alcor.replay.target_monitor.trim().is_empty()
        {
            self.alcor.replay.target_monitor = "primary".into();
        }
        // v1.0.4: prevent Ctrl+F9 collision on upgrade by moving legacy default screenshot hotkey
        // (`Ctrl+F9`) to `Ctrl+F11` when the user has not customized either default.
        if is_pre_1_0_4_version(&self.seen_version)
            && self.alcor.screenshot.hotkey.eq_ignore_ascii_case("Ctrl+F9")
            && self
                .alcor
                .replay
                .record_hotkey_toggle
                .eq_ignore_ascii_case("Ctrl+F9")
        {
            self.alcor.screenshot.hotkey = "Ctrl+F11".into();
        }
        // Keep legacy `desktop_show_chart` and `desktop_chart_dock` aligned.
        if !self.alcor.desktop_show_chart && self.alcor.desktop_chart_dock == ChartDock::Right {
            self.alcor.desktop_chart_dock = ChartDock::Off;
        } else {
            self.alcor.desktop_show_chart = self.alcor.desktop_chart_dock.is_enabled();
        }
        // Seed multi-curve list from legacy single featured metric when empty; cap at 4.
        self.alcor
            .desktop_featured_charts
            .retain(|k| !k.trim().is_empty());
        if self.alcor.desktop_featured_charts.is_empty() {
            let seed = if self.alcor.gamebar_featured.trim().is_empty() {
                "cpu".to_string()
            } else {
                self.alcor.gamebar_featured.clone()
            };
            self.alcor.desktop_featured_charts.push(seed);
        }
        self.alcor.desktop_featured_charts.truncate(4);
        if let Some(first) = self.alcor.desktop_featured_charts.first() {
            self.alcor.gamebar_featured = first.clone();
        }
        self.alcor.desktop_left_ratio_pct = self.alcor.desktop_left_ratio_pct.clamp(30, 70);
        self.alcor.desktop_metrics_cols = self.alcor.desktop_metrics_cols.min(4);
        self.alcor.desktop_section_gap = self.alcor.desktop_section_gap.min(24);
        self.alcor.desktop_font_scale_pct = self.alcor.desktop_font_scale_pct.clamp(65, 180);
        let default_classic = desk_template_modules("classic");
        if self.alcor.desktop_modules.is_empty() {
            self.alcor.desktop_modules = default_classic.clone();
        }
        // Preserve v1.0.0 / v1.0.1 Desktop Monitor custom selections (extra categories
        // like disk/network/system, disabled chart, or custom featured chart) when
        // migrating to v1.0.2's modular canvas for the first time.
        if is_pre_1_0_2_version(&self.seen_version)
            && self.alcor.desktop_modules == default_classic
            && let Some(migrated) = synthesize_v101_desk_modules(self)
        {
            self.alcor.desktop_modules = migrated;
        }
        sanitize_desk_modules(&mut self.alcor.desktop_modules);
        // Normalize custom game whitelist/blacklist.
        self.alcor.game_rules.whitelist =
            alcor_core::game_detect::normalize_exe_list(&self.alcor.game_rules.whitelist);
        self.alcor.game_rules.blacklist =
            alcor_core::game_detect::normalize_exe_list(&self.alcor.game_rules.blacklist);
        // Rule 1: Keep Taskbar Monitor and Taskbar Media Player on opposite sides
        // whenever both sit on the same display; allow independent placement across displays.
        let tb_place = self.taskbar_monitor.place.unwrap_or(TaskbarPlace::Start);
        if same_taskbar_display(&self.taskbar_monitor.display, &self.alcor.media.display)
            && self.alcor.media.place == tb_place
        {
            self.alcor.media.place = opposite_taskbar_place(tb_place);
        }
        // Sanitize Desktop custom dimensions, theme, Replay/Toast bounds, Minimal Mode, Fault & Stutter Trace.
        self.alcor.desktop_custom_width = self
            .alcor
            .desktop_custom_width
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(120.0, 7680.0));
        self.alcor.desktop_custom_height = self
            .alcor
            .desktop_custom_height
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(60.0, 4320.0));
        if !matches!(
            self.alcor.desktop_bg_theme.as_str(),
            "system" | "dark" | "light"
        ) {
            self.alcor.desktop_bg_theme = "dark".into();
        }
        self.alcor.replay.fps = self.alcor.replay.fps.clamp(15, 240);
        self.alcor.replay.duration_secs = self.alcor.replay.duration_secs.clamp(15, 600);
        self.alcor.replay.system_audio_volume_pct =
            self.alcor.replay.system_audio_volume_pct.min(150);
        self.alcor.replay.mic_gain_pct = self.alcor.replay.mic_gain_pct.min(200);
        self.alcor.replay.mic_noise_gate_pct = self.alcor.replay.mic_noise_gate_pct.clamp(10, 80);
        self.alcor.replay.mic_ducking_target_pct =
            self.alcor.replay.mic_ducking_target_pct.clamp(10, 80);
        self.alcor.replay.disk_segment_secs = self.alcor.replay.disk_segment_secs.clamp(2, 60);
        self.alcor.replay.memory_budget_mb = self.alcor.replay.memory_budget_mb.clamp(128, 16384);
        if self.alcor.replay.bitrate_mbps != 0 {
            self.alcor.replay.bitrate_mbps = self.alcor.replay.bitrate_mbps.clamp(2, 200);
        }
        // v1.2.0 upgrade migration: automatically keep Game Features ON for existing users
        // who already configured or enabled any game-specific feature before v1.2.0.
        if is_pre_1_2_0_version(&self.seen_version) && !self.alcor.game_features_enabled {
            let has_fps_mod = |mods: &[DeskModule]| {
                mods.iter().any(|m| match &m.kind {
                    DeskModuleKind::Group { cat, .. } => cat.eq_ignore_ascii_case("fps"),
                    DeskModuleKind::Curve { metric } | DeskModuleKind::Kpi { metric } => {
                        metric.starts_with("fps") || metric == "frametime"
                    }
                })
            };
            let used_game_features =
                self.alcor.rtss.enabled
                    || self.alcor.desktop_auto_open_with_game
                    || self.alcor.desktop_auto_switch_preset
                    || self.alcor.replay.auto_with_game
                    || self.alcor.power.game_power_plan_enabled
                    || self.alcor.stutter_trace.enabled
                    || !self.alcor.game_rules.whitelist.is_empty()
                    || !self.alcor.game_rules.blacklist.is_empty()
                    || (self.desktop_monitor.enabled
                        && (has_fps_mod(&self.alcor.desktop_modules)
                            || has_fps_mod(&self.alcor.desktop_minimal_modules)
                            || self.alcor.desktop_minimal_strip_groups.iter().any(|g| {
                                g.cat.eq_ignore_ascii_case("fps") && !g.metrics.is_empty()
                            })));
            if used_game_features {
                self.alcor.game_features_enabled = true;
            }
        }
        self.alcor.desktop_toast_duration_ms =
            self.alcor.desktop_toast_duration_ms.clamp(500, 10000);
        self.alcor.lock_keys.duration_ms = self.alcor.lock_keys.duration_ms.clamp(500, 10000);
        self.alcor.replay.toast_duration_ms = self.alcor.replay.toast_duration_ms.clamp(500, 10000);
        self.alcor.screenshot.toast_duration_ms =
            self.alcor.screenshot.toast_duration_ms.clamp(500, 10000);
        self.alcor.hardware_alert.toast_duration_ms = self
            .alcor
            .hardware_alert
            .toast_duration_ms
            .clamp(500, 10000);
        self.alcor.hardware_alert.cpu_temp_c = self.alcor.hardware_alert.cpu_temp_c.clamp(50, 120);
        self.alcor.hardware_alert.gpu_temp_c = self.alcor.hardware_alert.gpu_temp_c.clamp(50, 120);
        self.alcor.hardware_alert.ram_pct = self.alcor.hardware_alert.ram_pct.clamp(50, 99);
        self.alcor.media.offsets = TaskbarOffsets {
            tray: self.alcor.media.offsets.tray.min(MAX_TASKBAR_OFFSET),
            start: self.alcor.media.offsets.start.min(MAX_TASKBAR_OFFSET),
        };
        self.alcor.power.drain_alert_duration_ms =
            self.alcor.power.drain_alert_duration_ms.clamp(500, 10000);
        self.alcor.desktop_minimal_font_scale_pct =
            self.alcor.desktop_minimal_font_scale_pct.clamp(65, 180);
        self.alcor.desktop_minimal_section_gap = self.alcor.desktop_minimal_section_gap.min(24);
        self.alcor.desktop_minimal_opacity = self.alcor.desktop_minimal_opacity.clamp(5, 100);
        if !matches!(
            self.alcor.desktop_minimal_bg_theme.as_str(),
            "system" | "dark" | "light"
        ) {
            self.alcor.desktop_minimal_bg_theme = "dark".into();
        }
        self.alcor.desktop_minimal_strip_font_scale_pct =
            self.alcor.desktop_minimal_strip_font_scale_pct.clamp(65, 180);
        self.alcor.desktop_minimal_strip_section_gap =
            self.alcor.desktop_minimal_strip_section_gap.min(24);
        self.alcor.desktop_minimal_strip_opacity =
            self.alcor.desktop_minimal_strip_opacity.clamp(5, 100);
        if !matches!(
            self.alcor.desktop_minimal_strip_bg_theme.as_str(),
            "system" | "dark" | "light"
        ) {
            self.alcor.desktop_minimal_strip_bg_theme = "dark".into();
        }
        if self.alcor.desktop_minimal_modules.is_empty() {
            self.alcor.desktop_minimal_modules = default_minimal_grid_modules();
        }
        sanitize_desk_modules(&mut self.alcor.desktop_minimal_modules);
        self.alcor
            .desktop_minimal_strip_groups
            .retain(|g| !g.cat.trim().is_empty());
        if self.alcor.desktop_minimal_strip_groups.is_empty() {
            self.alcor.desktop_minimal_strip_groups = default_minimal_strip_groups();
        }
        self.alcor.fault_trace.interval_secs = self.alcor.fault_trace.interval_secs.clamp(1, 5);
        self.alcor.fault_trace.max_size_mb = self.alcor.fault_trace.max_size_mb.clamp(32, 512);
        self.alcor.stutter_trace.threshold_ms =
            self.alcor.stutter_trace.threshold_ms.clamp(30, 500);
        if self.alcor.stutter_trace.deep_trace_minutes != 0 {
            self.alcor.stutter_trace.deep_trace_minutes =
                self.alcor.stutter_trace.deep_trace_minutes.clamp(10, 180);
        }
        // Guarantee at least one Standard preset and Grid + Strip Minimal presets,
        // then validate cross-mode auto-switch references against both lists.
        self.ensure_desktop_presets();
        self.ensure_minimal_desktop_presets();
        self.ensure_auto_switch_preset_refs();
    }

    /// Validates `desktop_game_preset_id` / `desktop_idle_preset_id` across both Standard and Minimal presets.
    pub fn ensure_auto_switch_preset_refs(&mut self) {
        let fallback = if self.alcor.desktop_auto_switch_preset {
            Some(self.alcor.current_desk_preset_ref())
        } else {
            None
        };
        if !self.alcor.desktop_game_preset_id.is_empty()
            && self
                .alcor
                .resolve_desk_preset_ref(&self.alcor.desktop_game_preset_id)
                .is_none()
        {
            self.alcor.desktop_game_preset_id = fallback.clone().unwrap_or_default();
        }
        if !self.alcor.desktop_idle_preset_id.is_empty()
            && self
                .alcor
                .resolve_desk_preset_ref(&self.alcor.desktop_idle_preset_id)
                .is_none()
        {
            self.alcor.desktop_idle_preset_id = fallback.unwrap_or_default();
        }
    }

    /// Ensures `alcor.desktop_presets` is non-empty, sanitized, and aligned with the active preset.
    pub fn ensure_desktop_presets(&mut self) {
        if self.alcor.desktop_presets.is_empty() {
            self.alcor
                .desktop_presets
                .push(self.capture_live_desk_preset(DEFAULT_DESK_PRESET_ID.into(), String::new()));
            self.alcor.desktop_active_preset_id = DEFAULT_DESK_PRESET_ID.into();
        } else {
            let mut seen = std::collections::HashSet::new();
            for (idx, preset) in self.alcor.desktop_presets.iter_mut().enumerate() {
                preset.sanitized();
                if !seen.insert(preset.id.clone()) {
                    let mut n = idx + 1;
                    while !seen.insert(format!("preset-{n}")) {
                        n += 1;
                    }
                    preset.id = format!("preset-{n}");
                }
            }
            // Upgrade bridge: if only the untouched default preset exists while live settings
            // hold customized v1.0.2 layout or appearance, capture live state into it.
            let default_preset = DeskPreset::default();
            if self.alcor.desktop_presets.len() == 1
                && self.alcor.desktop_presets[0] == default_preset
                && (self.alcor.desktop_modules != default_preset.modules
                    || self.alcor.desktop_font_scale_pct != default_preset.font_scale_pct
                    || self.alcor.desktop_section_gap != default_preset.section_gap
                    || self.desktop_monitor.opacity != default_preset.opacity
                    || self.alcor.desktop_transparent != default_preset.transparent
                    || self.alcor.desktop_text_shadow != default_preset.text_shadow
                    || self.alcor.desktop_bg_theme != default_preset.bg_theme)
            {
                self.alcor.desktop_presets[0] =
                    self.capture_live_desk_preset(DEFAULT_DESK_PRESET_ID.into(), String::new());
            }
        }
        if !self
            .alcor
            .desktop_presets
            .iter()
            .any(|p| p.id == self.alcor.desktop_active_preset_id)
        {
            self.alcor.desktop_active_preset_id = self.alcor.desktop_presets[0].id.clone();
        }
    }

    /// Captures the current live Desktop Monitor layout & appearance into a `DeskPreset`.
    pub fn capture_live_desk_preset(&self, id: String, name: String) -> DeskPreset {
        let mut p = DeskPreset {
            id,
            name,
            modules: self.alcor.desktop_modules.clone(),
            font_scale_pct: self.alcor.desktop_font_scale_pct,
            section_gap: self.alcor.desktop_section_gap,
            opacity: self.desktop_monitor.opacity,
            transparent: self.alcor.desktop_transparent,
            text_shadow: self.alcor.desktop_text_shadow,
            bg_theme: self.alcor.desktop_bg_theme.clone(),
        };
        p.sanitized();
        p
    }

    /// Syncs the currently active preset entry from live Desktop Monitor settings so
    /// switching away and back always preserves font scale, spacing, opacity, and layout edits.
    pub fn sync_active_desk_preset_from_live(&mut self) {
        self.ensure_desktop_presets();
        let active_id = self.alcor.desktop_active_preset_id.clone();
        let live_modules = self.alcor.desktop_modules.clone();
        let font_scale_pct = self.alcor.desktop_font_scale_pct;
        let section_gap = self.alcor.desktop_section_gap;
        let opacity = self.desktop_monitor.opacity;
        let transparent = self.alcor.desktop_transparent;
        let text_shadow = self.alcor.desktop_text_shadow;
        let bg_theme = self.alcor.desktop_bg_theme.clone();
        if let Some(p) = self
            .alcor
            .desktop_presets
            .iter_mut()
            .find(|p| p.id == active_id)
        {
            p.modules = live_modules;
            p.font_scale_pct = font_scale_pct;
            p.section_gap = section_gap;
            p.opacity = opacity;
            p.transparent = transparent;
            p.text_shadow = text_shadow;
            p.bg_theme = bg_theme;
            p.sanitized();
        }
    }

    /// Applies a saved Desktop Monitor preset by `id` onto the live Desktop Monitor settings.
    pub fn apply_desktop_preset(&mut self, id: &str) -> bool {
        let Some(preset) = self
            .alcor
            .desktop_presets
            .iter()
            .find(|p| p.id == id)
            .cloned()
        else {
            return false;
        };
        self.alcor.desktop_active_preset_id = preset.id;
        self.alcor.desktop_modules = preset.modules;
        self.alcor.desktop_font_scale_pct = preset.font_scale_pct;
        self.alcor.desktop_section_gap = preset.section_gap;
        self.desktop_monitor.opacity = preset.opacity;
        self.alcor.desktop_transparent = preset.transparent;
        self.alcor.desktop_text_shadow = preset.text_shadow;
        self.alcor.desktop_bg_theme = preset.bg_theme;
        true
    }

    /// Generates a fresh unique preset ID not currently in `desktop_presets`.
    fn next_desk_preset_id(&self) -> String {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        for suffix in 0u32..1000 {
            let candidate = if suffix == 0 {
                format!("preset-{now_ms}")
            } else {
                format!("preset-{now_ms}-{suffix}")
            };
            if !self.alcor.desktop_presets.iter().any(|p| p.id == candidate) {
                return candidate;
            }
        }
        format!("preset-{}", self.alcor.desktop_presets.len() + 1)
    }

    /// Checks whether a preset display name is already used by another preset (case-insensitive).
    pub fn desk_preset_name_exists(
        &self,
        name: &str,
        default_display_name: &str,
        exclude_id: Option<&str>,
    ) -> bool {
        let needle = name.trim();
        if needle.is_empty() {
            return false;
        }
        self.alcor.desktop_presets.iter().any(|p| {
            if exclude_id.is_some_and(|ex| p.id == ex) {
                return false;
            }
            let effective = if p.name.trim().is_empty() {
                default_display_name
            } else {
                p.name.trim()
            };
            effective.eq_ignore_ascii_case(needle)
        })
    }

    /// Saves `modules` (plus current live scale/spacing/appearance) as a brand-new named preset
    /// and activates it. Returns `Err("empty")` or `Err("duplicate")` on validation failure.
    pub fn save_as_new_desktop_preset(
        &mut self,
        name: &str,
        default_display_name: &str,
        mut modules: Vec<DeskModule>,
    ) -> Result<String, &'static str> {
        let trimmed: String = name.trim().chars().take(48).collect();
        if trimmed.is_empty() {
            return Err("empty");
        }
        if self.desk_preset_name_exists(&trimmed, default_display_name, None) {
            return Err("duplicate");
        }
        sanitize_desk_modules(&mut modules);
        self.alcor.desktop_modules = modules;
        let id = self.next_desk_preset_id();
        let preset = self.capture_live_desk_preset(id.clone(), trimmed);
        self.alcor.desktop_presets.push(preset);
        self.alcor.desktop_active_preset_id = id.clone();
        Ok(id)
    }

    /// Renames an existing Desktop Monitor preset with empty/duplicate validation.
    pub fn rename_desktop_preset(
        &mut self,
        id: &str,
        new_name: &str,
        default_display_name: &str,
    ) -> Result<(), &'static str> {
        let trimmed: String = new_name.trim().chars().take(48).collect();
        if trimmed.is_empty() {
            return Err("empty");
        }
        if self.desk_preset_name_exists(&trimmed, default_display_name, Some(id)) {
            return Err("duplicate");
        }
        let Some(p) = self.alcor.desktop_presets.iter_mut().find(|p| p.id == id) else {
            return Err("missing");
        };
        p.name = trimmed;
        Ok(())
    }

    /// Duplicates an existing preset with a unique name and activates the new copy.
    pub fn duplicate_desktop_preset(
        &mut self,
        id: &str,
        default_display_name: &str,
        copy_suffix: &str,
    ) -> Option<String> {
        let src = self
            .alcor
            .desktop_presets
            .iter()
            .find(|p| p.id == id)?
            .clone();
        let base_name = if src.name.trim().is_empty() {
            default_display_name.to_string()
        } else {
            src.name.clone()
        };
        let mut candidate = format!("{base_name} {copy_suffix}");
        let mut n = 2u32;
        while self.desk_preset_name_exists(&candidate, default_display_name, None) {
            candidate = format!("{base_name} {copy_suffix} {n}");
            n += 1;
        }
        let new_id = self.next_desk_preset_id();
        let mut copy = src;
        copy.id = new_id.clone();
        copy.name = candidate.chars().take(48).collect();
        self.alcor.desktop_presets.push(copy);
        self.apply_desktop_preset(&new_id);
        Some(new_id)
    }

    /// Deletes a preset by `id` (refuses when only 1 preset remains).
    pub fn delete_desktop_preset(&mut self, id: &str) -> bool {
        if self.alcor.desktop_presets.len() <= 1 {
            return false;
        }
        let Some(idx) = self.alcor.desktop_presets.iter().position(|p| p.id == id) else {
            return false;
        };
        self.alcor.desktop_presets.remove(idx);
        let std_ref = format!("std:{id}");
        if self.alcor.desktop_game_preset_id == id || self.alcor.desktop_game_preset_id == std_ref {
            self.alcor.desktop_game_preset_id.clear();
        }
        if self.alcor.desktop_idle_preset_id == id || self.alcor.desktop_idle_preset_id == std_ref {
            self.alcor.desktop_idle_preset_id.clear();
        }
        if self.alcor.desktop_active_preset_id == id {
            let next_id = self.alcor.desktop_presets[0].id.clone();
            self.apply_desktop_preset(&next_id);
        }
        self.ensure_auto_switch_preset_refs();
        true
    }

    /// Ensures `alcor.desktop_minimal_presets` is sanitized and provides at least one
    /// Grid preset and one Strip preset without discarding any existing user presets.
    pub fn ensure_minimal_desktop_presets(&mut self) {
        if self.alcor.desktop_minimal_presets.is_empty() {
            self.alcor.desktop_minimal_presets.push(
                self.capture_live_minimal_preset(DEFAULT_DESK_PRESET_ID.into(), String::new()),
            );
            self.alcor.desktop_minimal_active_preset_id = DEFAULT_DESK_PRESET_ID.into();
        } else {
            let mut seen = std::collections::HashSet::new();
            for (idx, preset) in self.alcor.desktop_minimal_presets.iter_mut().enumerate() {
                preset.sanitized();
                if !seen.insert(preset.id.clone()) {
                    let mut n = idx + 1;
                    while !seen.insert(format!("min-preset-{n}")) {
                        n += 1;
                    }
                    preset.id = format!("min-preset-{n}");
                }
            }
        }
        let has_grid = self
            .alcor
            .desktop_minimal_presets
            .iter()
            .any(|p| p.form == MinimalLayoutForm::Grid);
        if !has_grid {
            let id = if self
                .alcor
                .desktop_minimal_presets
                .iter()
                .any(|p| p.id == "default-grid")
            {
                format!(
                    "default-grid-{}",
                    self.alcor.desktop_minimal_presets.len() + 1
                )
            } else {
                "default-grid".to_owned()
            };
            let mut p = self.capture_live_minimal_preset(id, String::new());
            p.form = MinimalLayoutForm::Grid;
            self.alcor.desktop_minimal_presets.push(p);
        }
        let has_strip = self
            .alcor
            .desktop_minimal_presets
            .iter()
            .any(|p| p.form == MinimalLayoutForm::Strip);
        if !has_strip {
            let id = if self
                .alcor
                .desktop_minimal_presets
                .iter()
                .any(|p| p.id == "default-strip")
            {
                format!(
                    "default-strip-{}",
                    self.alcor.desktop_minimal_presets.len() + 1
                )
            } else {
                "default-strip".to_owned()
            };
            let mut p = self.capture_live_minimal_preset(id, String::new());
            p.form = MinimalLayoutForm::Strip;
            self.alcor.desktop_minimal_presets.push(p);
        }
        let grid_valid = self.alcor.desktop_minimal_presets.iter().any(|p| {
            p.id == self.alcor.desktop_minimal_grid_active_preset_id
                && p.form == MinimalLayoutForm::Grid
        });
        if !grid_valid {
            let legacy_grid = self
                .alcor
                .desktop_minimal_presets
                .iter()
                .find(|p| {
                    p.id == self.alcor.desktop_minimal_active_preset_id
                        && p.form == MinimalLayoutForm::Grid
                })
                .map(|p| p.id.clone());
            self.alcor.desktop_minimal_grid_active_preset_id = legacy_grid.unwrap_or_else(|| {
                self.alcor
                    .desktop_minimal_presets
                    .iter()
                    .find(|p| p.form == MinimalLayoutForm::Grid)
                    .map(|p| p.id.clone())
                    .unwrap_or_else(|| DEFAULT_DESK_PRESET_ID.into())
            });
        }
        let strip_valid = self.alcor.desktop_minimal_presets.iter().any(|p| {
            p.id == self.alcor.desktop_minimal_strip_active_preset_id
                && p.form == MinimalLayoutForm::Strip
        });
        if !strip_valid {
            let legacy_strip = self
                .alcor
                .desktop_minimal_presets
                .iter()
                .find(|p| {
                    p.id == self.alcor.desktop_minimal_active_preset_id
                        && p.form == MinimalLayoutForm::Strip
                })
                .map(|p| p.id.clone());
            self.alcor.desktop_minimal_strip_active_preset_id = legacy_strip.unwrap_or_else(|| {
                self.alcor
                    .desktop_minimal_presets
                    .iter()
                    .find(|p| p.form == MinimalLayoutForm::Strip)
                    .map(|p| p.id.clone())
                    .unwrap_or_else(|| "default-strip".into())
            });
        }
        self.alcor.desktop_minimal_active_preset_id = self
            .alcor
            .active_minimal_preset_id(self.alcor.desktop_minimal_form)
            .to_owned();
    }

    pub fn capture_live_minimal_preset_for_form(
        &self,
        form: MinimalLayoutForm,
        id: String,
        name: String,
    ) -> MinimalDeskPreset {
        let mut preset = MinimalDeskPreset {
            id,
            name,
            form,
            modules: self.alcor.desktop_minimal_modules.clone(),
            strip_groups: self.alcor.desktop_minimal_strip_groups.clone(),
            strip_separator: self.alcor.desktop_minimal_strip_separator,
            font_scale_pct: self.alcor.minimal_font_scale_pct(form),
            section_gap: self.alcor.minimal_section_gap(form),
            opacity: self.alcor.minimal_opacity(form),
            transparent: self.alcor.minimal_transparent(form),
            text_shadow: self.alcor.minimal_text_shadow(form),
            bg_theme: self.alcor.minimal_bg_theme(form).to_owned(),
        };
        preset.sanitized();
        preset
    }

    pub fn capture_live_minimal_preset(&self, id: String, name: String) -> MinimalDeskPreset {
        self.capture_live_minimal_preset_for_form(self.alcor.desktop_minimal_form, id, name)
    }

    pub fn sync_active_minimal_preset_from_live(&mut self) {
        self.ensure_minimal_desktop_presets();
        let target_form = self.alcor.desktop_minimal_form;
        let active_id = self.alcor.active_minimal_preset_id(target_form).to_owned();
        let snap =
            self.capture_live_minimal_preset_for_form(target_form, active_id.clone(), String::new());
        if let Some(p) = self
            .alcor
            .desktop_minimal_presets
            .iter_mut()
            .find(|p| p.id == active_id && p.form == target_form)
        {
            match target_form {
                MinimalLayoutForm::Grid => {
                    p.modules = snap.modules;
                }
                MinimalLayoutForm::Strip => {
                    p.strip_groups = snap.strip_groups;
                    p.strip_separator = snap.strip_separator;
                }
            }
            p.font_scale_pct = snap.font_scale_pct;
            p.section_gap = snap.section_gap;
            p.opacity = snap.opacity;
            p.transparent = snap.transparent;
            p.text_shadow = snap.text_shadow;
            p.bg_theme = snap.bg_theme;
            p.sanitized();
        }
    }

    pub fn apply_minimal_desktop_preset(&mut self, id: &str) -> bool {
        let Some(preset) = self
            .alcor
            .desktop_minimal_presets
            .iter()
            .find(|p| p.id == id)
            .cloned()
        else {
            return false;
        };
        let form = preset.form;
        self.alcor.desktop_minimal_form = form;
        self.alcor.set_active_minimal_preset_id(form, preset.id);
        match form {
            MinimalLayoutForm::Grid => {
                self.alcor.desktop_minimal_modules = preset.modules;
            }
            MinimalLayoutForm::Strip => {
                self.alcor.desktop_minimal_strip_groups = preset.strip_groups;
                self.alcor.desktop_minimal_strip_separator = preset.strip_separator;
            }
        }
        self.alcor.set_minimal_font_scale_pct(form, preset.font_scale_pct);
        self.alcor.set_minimal_section_gap(form, preset.section_gap);
        self.alcor.set_minimal_opacity(form, preset.opacity);
        self.alcor.set_minimal_transparent(form, preset.transparent);
        self.alcor.set_minimal_text_shadow(form, preset.text_shadow);
        self.alcor.set_minimal_bg_theme(form, preset.bg_theme);
        true
    }

    fn next_minimal_preset_id(&self) -> String {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        for suffix in 0u32..1000 {
            let candidate = if suffix == 0 {
                format!("min-preset-{now_ms}")
            } else {
                format!("min-preset-{now_ms}-{suffix}")
            };
            if !self
                .alcor
                .desktop_minimal_presets
                .iter()
                .any(|p| p.id == candidate)
            {
                return candidate;
            }
        }
        format!(
            "min-preset-{}",
            self.alcor.desktop_minimal_presets.len() + 1
        )
    }

    pub fn minimal_preset_name_exists(
        &self,
        name: &str,
        default_display_name: &str,
        form: MinimalLayoutForm,
        exclude_id: Option<&str>,
    ) -> bool {
        let needle = name.trim();
        if needle.is_empty() {
            return false;
        }
        self.alcor.desktop_minimal_presets.iter().any(|p| {
            if p.form != form || exclude_id.is_some_and(|ex| p.id == ex) {
                return false;
            }
            let effective = if p.name.trim().is_empty() {
                default_display_name
            } else {
                p.name.trim()
            };
            effective.eq_ignore_ascii_case(needle)
        })
    }

    pub fn save_as_new_minimal_preset(
        &mut self,
        name: &str,
        default_display_name: &str,
    ) -> Result<String, &'static str> {
        let trimmed: String = name.trim().chars().take(48).collect();
        if trimmed.is_empty() {
            return Err("empty");
        }
        if self.minimal_preset_name_exists(
            &trimmed,
            default_display_name,
            self.alcor.desktop_minimal_form,
            None,
        ) {
            return Err("duplicate");
        }
        let id = self.next_minimal_preset_id();
        let form = self.alcor.desktop_minimal_form;
        let preset = self.capture_live_minimal_preset_for_form(form, id.clone(), trimmed);
        self.alcor.desktop_minimal_presets.push(preset);
        self.alcor.set_active_minimal_preset_id(form, id.clone());
        Ok(id)
    }

    pub fn rename_minimal_preset(
        &mut self,
        id: &str,
        new_name: &str,
        default_display_name: &str,
    ) -> Result<(), &'static str> {
        let trimmed: String = new_name.trim().chars().take(48).collect();
        if trimmed.is_empty() {
            return Err("empty");
        }
        let Some(target_form) = self
            .alcor
            .desktop_minimal_presets
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.form)
        else {
            return Err("missing");
        };
        if self.minimal_preset_name_exists(&trimmed, default_display_name, target_form, Some(id)) {
            return Err("duplicate");
        }
        let Some(p) = self
            .alcor
            .desktop_minimal_presets
            .iter_mut()
            .find(|p| p.id == id)
        else {
            return Err("missing");
        };
        p.name = trimmed;
        Ok(())
    }

    pub fn duplicate_minimal_preset(
        &mut self,
        id: &str,
        default_display_name: &str,
        copy_suffix: &str,
    ) -> Option<String> {
        let src = self
            .alcor
            .desktop_minimal_presets
            .iter()
            .find(|p| p.id == id)?
            .clone();
        let base_name = if src.name.trim().is_empty() {
            default_display_name.to_string()
        } else {
            src.name.clone()
        };
        let mut candidate = format!("{base_name} {copy_suffix}");
        let mut n = 2u32;
        while self.minimal_preset_name_exists(&candidate, default_display_name, src.form, None) {
            candidate = format!("{base_name} {copy_suffix} {n}");
            n += 1;
        }
        let new_id = self.next_minimal_preset_id();
        let mut copy = src;
        copy.id = new_id.clone();
        copy.name = candidate.chars().take(48).collect();
        self.alcor.desktop_minimal_presets.push(copy);
        self.apply_minimal_desktop_preset(&new_id);
        Some(new_id)
    }

    pub fn delete_minimal_preset(&mut self, id: &str) -> bool {
        let Some(idx) = self
            .alcor
            .desktop_minimal_presets
            .iter()
            .position(|p| p.id == id)
        else {
            return false;
        };
        let target_form = self.alcor.desktop_minimal_presets[idx].form;
        // Keep at least one Grid preset and one Strip preset at all times.
        let same_form_count = self
            .alcor
            .desktop_minimal_presets
            .iter()
            .filter(|p| p.form == target_form)
            .count();
        if same_form_count <= 1 {
            return false;
        }
        self.alcor.desktop_minimal_presets.remove(idx);
        let min_ref = format!("min:{id}");
        if self.alcor.desktop_game_preset_id == id || self.alcor.desktop_game_preset_id == min_ref {
            self.alcor.desktop_game_preset_id.clear();
        }
        if self.alcor.desktop_idle_preset_id == id || self.alcor.desktop_idle_preset_id == min_ref {
            self.alcor.desktop_idle_preset_id.clear();
        }
        if self.alcor.active_minimal_preset_id(target_form) == id {
            let next_id = self
                .alcor
                .desktop_minimal_presets
                .iter()
                .find(|p| p.form == target_form)
                .unwrap_or(&self.alcor.desktop_minimal_presets[0])
                .id
                .clone();
            if self.alcor.desktop_minimal_form == target_form {
                self.apply_minimal_desktop_preset(&next_id);
            } else {
                self.alcor.set_active_minimal_preset_id(target_form, next_id);
            }
        }
        self.ensure_auto_switch_preset_refs();
        true
    }

    /// Serializes a single Desktop Monitor preset to pretty JSON for export.
    pub fn export_desktop_preset_json(
        &self,
        id: &str,
        default_display_name: &str,
    ) -> Option<String> {
        let mut preset = self
            .alcor
            .desktop_presets
            .iter()
            .find(|p| p.id == id)?
            .clone();
        if preset.name.trim().is_empty() {
            preset.name = default_display_name.to_string();
        }
        serde_json::to_string_pretty(&preset).ok()
    }

    /// Imports a single Desktop Monitor preset from JSON, deduplicating ID & name cleanly,
    /// and activates it.
    pub fn import_desktop_preset_json(
        &mut self,
        json: &str,
        default_display_name: &str,
        imported_fallback_name: &str,
    ) -> Result<String, String> {
        let mut preset: DeskPreset = serde_json::from_str(json).map_err(|e| e.to_string())?;
        preset.sanitized();
        let base_name = if preset.name.trim().is_empty() {
            imported_fallback_name.to_string()
        } else {
            preset.name.clone()
        };
        let mut candidate = base_name.clone();
        let mut n = 2u32;
        while self.desk_preset_name_exists(&candidate, default_display_name, None) {
            candidate = format!("{base_name} ({n})");
            n += 1;
        }
        let new_id = self.next_desk_preset_id();
        preset.id = new_id.clone();
        preset.name = candidate.chars().take(48).collect();
        self.alcor.desktop_presets.push(preset);
        self.apply_desktop_preset(&new_id);
        Ok(new_id)
    }

    /// Exports all Alcor settings (thresholds, rules, game lists, presets, hotkeys, etc.)
    /// together with interface preferences as a single validated JSON backup bundle.
    pub fn export_full_backup_json(
        &self,
        preferences: &std::collections::BTreeMap<String, serde_json::Value>,
        app_version: &str,
    ) -> Result<String, serde_json::Error> {
        let bundle = ConfigBackupBundle {
            format: CONFIG_BACKUP_FORMAT.to_owned(),
            version: CONFIG_BACKUP_VERSION,
            app_version: app_version.to_owned(),
            settings: self.clone(),
            preferences: preferences.clone(),
        };
        serde_json::to_string_pretty(&bundle)
    }

    /// Parses and validates a full configuration backup bundle, migrating settings,
    /// sanitizing thresholds/presets, validating preference keys, and resetting
    /// machine-specific paths that do not exist on this PC.
    ///
    /// Returns `(settings, preferences, fallback_path_count)`.
    pub fn parse_full_backup_json(
        raw: &str,
    ) -> Result<
        (
            Settings,
            std::collections::BTreeMap<String, serde_json::Value>,
            u32,
        ),
        &'static str,
    > {
        let bundle: ConfigBackupBundle = serde_json::from_str(raw).map_err(|_| "invalid")?;
        if bundle.format != CONFIG_BACKUP_FORMAT {
            return Err("invalid");
        }
        if bundle.version == 0 || bundle.version > CONFIG_BACKUP_VERSION {
            return Err("unsupported_version");
        }
        let mut settings = bundle.settings;

        // Cross-machine safety: detect and reset custom paths that do not exist on this PC
        // BEFORE `migrate()` fills default local paths (`Videos\Alcor`, `Pictures\Alcor`, etc.).
        let mut fallback_paths = 0u32;
        if !settings.alcor.replay.export_dir.trim().is_empty()
            && !std::path::Path::new(&settings.alcor.replay.export_dir).exists()
        {
            settings.alcor.replay.export_dir.clear();
            fallback_paths += 1;
        }
        if !settings.alcor.replay.temp_dir.trim().is_empty()
            && !std::path::Path::new(&settings.alcor.replay.temp_dir).exists()
        {
            settings.alcor.replay.temp_dir.clear();
            fallback_paths += 1;
        }
        if !settings.alcor.screenshot.save_dir.trim().is_empty()
            && !std::path::Path::new(&settings.alcor.screenshot.save_dir).exists()
        {
            settings.alcor.screenshot.save_dir.clear();
            fallback_paths += 1;
        }
        if !settings.alcor.rtss.exe_path.trim().is_empty()
            && !std::path::Path::new(&settings.alcor.rtss.exe_path).exists()
        {
            settings.alcor.rtss.exe_path.clear();
            fallback_paths += 1;
        }
        if let Some(ref dir) = settings.history_dir
            && !dir.as_os_str().is_empty()
            && !dir.exists()
        {
            settings.history_dir = None;
            fallback_paths += 1;
        }

        settings.migrate();
        settings.ensure_desktop_presets();
        settings.thresholds = settings.thresholds.sanitized();

        let prefs = bundle
            .preferences
            .into_iter()
            .filter(|(k, _)| crate::preferences::valid_key(k))
            .collect();
        Ok((settings, prefs, fallback_paths))
    }

    /// The sampler's cadences while minimized and while in the tray.
    pub fn background_intervals(&self) -> crate::sampler::Control {
        crate::sampler::Control::SetBackgroundIntervals {
            minimized: Duration::from_millis(self.minimized_interval),
            tray: Duration::from_millis(self.tray_interval),
        }
    }
}

pub const CONFIG_BACKUP_FORMAT: &str = "alcor-config-backup";
pub const CONFIG_BACKUP_VERSION: u32 = 1;

/// Full portable configuration archive (`settings.json` + UI `preferences.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigBackupBundle {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub app_version: String,
    pub settings: Settings,
    #[serde(default)]
    pub preferences: std::collections::BTreeMap<String, serde_json::Value>,
}

/// A hotkey that is not text (a hand edit) reads as the default instead of
/// sending every other setting back to its default too.
fn lenient_hotkey<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(hotkey) => hotkey,
        _ => DEFAULT_HOTKEY.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_save_does_not_enable_kernel_sensors_in_memory() {
        let directory = scratch();
        let initial = Settings {
            kernel_sensors: false,
            ..Settings::default()
        };
        let store = SettingsStore::holding(directory.clone(), initial);
        assert!(
            store
                .update(|settings| settings.kernel_sensors = true)
                .is_err()
        );
        assert!(!store.get().kernel_sensors);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn a_read_does_not_wait_for_a_save_in_progress() {
        use std::sync::{Arc, mpsc};
        let directory = scratch();
        let store = Arc::new(SettingsStore::load(directory.join("settings.json")));
        let (entered, has_entered) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        // Stands for the time the file takes to reach the disk.
        let saver = std::thread::spawn({
            let store = store.clone();
            move || {
                store.update(|settings| {
                    settings.onboarding = 7;
                    entered.send(()).unwrap();
                    gate.recv().unwrap();
                })
            }
        });
        has_entered.recv_timeout(Duration::from_secs(5)).unwrap();

        let (read, seen) = mpsc::channel();
        std::thread::spawn({
            let store = store.clone();
            move || read.send(store.get().onboarding).unwrap()
        });
        // What was saved last, at once: the change shows when it is on disk.
        assert_eq!(seen.recv_timeout(Duration::from_secs(5)), Ok(0));

        release.send(()).unwrap();
        assert_eq!(saver.join().unwrap().unwrap().onboarding, 7);
        assert_eq!(store.get().onboarding, 7);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn changes_made_at_once_all_last() {
        use std::sync::Arc;
        let directory = scratch();
        let path = directory.join("settings.json");
        let store = Arc::new(SettingsStore::load(path.clone()));
        let changes: Vec<_> = (0..8)
            .map(|n| {
                let store = store.clone();
                std::thread::spawn(move || {
                    if n % 2 == 0 {
                        store.update(|settings| settings.onboarding += 1).unwrap();
                    } else {
                        store.amend(|settings| settings.onboarding += 1);
                    }
                })
            })
            .collect();
        for change in changes {
            change.join().unwrap();
        }
        assert_eq!(store.get().onboarding, 8);
        // What was only changed in memory reaches the file with the next save.
        store.update(|settings| settings.whats_new = false).unwrap();
        assert_eq!(SettingsStore::load(path).get().onboarding, 8);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_cleared_hotkey_reads_as_turned_off() {
        let mut settings: Settings =
            serde_json::from_str(r#"{"hotkey": "", "hotkeyEnabled": true}"#).unwrap();
        settings.migrate();
        assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
        assert!(settings.hotkey_enabled);

        let mut settings: Settings =
            serde_json::from_str(r#"{"hotkey": "   ", "hotkeyEnabled": false}"#).unwrap();
        settings.migrate();
        assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
        assert!(!settings.hotkey_enabled);

        let mut settings: Settings =
            serde_json::from_str(r#"{"hotkey": "Ctrl+Alt+KeyK", "hotkeyEnabled": true}"#).unwrap();
        settings.migrate();
        assert_eq!(settings.hotkey, "Ctrl+Alt+KeyK");
        assert!(settings.hotkey_enabled);
    }

    #[test]
    fn tray_choices_round_trip_and_unknown_names_read_as_defaults() {
        // Settings saved before the tray choices existed.
        let settings: Settings = serde_json::from_str(r#"{"closeToTray": false}"#).unwrap();
        assert_eq!(settings.tray_icon, TrayIcon::Hidden);
        assert!(!settings.tray_card);
        assert_eq!(settings.tray_menu, TrayMenu::Panel);
        // Names from a newer version keep the other settings.
        let settings: Settings = serde_json::from_str(
            r#"{"trayIcon": "sparkline", "trayMenu": "wheel", "closeToTray": false}"#,
        )
        .unwrap();
        assert_eq!(settings.tray_icon, TrayIcon::Hidden);
        assert_eq!(settings.tray_menu, TrayMenu::Panel);
        assert!(!settings.close_to_tray);
        for icon in [
            TrayIcon::Logo,
            TrayIcon::Load,
            TrayIcon::Share,
            TrayIcon::Number,
            TrayIcon::Runner,
        ] {
            for menu in [TrayMenu::Panel, TrayMenu::Menu] {
                let saved = Settings {
                    tray_icon: icon,
                    tray_card: false,
                    tray_menu: menu,
                    ..Settings::default()
                };
                let read: Settings =
                    serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
                assert_eq!(
                    (read.tray_icon, read.tray_card, read.tray_menu),
                    (icon, false, menu)
                );
            }
        }
    }

    #[test]
    fn monitors_start_off_and_keep_what_they_know() {
        // Settings saved before the monitors existed.
        let old: Settings = serde_json::from_str(r#"{"closeToTray": false}"#).unwrap();
        assert_eq!(old.desktop_monitor, DesktopMonitor::default());
        assert_eq!(old.taskbar_monitor, TaskbarMonitor::default());
        assert!(!old.desktop_monitor.enabled && !old.taskbar_monitor.enabled);
        // Unknown and repeated metrics drop out; an unknown place reads as
        // the tray; the rest of the monitor stays.
        let newer: Settings = serde_json::from_str(
            r#"{"desktopMonitor": {"enabled": true, "metrics": ["fps", "network", "cpu", "network"], "position": [-1200, 40]},
                "taskbarMonitor": {"enabled": true, "metrics": [], "place": "middle"}}"#,
        )
        .unwrap();
        assert!(newer.desktop_monitor.enabled);
        assert_eq!(
            newer.desktop_monitor.metrics,
            [Metric::Network, Metric::Cpu].map(Reading::from)
        );
        assert_eq!(newer.desktop_monitor.position, Some([-1200, 40]));
        assert!(newer.desktop_monitor.topmost);
        assert!(newer.taskbar_monitor.enabled);
        assert!(newer.taskbar_monitor.metrics.is_empty());
        assert!(newer.desktop_monitor.order.is_empty() && newer.taskbar_monitor.order.is_empty());
        assert_eq!(newer.taskbar_monitor.place, None);
        // An arrangement keeps the metrics it knows, each once.
        let arranged: Settings = serde_json::from_str(
            r#"{"taskbarMonitor": {"order": ["disk", "fps", "cpuPower", "disk", 3, "cpu"]}}"#,
        )
        .unwrap();
        assert_eq!(
            arranged.taskbar_monitor.order,
            [Metric::Disk, Metric::CpuPower, Metric::Cpu]
        );
        let def_tb = TaskbarMonitor::default();
        assert_eq!(newer.taskbar_monitor.style, def_tb.style);
        // Settings without the later appearance fields show the defaults.
        assert_eq!(newer.taskbar_monitor.size, def_tb.size);
        assert_eq!(newer.taskbar_monitor.rows, def_tb.rows);
        assert_eq!(
            newer.taskbar_monitor.value_color_mode,
            def_tb.value_color_mode
        );
        assert_eq!(newer.taskbar_monitor.opacity, def_tb.opacity);
        assert_eq!(newer.taskbar_monitor.display, def_tb.display);
        let styled: Settings =
            serde_json::from_str(r#"{"taskbarMonitor": {"style": "figures"}}"#).unwrap();
        assert_eq!(styled.taskbar_monitor.style, TaskbarStyle::Figures);
        let sized: Settings = serde_json::from_str(
            r#"{"taskbarMonitor": {"size": "large", "rows": 1, "opacity": 70}}"#,
        )
        .unwrap();
        assert_eq!(sized.taskbar_monitor.size, TaskbarSize::Large);
        assert_eq!(sized.taskbar_monitor.rows, 1);
        assert_eq!(sized.taskbar_monitor.opacity, 70);
        let unnamed: Settings =
            serde_json::from_str(r#"{"taskbarMonitor": {"size": "huge"}}"#).unwrap();
        assert_eq!(unnamed.taskbar_monitor.size, TaskbarSize::Medium);
        let capsules: Settings =
            serde_json::from_str(r#"{"taskbarMonitor": {"style": "capsules"}}"#).unwrap();
        assert_eq!(capsules.taskbar_monitor.style, TaskbarStyle::Capsules);
        let unknown: Settings =
            serde_json::from_str(r#"{"taskbarMonitor": {"style": "neon"}}"#).unwrap();
        assert_eq!(unknown.taskbar_monitor.style, TaskbarStyle::Labels);
        // The desktop monitor's look: a panel of cards in a list unless
        // saved otherwise; names it does not know read as those.
        let def_dm = DesktopMonitor::default();
        assert_eq!(
            (
                newer.desktop_monitor.layout,
                newer.desktop_monitor.style,
                newer.desktop_monitor.grouping
            ),
            (def_dm.layout, def_dm.style, def_dm.grouping)
        );
        let look: Settings = serde_json::from_str(
            r#"{"desktopMonitor": {"layout": "strip", "style": "gauges", "grouping": "rules"}}"#,
        )
        .unwrap();
        assert_eq!(
            (
                look.desktop_monitor.layout,
                look.desktop_monitor.style,
                look.desktop_monitor.grouping
            ),
            (DeskLayout::Strip, DeskStyle::Gauges, DeskGrouping::Rules)
        );
        let strange: Settings = serde_json::from_str(
            r#"{"desktopMonitor": {"layout": "ring", "style": "3d", "grouping": "boxes"}}"#,
        )
        .unwrap();
        assert_eq!(
            (
                strange.desktop_monitor.layout,
                strange.desktop_monitor.style,
                strange.desktop_monitor.grouping
            ),
            (
                DeskLayout::default(),
                DeskStyle::default(),
                DeskGrouping::default()
            )
        );
        assert_eq!(
            serde_json::to_value(&look.desktop_monitor).unwrap()["grouping"],
            "rules"
        );
        // A monitor that does not read at all keeps the other settings.
        let mut edited: Settings = serde_json::from_str(
            r#"{"desktopMonitor": {"opacity": "half"}, "taskbarMonitor": 3, "closeToTray": false}"#,
        )
        .unwrap();
        edited.migrate();
        assert_eq!(edited.desktop_monitor, DesktopMonitor::default());
        assert_eq!(edited.taskbar_monitor, TaskbarMonitor::default());
        assert!(!edited.close_to_tray);
        // Continuous opacity clamps to valid ranges (desktop 5..=100, taskbar 0..=100), and rows clamp to 1..=2.
        let mut odd: Settings =
            serde_json::from_str(r#"{"desktopMonitor": {"opacity": 2, "locked": true}}"#).unwrap();
        odd.migrate();
        assert_eq!(odd.desktop_monitor.opacity, 5);
        assert!(odd.desktop_monitor.locked);
        let mut dim: Settings =
            serde_json::from_str(r#"{"taskbarMonitor": {"opacity": 140, "rows": 0}}"#).unwrap();
        dim.migrate();
        assert_eq!(dim.taskbar_monitor.opacity, 100);
        assert_eq!(dim.taskbar_monitor.rows, 1);
        for (input, expected) in [(0, 1), (1, 1), (2, 2), (3, 2), (255, 2)] {
            dim.taskbar_monitor.rows = input;
            dim.migrate();
            assert_eq!(dim.taskbar_monitor.rows, expected);
        }
        // Sparse saving keeps non-default taskbar appearance fields intact.
        let mut sparse = Settings::default();
        sparse.taskbar_monitor.size = TaskbarSize::Small;
        sparse.taskbar_monitor.rows = 1;
        sparse.taskbar_monitor.value_color_mode = ColorMode::Colored;
        sparse.taskbar_monitor.opacity = 60;
        sparse.taskbar_monitor.format.average = 3;
        sparse
            .taskbar_monitor
            .names
            .insert("cpuTemperature".into(), "CPU 温度".into());
        sparse.taskbar_monitor.swapped.insert("network".into());
        let written: serde_json::Value = serde_json::from_slice(&saved(&sparse).unwrap()).unwrap();
        assert_eq!(
            written["taskbarMonitor"]["format"],
            serde_json::json!({ "average": 3 })
        );
        assert_eq!(
            written["taskbarMonitor"]["names"],
            serde_json::json!({ "cpuTemperature": "CPU 温度" })
        );
        assert_eq!(
            written["taskbarMonitor"]["swapped"],
            serde_json::json!(["network"])
        );
        let usual =
            serde_json::from_slice::<serde_json::Value>(&saved(&Settings::default()).unwrap())
                .unwrap();
        assert!(usual.pointer("/taskbarMonitor/names").is_none());
        assert!(usual.pointer("/taskbarMonitor/swapped").is_none());
        let restored: Settings = serde_json::from_slice(&saved(&sparse).unwrap()).unwrap();
        assert_eq!(restored.taskbar_monitor, sparse.taskbar_monitor);
        // Everything round-trips.
        let saved = Settings {
            desktop_monitor: DesktopMonitor {
                enabled: true,
                metrics: Metric::ALL.map(Reading::from).to_vec(),
                order: vec![Metric::Disk, Metric::DiskTemperature, Metric::Cpu],
                layout: DeskLayout::Strip,
                style: DeskStyle::Curves,
                grouping: DeskGrouping::Stripes,
                topmost: false,
                locked: true,
                click_through: true,
                opacity: 70,
                position: Some([10, 20]),
                ..Default::default()
            },
            taskbar_monitor: TaskbarMonitor {
                enabled: true,
                metrics: vec![
                    Reading::from(Metric::GpuTemperature),
                    Reading::parse(
                        "diskTemperature@disk:nvme|Samsung SSD 990 PRO 2TB|2000398934016#1",
                    )
                    .unwrap(),
                ],
                order: vec![Metric::Network, Metric::Memory],
                place: Some(TaskbarPlace::Start),
                offsets: TaskbarOffsets {
                    tray: 24,
                    start: 112,
                },
                style: TaskbarStyle::Curves,
                size: TaskbarSize::Large,
                rows: 1,
                value_color_mode: ColorMode::Colored,
                opacity: 70,
                display: r"\\?\DISPLAY#ACM0001#5&1&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
                    .into(),
                format: ValueFormat {
                    brief: true,
                    megabytes: true,
                    decimals: Decimals::None,
                    bare: true,
                    average: 2,
                },
                names: std::collections::BTreeMap::from([("gpuTemperature".into(), "显卡".into())]),
                swapped: std::collections::BTreeSet::from(["disk".into()]),
                font: "Contoso Sans".into(),
                ..Default::default()
            },
            ..Settings::default()
        };
        let read: Settings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(read.desktop_monitor, saved.desktop_monitor);
        assert_eq!(read.taskbar_monitor, saved.taskbar_monitor);
    }

    #[test]
    fn readings_name_a_device_only_where_a_metric_reads_one() {
        let keyed = Reading::parse("network@nic:Intel(R) Wi-Fi 6E AX211|WLAN").unwrap();
        assert_eq!(keyed.metric, Metric::Network);
        assert_eq!(
            keyed.device.as_deref(),
            Some("nic:Intel(R) Wi-Fi 6E AX211|WLAN")
        );
        assert_eq!(keyed.text(), "network@nic:Intel(R) Wi-Fi 6E AX211|WLAN");
        // A key may hold the separator itself: only the first one counts.
        assert_eq!(
            Reading::parse("gpu@gpu:A@B").unwrap().device.as_deref(),
            Some("gpu:A@B")
        );
        // The CPU and the rest read no device; an empty one is none.
        assert_eq!(Reading::parse("cpu@x"), Some(Reading::from(Metric::Cpu)));
        assert_eq!(Reading::parse("disk@"), Some(Reading::from(Metric::Disk)));
        assert_eq!(Reading::parse("fps@x"), None);
        // Saved lists keep a device's readings apart from the default's.
        let saved: Settings = serde_json::from_str(
            r#"{"taskbarMonitor": {"metrics": ["disk", "disk@disk:sata|WD|4", "disk", "cpu@gpu:x", 7]}}"#,
        )
        .unwrap();
        assert_eq!(
            saved.taskbar_monitor.metrics,
            [
                Reading::from(Metric::Disk),
                Reading::parse("disk@disk:sata|WD|4").unwrap(),
                Reading::from(Metric::Cpu),
            ]
        );
    }

    #[test]
    fn a_hotkey_that_is_not_text_keeps_the_other_settings() {
        let settings: Settings =
            serde_json::from_str(r#"{"hotkey": 5, "closeToTray": false}"#).unwrap();
        assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
        assert!(!settings.close_to_tray);
    }

    #[test]
    fn background_intervals_default_to_5_s_and_drop_odd_values() {
        // Settings from before these existed.
        let mut old: Settings = serde_json::from_str(r#"{"closeToTray": true}"#).unwrap();
        old.migrate();
        assert_eq!((old.minimized_interval, old.tray_interval), (1000, 1000));
        let mut edited: Settings =
            serde_json::from_str(r#"{"minimizedInterval": 3000, "trayInterval": 30000}"#).unwrap();
        edited.migrate();
        assert_eq!(
            (edited.minimized_interval, edited.tray_interval),
            (5000, 30_000)
        );
    }

    #[test]
    fn what_changed_shows_by_default_and_old_settings_have_seen_no_version() {
        let old: Settings =
            serde_json::from_str(r#"{"closeToTray": true, "onboarding": 1}"#).unwrap();
        assert!(old.whats_new);
        assert_eq!(old.seen_version, "");
        let saved: Settings =
            serde_json::from_str(r#"{"whatsNew": false, "seenVersion": "0.2.0"}"#).unwrap();
        assert!(!saved.whats_new);
        assert_eq!(saved.seen_version, "0.2.0");
    }

    #[test]
    fn update_notifications_are_on_until_turned_off() {
        // Settings saved before the choice existed.
        let old: Settings = serde_json::from_str(r#"{"updateCheck": true}"#).unwrap();
        assert!(old.update_notify);
        let saved: Settings = serde_json::from_str(r#"{"updateNotify": false}"#).unwrap();
        assert!(!saved.update_notify);
    }

    #[test]
    fn hardware_acceleration_is_on_until_turned_off() {
        // Settings saved before the choice existed.
        let old: Settings = serde_json::from_str(r#"{"closeToTray": true}"#).unwrap();
        assert!(old.hardware_acceleration);
        assert_eq!(old.graphics_adapter, super::GraphicsAdapter::Auto);
        let saved = Settings {
            hardware_acceleration: false,
            ..Settings::default()
        };
        let read: Settings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert!(!read.hardware_acceleration);
    }

    #[test]
    fn graphics_adapter_omits_auto_default_and_round_trips_selected_card() {
        let dir = scratch();
        let path = dir.join("settings.json");
        let store = SettingsStore::load(path.clone());
        store.update(|s| s.close_to_tray = false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("graphicsAdapter"));

        let chosen = super::SelectedAdapter {
            vendor_id: 0x10DE,
            device_id: 0x28A0,
            sub_sys_id: Some(0x17431043),
            pci: Some((1, 0, 0)),
            name: "Contoso RTX 4060 Laptop GPU".into(),
        };
        store
            .update(|s| s.graphics_adapter = super::GraphicsAdapter::Adapter(chosen.clone()))
            .unwrap();
        let reloaded = SettingsStore::load(path.clone()).get();
        assert_eq!(
            reloaded.graphics_adapter,
            super::GraphicsAdapter::Adapter(chosen.clone())
        );

        // Hand-edited invalid values fall back to Auto without losing other settings.
        std::fs::write(&path, br#"{"closeToTray":false,"graphicsAdapter":123}"#).unwrap();
        let lenient = SettingsStore::load(path).get();
        assert!(!lenient.close_to_tray);
        assert_eq!(lenient.graphics_adapter, super::GraphicsAdapter::Auto);
        assert!(serde_json::from_str::<super::GraphicsAdapter>(r#"{}"#).is_err());

        let second = super::SelectedAdapter {
            pci: Some((65, 0, 0)),
            ..chosen.clone()
        };
        let igpu = super::SelectedAdapter {
            vendor_id: 0x1002,
            device_id: 0x15BF,
            sub_sys_id: Some(0x1F121043),
            pci: Some((101, 0, 0)),
            name: "Contoso Radeon 780M Graphics".into(),
        };
        assert_eq!(
            super::adapter_ordinals(&[chosen.clone(), igpu.clone()]),
            vec![None, None]
        );
        assert_eq!(
            super::adapter_ordinals(&[chosen.clone(), second.clone(), igpu]),
            vec![Some(1), Some(2), None]
        );
        assert_eq!(second.select(&[chosen, second.clone()]), Some(1));
    }

    #[test]
    fn history_settings_and_partial_edits_round_trip_through_old_files() {
        let dir = scratch();
        let path = dir.join("settings.json");
        std::fs::write(&path, br#"{"history":false,"closeToTray":false}"#).unwrap();
        let store = SettingsStore::load(path.clone());
        let old = store.get();
        assert!(!old.history && !old.close_to_tray);
        assert_eq!(old.history_keep_days, Some(30));
        assert_eq!(old.history_keep_bytes, Some(2_u64 << 30));
        assert_eq!(old.history_detail, HistoryDetail::Minute7);
        assert_eq!(old.history_processes, 20);
        assert_eq!(old.history_record, RecordGroups::default());
        assert!(old.history_dir.is_none());
        for json in [
            r#"{"keepDays":null,"detail":"full","record":{"sensors":false},"processes":40}"#,
            r#"{"keepBytes":null,"record":{"nics":false}}"#,
        ] {
            let patch: HistoryOptionsPatch = serde_json::from_str(json).unwrap();
            assert!(patch.valid());
            store
                .update(|s| {
                    patch.apply(s);
                    s.history_dir = Some(dir.clone());
                })
                .unwrap();
        }
        let again = SettingsStore::load(path).get();
        assert_eq!(again.history_detail, HistoryDetail::Full);
        assert_eq!(again.history_dir, Some(dir.clone()));
        assert_eq!(
            (
                again.history_keep_days,
                again.history_keep_bytes,
                again.history_processes
            ),
            (None, None, 40)
        );
        assert!(
            !again.history_record.sensors
                && !again.history_record.nics
                && again.history_record.disks
        );
        assert!(
            serde_json::from_str::<HistoryOptionsPatch>(r#"{"record":{"unknown":true}}"#).is_err()
        );
        assert!(
            !serde_json::from_str::<HistoryOptionsPatch>(r#"{"processes":21}"#)
                .unwrap()
                .valid()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn monitor_patches_merge_validate_and_apply() {
        let mut desktop = DesktopMonitorPatch {
            enabled: Some(true),
            opacity: Some(90),
            ..Default::default()
        };
        assert!(desktop.valid());
        desktop.merge(DesktopMonitorPatch {
            opacity: Some(80),
            metrics: Some(vec![Reading::from(Metric::Cpu), Reading::from(Metric::Cpu)]),
            ..Default::default()
        });
        assert_eq!(desktop.enabled, Some(true));
        assert_eq!(desktop.opacity, Some(80));
        let mut state = DesktopMonitor::default();
        desktop.apply(&mut state);
        assert!(state.enabled);
        assert_eq!(state.opacity, 80);
        assert_eq!(state.metrics.len(), 1);
        assert!(
            DesktopMonitorPatch {
                opacity: Some(79),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !DesktopMonitorPatch {
                opacity: Some(4),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !DesktopMonitorPatch {
                opacity: Some(101),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            TaskbarMonitorPatch {
                opacity: Some(63),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            TaskbarMonitorPatch {
                opacity: Some(0),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !TaskbarMonitorPatch {
                opacity: Some(101),
                ..Default::default()
            }
            .valid()
        );

        let mut taskbar = TaskbarMonitorPatch {
            enabled: Some(true),
            rows: Some(5),
            ..Default::default()
        };
        taskbar.merge(TaskbarMonitorPatch {
            value_color_mode: Some(ColorMode::Colored),
            ..Default::default()
        });
        let mut tb_state = TaskbarMonitor::default();
        taskbar.apply(&mut tb_state);
        assert!(
            tb_state.enabled
                && tb_state.value_color_mode == ColorMode::Colored
                && tb_state.rows == 2
        );
        // Names replace those saved, cut as kept.
        tb_state.names.insert("memory".into(), "RAM".into());
        TaskbarMonitorPatch {
            names: Some([("cpu".to_owned(), " 处理器 ".to_owned())].into()),
            ..Default::default()
        }
        .apply(&mut tb_state);
        assert_eq!(
            tb_state.names,
            [("cpu".to_owned(), "处理器".to_owned())].into()
        );
        // Swapped pairs replace those saved, single values left out.
        tb_state.swapped.insert("disk".into());
        TaskbarMonitorPatch {
            swapped: Some(["network".to_owned(), "memory".to_owned()].into()),
            ..Default::default()
        }
        .apply(&mut tb_state);
        assert_eq!(tb_state.swapped, ["network".to_owned()].into());
        // Changed one by one: a reading renamed, another given back its
        // usual name, a pair turned back and another the other way up.
        tb_state.names.insert("memory".into(), "RAM".into());
        let mut one_by_one = TaskbarMonitorPatch {
            rename: Some([("cpu".to_owned(), Some(" CPU ".to_owned()))].into()),
            swap: Some([("network".to_owned(), false)].into()),
            ..Default::default()
        };
        one_by_one.merge(TaskbarMonitorPatch {
            rename: Some([("memory".to_owned(), None)].into()),
            swap: Some([("disk".to_owned(), true), ("cpu".to_owned(), true)].into()),
            ..Default::default()
        });
        one_by_one.apply(&mut tb_state);
        assert_eq!(
            tb_state.names,
            [("cpu".to_owned(), "CPU".to_owned())].into()
        );
        assert_eq!(tb_state.swapped, ["disk".to_owned()].into());
        // A font by its trimmed name; an empty one is the default again.
        let font = |name: &str, state: &mut TaskbarMonitor| {
            TaskbarMonitorPatch {
                font: Some(name.to_owned()),
                ..Default::default()
            }
            .apply(state)
        };
        font(" Contoso Sans ", &mut tb_state);
        assert_eq!(tb_state.font, "Contoso Sans");
        font("", &mut tb_state);
        assert_eq!(tb_state.font, "");
    }

    #[test]
    fn threshold_patches_set_put_back_and_reset_limits() {
        let hot = Limit {
            high: Some(85.),
            critical: Some(95.),
            hold: 5,
            ..Default::default()
        };
        let mut patch = ThresholdsPatch {
            limits: [("cpuTemperature".to_owned(), Some(hot))].into(),
            ..Default::default()
        };
        assert!(patch.valid());
        patch.merge(ThresholdsPatch {
            limits: [
                ("memory".to_owned(), Some(Limit::default())),
                ("network".to_owned(), None),
            ]
            .into(),
            ..Default::default()
        });
        let mut thresholds = Thresholds::default();
        thresholds.0.insert(
            "network".into(),
            Limit {
                high: Some(5e6),
                ..Default::default()
            },
        );
        patch.apply(&mut thresholds);
        // The built-in limits are not kept as if set.
        assert_eq!(thresholds.0.keys().collect::<Vec<_>>(), ["cpuTemperature"]);
        assert_eq!(thresholds.limit(Metric::CpuTemperature), hot);

        let mut reset = ThresholdsPatch {
            limits: [("gpu".to_owned(), Some(hot))].into(),
            ..Default::default()
        };
        reset.merge(ThresholdsPatch {
            reset: true,
            ..Default::default()
        });
        reset.apply(&mut thresholds);
        assert!(thresholds.0.is_empty());

        for wrong in [
            ThresholdsPatch {
                limits: [("uptime".to_owned(), Some(hot))].into(),
                ..Default::default()
            },
            ThresholdsPatch {
                limits: [("cpu".to_owned(), Some(Limit { hold: 4, ..hot }))].into(),
                ..Default::default()
            },
            ThresholdsPatch {
                limits: [(
                    "cpu".to_owned(),
                    Some(Limit {
                        high: Some(f64::NAN),
                        ..hot
                    }),
                )]
                .into(),
                ..Default::default()
            },
        ] {
            assert!(!wrong.valid(), "{wrong:?}");
        }
    }

    #[test]
    fn settings_save_keeps_valid_limits_even_when_unsupported() {
        let dir = scratch();
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            r#"{"thresholds": {"cpu": {"high": 90, "hold": 6}, "gpu": {"high": "hot"}}}"#,
        )
        .unwrap();
        // One limit that does not read drops the group, as with the monitors.
        assert!(
            SettingsStore::load(path.clone())
                .get()
                .thresholds
                .0
                .is_empty()
        );
        std::fs::write(
            &path,
            r#"{"thresholds": {"cpu": {"high": 90, "hold": 6}, "uptime": {"high": 1}}}"#,
        )
        .unwrap();
        let store = SettingsStore::load(path.clone());
        store
            .update(|settings| settings.close_to_tray = false)
            .unwrap();
        let loaded = SettingsStore::load(path).get();
        assert_eq!(
            loaded.thresholds.limit(Metric::Cpu),
            Limit {
                high: Some(90.),
                critical: None,
                hold: 0,
                ..Default::default()
            }
        );
        assert!(!loaded.close_to_tray);
        assert_eq!(loaded.thresholds.limit(Metric::Uptime), Limit::default());
        assert_eq!(loaded.thresholds.0["uptime"].high, Some(1.));
        std::fs::remove_dir_all(dir).unwrap();
    }
    fn scratch() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let directory = std::env::temp_dir().join(format!(
            "alcor-settings-{}-{id}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        directory
    }

    #[test]
    fn saves_keep_only_what_differs_from_the_defaults() {
        let dir = scratch();
        let path = dir.join("settings.json");
        // A file an earlier version wrote in full, defaults and all.
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "language": "system", "theme": "dark", "onboarding": 1,
                "seenVersion": "0.5.0", "closeToTray": true, "minimizedInterval": 1000,
                "trayInterval": 30000, "hotkey": "Ctrl+Alt+Escape", "hotkeyEnabled": false,
                "rules": [], "history": false, "kernelSensors": true, "updateCheck": true,
                "updateChannel": "stable", "updateRoute": "auto",
                "updateProxy": crate::config::PROXY_PRESETS[0], "whatsNew": true,
            }))
            .unwrap(),
        )
        .unwrap();
        let store = SettingsStore::load(path.clone());
        store
            .update(|s| {
                s.seen_version = "0.6.0".into();
                s.history_keep_days = None;
                s.desktop_monitor.locked = false;
                s.taskbar_monitor.style = TaskbarStyle::Figures;
                s.history_record.sensors = false;
            })
            .unwrap();
        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            file,
            serde_json::json!({
                "theme": "dark", "onboarding": 1, "seenVersion": "0.6.0", "trayInterval": 30000,
                "historyKeepDays": null,
                "desktopMonitor": {"locked": false},
                "taskbarMonitor": {"style": "figures"},
                "historyRecord": {"sensors": false},
            })
        );
        // What was left out reads back as the defaults, inside groups too.
        let again = SettingsStore::load(path).get();
        assert_eq!(
            serde_json::to_value(&again).unwrap(),
            serde_json::to_value(store.get()).unwrap()
        );
        assert_eq!(again.history_keep_days, None);
        assert_eq!(again.history_keep_bytes, HistoryLimit::default().bytes);
        assert!(!again.desktop_monitor.locked && again.desktop_monitor.topmost);
        assert_eq!(
            again.taskbar_monitor.metrics,
            TaskbarMonitor::default().metrics
        );
        assert!(!again.history_record.sensors && again.history_record.disks);
        // Every group reads a missing field as its default.
        assert_eq!(
            serde_json::from_str::<DesktopMonitor>("{}").unwrap(),
            DesktopMonitor::default()
        );
        assert_eq!(
            serde_json::from_str::<TaskbarMonitor>("{}").unwrap(),
            TaskbarMonitor::default()
        );
        assert_eq!(
            serde_json::from_str::<RecordGroups>("{}").unwrap(),
            RecordGroups::default()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_settings_come_back_and_leave_no_temporary_file() {
        let directory = scratch();
        let path = directory.join("settings.json");
        let store = SettingsStore::load(path.clone());
        store.update(|s| s.onboarding = 1).unwrap();
        store
            .update(|s| s.language = Language::Locale(Locale::EnUs))
            .unwrap();
        let again = SettingsStore::load(path).get();
        assert_eq!(again.onboarding, 1);
        assert_eq!(again.language, Language::Locale(Locale::EnUs));
        let names: Vec<String> = std::fs::read_dir(&directory)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["settings.json"]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_damaged_file_reads_as_defaults_and_is_kept_aside() {
        let directory = scratch();
        let path = directory.join("settings.json");
        let cut_off = b"{\"onboarding\": 1, \"lang";
        for damaged in [&b""[..], &[0; 300][..], &cut_off[..]] {
            std::fs::write(&path, damaged).unwrap();
            let store = SettingsStore::load(path.clone());
            assert_eq!(store.get().onboarding, 0);
            assert!(!path.exists());
            assert_eq!(
                std::fs::read(directory.join("settings.json.bad")).unwrap(),
                damaged
            );
            // The next change starts a new file and leaves the damaged one be.
            store.update(|s| s.onboarding = 1).unwrap();
            assert_eq!(SettingsStore::load(path.clone()).get().onboarding, 1);
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn replay_enabled_defaults_off_and_persists_across_restarts() {
        let def = Settings::default();
        assert!(!def.alcor.replay.enabled);
        let dir = scratch();
        let path = dir.join("settings.json");
        let store = SettingsStore::load(path.clone());
        store
            .update(|s| {
                s.alcor.replay.enabled = true;
            })
            .unwrap();
        let reloaded = SettingsStore::load(path).get();
        assert!(reloaded.alcor.replay.enabled);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sanitize_folder_name_handles_reserved_invalid_and_empty() {
        assert_eq!(sanitize_folder_name("Cyberpunk 2077"), "Cyberpunk 2077");
        assert_eq!(sanitize_folder_name("  Game: One/Two*  "), "Game_ One_Two_");
        assert_eq!(sanitize_folder_name(""), "Desktop");
        assert_eq!(sanitize_folder_name("   ...  "), "Desktop");
        assert_eq!(sanitize_folder_name("CON"), "CON_");
        assert_eq!(sanitize_folder_name("nul"), "nul_");
        assert_eq!(sanitize_folder_name("COM1"), "COM1_");
        let long = "a".repeat(100);
        assert_eq!(sanitize_folder_name(&long).len(), 64);
    }

    #[test]
    fn resolve_app_archive_dir_respects_toggle() {
        let base = scratch();
        assert_eq!(resolve_app_archive_dir(&base, false, Some("Game")), base);
        assert_eq!(
            resolve_app_archive_dir(&base, true, Some("Game:2")),
            base.join("Game_2")
        );
        assert!(base.join("Game_2").is_dir());
        assert_eq!(
            resolve_app_archive_dir(&base, true, Some("")),
            base.join("Desktop")
        );
        assert!(base.join("Desktop").is_dir());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn v102_defaults_match_spec() {
        let def = AlcorSettings::default();
        assert_eq!(def.power.mode, PowerPolicyMode::Auto);
        assert_eq!(
            def.power.replay_battery_policy,
            ReplayBatteryPolicy::KeepAndRemind
        );
        assert!(def.power.dc_hardware_power_save);
        assert!(!def.power.dc_sleep_fps_monitor);
        assert!(def.power.dc_balanced_animations);

        assert!(!def.rtss.enabled);
        assert!(def.rtss.auto_manage);
        assert!(def.rtss.hide_tray_icon);
        assert!(def.rtss.exe_path.is_empty());

        assert!(!def.screenshot.enabled);
        assert_eq!(def.screenshot.hotkey, "Ctrl+F11");
        assert_eq!(def.screenshot.target_monitor, "cursor");
        assert_eq!(def.screenshot.cursor_mode, "hidden");
        assert_eq!(def.screenshot.hdr_mode, "toneMap");
        assert!(!def.screenshot.organize_by_app);
        assert!(!def.screenshot.copy_to_clipboard);
        assert_eq!(def.screenshot.toast_click_mode, ToastClickMode::Off);
        assert_eq!(def.screenshot.toast_position, PopupPosition::TopCenter);
        assert_eq!(def.screenshot.toast_duration_ms, 2000);
        assert!(Path::new(&def.screenshot.save_dir).ends_with("Alcor"));

        assert_eq!(def.replay.record_hotkey_toggle, "Ctrl+F9");
        assert_eq!(def.replay.record_hotkey_pause, "Ctrl+Shift+F9");
        assert_eq!(def.replay.hotkey_toggle, "Ctrl+Shift+F10");
        assert_eq!(def.replay.hotkey_save, "Ctrl+F10");
        assert_eq!(def.replay.target_monitor, "primary");
        assert!(def.replay.capture_system_audio);
        assert!(def.replay.capture_cursor);
        assert!(def.replay.record_countdown);
        assert!(def.replay.record_indicator);
        assert_eq!(
            def.replay.record_indicator_position,
            PopupPosition::TopRight
        );
        assert!(!def.replay.organize_by_app);
        assert_eq!(def.replay.toast_click_mode, ToastClickMode::Off);
        assert_eq!(def.replay.toast_position, PopupPosition::TopCenter);
        assert_eq!(def.replay.toast_duration_ms, 2000);
        assert!(Path::new(&def.replay.export_dir).ends_with("Alcor"));

        assert_eq!(def.lock_keys.position, PopupPosition::BottomCenter);
        assert_eq!(def.desktop_chart_dock, ChartDock::Right);
        assert_eq!(def.desktop_metrics_cols, 0);
        assert_eq!(def.desktop_section_gap, 4);
        assert_eq!(def.desktop_featured_charts, vec!["cpu".to_string()]);
        assert_eq!(def.desktop_toast_position, PopupPosition::TopCenter);
        assert_eq!(def.desktop_toast_duration_ms, 2000);
        assert!(!def.desktop_modules.is_empty());
    }

    #[test]
    fn desk_modular_grid_collision_and_slot_finder() {
        let mut mods = desk_template_modules("bento_pro");
        sanitize_desk_modules(&mut mods);
        for i in 0..mods.len() {
            for j in (i + 1)..mods.len() {
                assert!(!mods[i].overlaps(&mods[j]), "template modules overlap");
            }
        }
        // Move module m1 right onto m2 and verify collision resolver pushes m2 cleanly
        mods[0].x = 2;
        mods[0].y = 0;
        resolve_desk_collisions(&mut mods, Some("m1"));
        for i in 0..mods.len() {
            for j in (i + 1)..mods.len() {
                assert!(!mods[i].overlaps(&mods[j]), "resolved modules overlap");
            }
        }
        let (fx, fy) = find_free_desk_slot(&mods, 3, 2);
        let probe = DeskModule {
            id: "probe".into(),
            kind: DeskModuleKind::Curve {
                metric: "gpu".into(),
            },
            x: fx,
            y: fy,
            w: 3,
            h: 2,
        };
        assert!(mods.iter().all(|m| !m.overlaps(&probe)));

        // Group minimum size scales dynamically with item count & columns on the 12-col dense grid.
        assert_eq!(desk_group_min_size(4, 1), (3, 4));
        assert_eq!(desk_group_min_size(4, 2), (5, 3));
        assert_eq!(desk_group_min_size(4, 4), (9, 2));
        assert_eq!(desk_group_min_size(2, 1), (3, 3));
        assert_eq!(desk_group_min_size(2, 2), (5, 2));

        let mut cramped = vec![DeskModule {
            id: "c1".into(),
            kind: DeskModuleKind::Group {
                cat: "cpu".into(),
                cols: 1,
            },
            x: 0,
            y: 0,
            w: 3,
            h: 2,
        }];
        assert!(enforce_desk_group_min_sizes(&mut cramped, |cat| {
            if cat == "cpu" { 4 } else { 1 }
        }));
        assert_eq!((cramped[0].w, cramped[0].h), (3, 4));

        // Horizontal expansion beyond 12 columns up to DESK_GRID_MAX_COLS
        let mut wide = desk_template_modules("classic");
        wide.push(DeskModule {
            id: "m_wide".into(),
            kind: DeskModuleKind::Curve {
                metric: "gpu".into(),
            },
            x: 16,
            y: 0,
            w: 6,
            h: 5,
        });
        sanitize_desk_modules(&mut wide);
        assert_eq!(wide.last().unwrap().x, 16);
        assert_eq!(wide.last().unwrap().w, 6);
    }

    #[test]
    fn v101_desktop_monitor_custom_metrics_migrate_into_modules() {
        let mut s: Settings = serde_json::from_str(
            r#"{
                "seenVersion": "1.0.1",
                "desktopMonitor": {
                    "enabled": true,
                    "metrics": ["cpu", "gpu", "memory", "disk", "network"],
                    "order": ["cpu", "gpu", "memory", "disk", "network"]
                },
                "alcor": {
                    "desktopShowChart": false,
                    "gamebarShowFps": true
                }
            }"#,
        )
        .unwrap();
        s.migrate();
        let cats: Vec<&str> = s
            .alcor
            .desktop_modules
            .iter()
            .filter_map(|m| match &m.kind {
                DeskModuleKind::Group { cat, .. } => Some(cat.as_str()),
                _ => None,
            })
            .collect();
        assert!(cats.contains(&"disk"), "expected disk group: {cats:?}");
        assert!(
            cats.contains(&"network"),
            "expected network group: {cats:?}"
        );
        assert!(
            cats.contains(&"fps"),
            "expected fps group when chart off: {cats:?}"
        );
        assert!(
            !s.alcor
                .desktop_modules
                .iter()
                .any(|m| matches!(m.kind, DeskModuleKind::Curve { .. })),
            "chart was disabled in v1.0.1"
        );
    }

    #[test]
    fn desktop_presets_crud_and_v102_upgrade_preserve_layout() {
        let mut s: Settings = serde_json::from_str(
            r#"{
                "desktopMonitor": { "opacity": 60 },
                "alcor": {
                    "desktopFontScalePct": 115,
                    "desktopSectionGap": 8
                }
            }"#,
        )
        .unwrap();
        s.migrate();
        assert_eq!(s.alcor.desktop_presets.len(), 1);
        let default_id = s.alcor.desktop_active_preset_id.clone();
        assert_eq!(s.alcor.desktop_presets[0].id, default_id);
        assert_eq!(s.alcor.desktop_presets[0].font_scale_pct, 115);
        assert_eq!(s.alcor.desktop_presets[0].section_gap, 8);
        assert_eq!(s.alcor.desktop_presets[0].opacity, 60);

        // Save as new preset with different font scale / opacity.
        s.alcor.desktop_font_scale_pct = 90;
        s.desktop_monitor.opacity = 15;
        let mods = s.alcor.desktop_modules.clone();
        let game_id = s
            .save_as_new_desktop_preset("Gaming HUD", "Default Preset", mods.clone())
            .expect("save new preset");
        assert_eq!(s.alcor.desktop_presets.len(), 2);
        assert_eq!(s.alcor.desktop_active_preset_id, game_id);

        // Duplicate name rejected (case-insensitive) and empty name rejected.
        assert_eq!(
            s.save_as_new_desktop_preset("  gaming hud ", "Default Preset", mods.clone()),
            Err("duplicate")
        );
        assert_eq!(
            s.save_as_new_desktop_preset("   ", "Default Preset", mods),
            Err("empty")
        );

        // Rename & duplicate.
        s.rename_desktop_preset(&game_id, "FPS Compact", "Default Preset")
            .unwrap();
        assert_eq!(
            s.alcor
                .desktop_presets
                .iter()
                .find(|p| p.id == game_id)
                .unwrap()
                .name,
            "FPS Compact"
        );
        let dup_id = s
            .duplicate_desktop_preset(&game_id, "Default Preset", "Copy")
            .unwrap();
        assert_eq!(s.alcor.desktop_presets.len(), 3);

        // Switch back to default preset restores original settings.
        assert!(s.apply_desktop_preset(&default_id));
        assert_eq!(s.desktop_monitor.opacity, 60);
        assert_eq!(s.alcor.desktop_font_scale_pct, 115);

        // Delete works down to 1 preset, refuses deleting the last one.
        assert!(s.delete_desktop_preset(&dup_id));
        assert!(s.delete_desktop_preset(&game_id));
        assert_eq!(s.alcor.desktop_presets.len(), 1);
        assert!(!s.delete_desktop_preset(&default_id));

        // JSON export/import round-trip produces a unique copy if name collides.
        let exported = s
            .export_desktop_preset_json(&default_id, "Default Preset")
            .unwrap();
        let imported_id = s
            .import_desktop_preset_json(&exported, "Default Preset", "Imported")
            .unwrap();
        assert_eq!(s.alcor.desktop_presets.len(), 2);
        assert_ne!(imported_id, default_id);
        assert!(
            s.alcor
                .desktop_presets
                .iter()
                .find(|p| p.id == imported_id)
                .unwrap()
                .name
                .contains("(2)")
        );
    }

    #[test]
    fn full_config_backup_roundtrips_and_falls_back_missing_paths() {
        let mut s = Settings::default();
        s.alcor.power.game_power_plan_enabled = true;
        s.alcor.power.game_power_plan_guid = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".into();
        s.alcor.replay.export_dir = r"Z:\NonExistentDriveForBackupTest\Alcor".into();
        s.alcor.screenshot.save_dir = r"Z:\NonExistentDriveForBackupTest\Shots".into();
        s.rules.push(alcor_core::rules::ProcessRule {
            id: "r1".into(),
            name: "demo.exe".into(),
            enabled: true,
            priority: Some(alcor_core::actions::Priority::High),
            efficiency: None,
            io_priority: None,
            memory_priority: None,
            cores: None,
            affinity: Some(alcor_core::rules::CpuAffinityRule::NoLowPower),
            affinity_apply_running: false,
        });
        let mut prefs = std::collections::BTreeMap::new();
        prefs.insert("netUnit".into(), serde_json::json!("bits"));

        let json = s.export_full_backup_json(&prefs, "1.0.3").unwrap();
        let (parsed, parsed_prefs, fallbacks) = Settings::parse_full_backup_json(&json).unwrap();
        assert!(fallbacks >= 2);
        assert_eq!(
            parsed.alcor.replay.export_dir,
            default_replay_export_dir().to_string_lossy()
        );
        assert_eq!(
            parsed.alcor.screenshot.save_dir,
            default_screenshot_save_dir().to_string_lossy()
        );
        assert!(parsed.alcor.power.game_power_plan_enabled);
        assert_eq!(
            parsed.alcor.power.game_power_plan_guid,
            "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"
        );
        assert_eq!(
            parsed.rules[0].affinity,
            Some(alcor_core::rules::CpuAffinityRule::NoLowPower)
        );
        assert_eq!(
            parsed_prefs.get("netUnit"),
            Some(&serde_json::json!("bits"))
        );
        assert_eq!(
            Settings::parse_full_backup_json("{}").unwrap_err(),
            "invalid"
        );
    }

    #[test]
    fn taskbar_monitor_and_media_widget_stay_on_opposite_sides() {
        let def = Settings::default();
        assert_eq!(def.taskbar_monitor.place, None);
        assert_eq!(def.alcor.media.place, TaskbarPlace::Tray);
        assert_eq!(
            opposite_taskbar_place(TaskbarPlace::Start),
            TaskbarPlace::Tray
        );
        assert_eq!(
            opposite_taskbar_place(TaskbarPlace::Tray),
            TaskbarPlace::Start
        );

        // Legacy or hand-edited config placing both on Tray flips Media Player to Start on migrate.
        let mut both_tray = Settings::default();
        both_tray.taskbar_monitor.place = Some(TaskbarPlace::Tray);
        both_tray.alcor.media.place = TaskbarPlace::Tray;
        both_tray.migrate();
        assert_eq!(both_tray.taskbar_monitor.place, Some(TaskbarPlace::Tray));
        assert_eq!(both_tray.alcor.media.place, TaskbarPlace::Start);

        // Both on Start flips Media Player to Tray on migrate (same display).
        let mut both_start = Settings::default();
        both_start.taskbar_monitor.place = Some(TaskbarPlace::Start);
        both_start.alcor.media.place = TaskbarPlace::Start;
        both_start.migrate();
        assert_eq!(both_start.taskbar_monitor.place, Some(TaskbarPlace::Start));
        assert_eq!(both_start.alcor.media.place, TaskbarPlace::Tray);

        // Rule 1: Different displays allow independent Left/Right choice.
        let mut split = Settings::default();
        split.taskbar_monitor.display = r"\\.\DISPLAY1".into();
        split.taskbar_monitor.place = Some(TaskbarPlace::Tray);
        split.alcor.media.display = r"\\.\DISPLAY2".into();
        split.alcor.media.place = TaskbarPlace::Tray;
        split.migrate();
        assert_eq!(split.taskbar_monitor.place, Some(TaskbarPlace::Tray));
        assert_eq!(split.alcor.media.place, TaskbarPlace::Tray);
    }

    #[test]
    fn v120_game_features_default_off_and_migrate_on_for_existing_gamers() {
        // Fresh install keeps game_features_enabled OFF.
        let mut fresh = Settings::default();
        fresh.migrate();
        assert!(!fresh.alcor.game_features_enabled);
        assert_eq!(fresh.alcor.desktop_hotkey_mode, DesktopHotkeyMode::Toggle);

        // Pre-1.2.0 user with no game feature configured stays OFF.
        let mut quiet_old = Settings::default();
        quiet_old.seen_version = "1.1.3".into();
        quiet_old.migrate();
        assert!(!quiet_old.alcor.game_features_enabled);

        // Pre-1.2.0 user with RTSS / game power plan / game replay / game whitelist migrates ON.
        let mut gamer_rtss = Settings::default();
        gamer_rtss.seen_version = "1.1.3".into();
        gamer_rtss.alcor.rtss.enabled = true;
        gamer_rtss.migrate();
        assert!(gamer_rtss.alcor.game_features_enabled);

        let mut gamer_plan = Settings::default();
        gamer_plan.seen_version = "1.1.2".into();
        gamer_plan.alcor.power.game_power_plan_enabled = true;
        gamer_plan.migrate();
        assert!(gamer_plan.alcor.game_features_enabled);

        let mut gamer_wl = Settings::default();
        gamer_wl.seen_version = "1.0.9".into();
        gamer_wl.alcor.game_rules.whitelist = vec!["eldenring.exe".into()];
        gamer_wl.migrate();
        assert!(gamer_wl.alcor.game_features_enabled);

        // Replay audio clamps stay within valid v1.2.0 bounds.
        let mut audio = Settings::default();
        audio.alcor.replay.duration_secs = 9999;
        audio.alcor.replay.system_audio_volume_pct = 999;
        audio.alcor.replay.mic_gain_pct = 999;
        audio.alcor.replay.mic_noise_gate_pct = 2;
        audio.alcor.replay.mic_ducking_target_pct = 99;
        audio.migrate();
        assert_eq!(audio.alcor.replay.duration_secs, 600);
        assert_eq!(audio.alcor.replay.system_audio_volume_pct, 150);
        assert_eq!(audio.alcor.replay.mic_gain_pct, 200);
        assert_eq!(audio.alcor.replay.mic_noise_gate_pct, 10);
        assert_eq!(audio.alcor.replay.mic_ducking_target_pct, 80);
    }

    #[test]
    fn cross_mode_desktop_presets_ensure_all_three_styles_and_preserve_refs() {
        let mut s = Settings::default();
        s.migrate();
        // Standard + Minimal Grid + Minimal Strip are all available out of the box.
        assert!(!s.alcor.desktop_presets.is_empty());
        assert!(
            s.alcor
                .desktop_minimal_presets
                .iter()
                .any(|p| p.form == MinimalLayoutForm::Grid)
        );
        assert!(
            s.alcor
                .desktop_minimal_presets
                .iter()
                .any(|p| p.form == MinimalLayoutForm::Strip)
        );
        // Selecting a Minimal Strip preset while in Standard Mode must NOT be cleared by migrate().
        let strip_id = s
            .alcor
            .desktop_minimal_presets
            .iter()
            .find(|p| p.form == MinimalLayoutForm::Strip)
            .unwrap()
            .id
            .clone();
        s.alcor.desktop_minimal_mode = false;
        s.alcor.desktop_game_preset_id = AlcorSettings::encode_min_preset_ref(&strip_id);
        s.alcor.desktop_idle_preset_id = AlcorSettings::encode_std_preset_ref("default");
        s.migrate();
        assert_eq!(
            s.alcor.desktop_game_preset_id,
            AlcorSettings::encode_min_preset_ref(&strip_id)
        );
        assert!(matches!(
            s.alcor
                .resolve_desk_preset_ref(&s.alcor.desktop_game_preset_id),
            Some(ResolvedDeskPreset::Minimal(p)) if p.form == MinimalLayoutForm::Strip
        ));
        assert!(matches!(
            s.alcor
                .resolve_desk_preset_ref(&s.alcor.desktop_idle_preset_id),
            Some(ResolvedDeskPreset::Standard(p)) if p.id == "default"
        ));
    }

    #[test]
    fn minimal_grid_and_strip_presets_and_appearance_are_completely_decoupled() {
        let mut s = Settings::default();
        s.migrate();
        // Default has 1 Standard, 1 Grid, 1 Strip -> current_mode_preset_count is 1 in each mode.
        s.alcor.desktop_minimal_mode = false;
        assert_eq!(s.alcor.current_mode_preset_count(), 1);
        s.alcor.desktop_minimal_mode = true;
        s.alcor.desktop_minimal_form = MinimalLayoutForm::Grid;
        assert_eq!(s.alcor.current_mode_preset_count(), 1);
        s.alcor.desktop_minimal_form = MinimalLayoutForm::Strip;
        assert_eq!(s.alcor.current_mode_preset_count(), 1);

        // Customize Grid appearance & save a second Grid preset.
        s.alcor.desktop_minimal_form = MinimalLayoutForm::Grid;
        s.alcor.set_minimal_opacity(MinimalLayoutForm::Grid, 65);
        s.alcor
            .set_minimal_bg_theme(MinimalLayoutForm::Grid, "light".into());
        let grid2 = s
            .save_as_new_minimal_preset("Grid Alt", "Default")
            .expect("grid2");
        assert_eq!(s.alcor.current_mode_preset_count(), 2);

        // Switching to Strip preserves Strip's own default count (1) and independent appearance.
        s.alcor.desktop_minimal_form = MinimalLayoutForm::Strip;
        assert_eq!(s.alcor.current_mode_preset_count(), 1);
        assert_eq!(s.alcor.minimal_opacity(MinimalLayoutForm::Strip), 20);
        assert_eq!(s.alcor.minimal_bg_theme(MinimalLayoutForm::Strip), "dark");

        // Customize Strip & apply a Strip preset: must NOT overwrite Grid's active ID or appearance.
        s.alcor.set_minimal_opacity(MinimalLayoutForm::Strip, 90);
        let strip2 = s
            .save_as_new_minimal_preset("Strip Alt", "Default")
            .expect("strip2");
        assert!(s.apply_minimal_desktop_preset(&strip2));
        assert_eq!(
            s.alcor.active_minimal_preset_id(MinimalLayoutForm::Grid),
            grid2
        );
        assert_eq!(s.alcor.minimal_opacity(MinimalLayoutForm::Grid), 65);
        assert_eq!(s.alcor.minimal_bg_theme(MinimalLayoutForm::Grid), "light");
        assert_eq!(
            s.alcor.active_minimal_preset_id(MinimalLayoutForm::Strip),
            strip2
        );
        assert_eq!(s.alcor.minimal_opacity(MinimalLayoutForm::Strip), 90);
    }
}
