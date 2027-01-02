use alcor_core::qos::apply_background_eco_qos;
use parking_lot::RwLock;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

/// Only wake the media widget UI thread on high-frequency SMTC timeline ticks
/// while the above-taskbar flyout card (which renders the seekbar) is actually open.
static TIMELINE_NOTIFY: AtomicBool = AtomicBool::new(false);

pub fn set_timeline_notify(enabled: bool) {
    TIMELINE_NOTIFY.store(enabled, Ordering::Release);
}
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Storage::Streams::{Buffer, InputStreamOptions};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, IApplicationActivationManager,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SW_MINIMIZE, SW_RESTORE, SetForegroundWindow, ShowWindow, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR};

#[derive(Debug, Clone)]
pub struct DecodedBitmap {
    pub width: u32,
    pub height: u32,
    /// Premultiplied 32bpp BGRA pixels
    pub pixels: Vec<u8>,
    pub hash: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    None,
    Track,
    List,
}

#[derive(Debug, Clone)]
pub struct MediaState {
    pub has_session: bool,
    pub is_blocked: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub app_id: String,
    pub app_display_name: String,
    pub is_playing: bool,
    pub can_play_pause: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_seek: bool,
    pub can_repeat: bool,
    pub can_shuffle: bool,
    pub repeat_mode: RepeatMode,
    pub shuffle_enabled: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub last_timeline_update_ms: u64,
    pub artwork: Option<Arc<DecodedBitmap>>,
    pub track_revision: u64,
}

impl Default for MediaState {
    fn default() -> Self {
        Self {
            has_session: false,
            is_blocked: false,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            app_id: String::new(),
            app_display_name: String::new(),
            is_playing: false,
            can_play_pause: false,
            can_previous: false,
            can_next: false,
            can_seek: false,
            can_repeat: false,
            can_shuffle: false,
            repeat_mode: RepeatMode::None,
            shuffle_enabled: false,
            position_ms: 0,
            duration_ms: 0,
            last_timeline_update_ms: 0,
            artwork: None,
            track_revision: 0,
        }
    }
}

impl MediaState {
    pub fn is_active_unblocked(&self) -> bool {
        self.has_session && !self.is_blocked
    }

    pub fn current_position_ms(&self) -> u64 {
        if !self.is_playing || self.last_timeline_update_ms == 0 {
            return self.position_ms.min(self.duration_ms);
        }
        let now = now_unix_ms();
        let elapsed = now.saturating_sub(self.last_timeline_update_ms);
        (self.position_ms.saturating_add(elapsed)).min(self.duration_ms.max(self.position_ms))
    }
}

#[derive(Debug, Clone)]
pub enum MediaCommand {
    PlayPause,
    Previous,
    Next,
    ToggleRepeat,
    ToggleShuffle,
    SeekToMs(u64),
    SyncTimeline,
    ActivatePlayer,
    UpdateBlockedApps(Vec<String>),
    SetEnabled(bool),
}

pub struct SmtcController {
    state: Arc<RwLock<MediaState>>,
    cmd_tx: Sender<MediaCommand>,
}

impl SmtcController {
    pub fn start<F>(initial_enabled: bool, blocked_apps: Vec<String>, on_change: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let state = Arc::new(RwLock::new(MediaState::default()));
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let state_clone = state.clone();
        let on_change = Arc::new(on_change);

        std::thread::Builder::new()
            .name("alcor-smtc".to_string())
            .spawn(move || {
                apply_background_eco_qos();
                run_smtc_loop(
                    state_clone,
                    cmd_rx,
                    initial_enabled,
                    blocked_apps,
                    on_change,
                );
            })
            .expect("spawn alcor-smtc");

        Self { state, cmd_tx }
    }

    pub fn snapshot(&self) -> MediaState {
        self.state.read().clone()
    }

    pub fn send(&self, cmd: MediaCommand) {
        let _ = self.cmd_tx.send(cmd);
    }
}

enum InternalEvent {
    RefreshSession,
    RefreshMedia,
    RefreshPlayback,
    RefreshTimeline,
    Command(MediaCommand),
    Shutdown,
}

fn run_smtc_loop(
    state: Arc<RwLock<MediaState>>,
    cmd_rx: Receiver<MediaCommand>,
    initial_enabled: bool,
    initial_blocked: Vec<String>,
    on_change: Arc<dyn Fn() + Send + Sync>,
) {
    let (ev_tx, ev_rx) = mpsc::channel::<InternalEvent>();
    let cmd_forward_tx = ev_tx.clone();
    std::thread::Builder::new()
        .name("alcor-smtc-cmd".to_string())
        .spawn(move || {
            apply_background_eco_qos();
            while let Ok(cmd) = cmd_rx.recv() {
                if cmd_forward_tx.send(InternalEvent::Command(cmd)).is_err() {
                    break;
                }
            }
            let _ = cmd_forward_tx.send(InternalEvent::Shutdown);
        })
        .ok();

    let mut blocked_apps = initial_blocked;
    let mut enabled = initial_enabled;

    // When Taskbar Media Player starts disabled, park completely before touching
    // WinRT/COM/WIC so zero SMTC RPCs or album-art decodes run until enabled.
    while !enabled {
        match ev_rx.recv() {
            Err(_) | Ok(InternalEvent::Shutdown) => return,
            Ok(InternalEvent::Command(MediaCommand::SetEnabled(true))) => {
                enabled = true;
            }
            Ok(InternalEvent::Command(MediaCommand::UpdateBlockedApps(list))) => {
                blocked_apps = list;
            }
            _ => {}
        }
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    // At early Windows logon (especially with Priority-1 autostart), WinRT media services
    // may not be online yet. Retry with gentle backoff instead of abandoning SMTC permanently.
    let manager = {
        let mut attempt = 0u32;
        loop {
            match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .and_then(|op| op.join())
            {
                Ok(m) => break m,
                Err(e) => {
                    attempt += 1;
                    if attempt == 1 || attempt % 5 == 0 {
                        log::warn!("SMTC RequestAsync attempt {attempt} failed: {e:?}");
                    }
                    if attempt >= 60 {
                        unsafe {
                            RoUninitialize();
                            CoUninitialize();
                        }
                        return;
                    }
                    let delay_ms = match attempt {
                        1..=3 => 500,
                        4..=8 => 1000,
                        9..=15 => 2000,
                        _ => 4000,
                    };
                    match ev_rx.recv_timeout(std::time::Duration::from_millis(delay_ms)) {
                        Err(mpsc::RecvTimeoutError::Disconnected) | Ok(InternalEvent::Shutdown) => {
                            unsafe {
                                RoUninitialize();
                                CoUninitialize();
                            }
                            return;
                        }
                        Ok(InternalEvent::Command(MediaCommand::UpdateBlockedApps(list))) => {
                            // Keep latest blocked list even while waiting for WinRT SMTC service.
                            blocked_apps = list;
                        }
                        _ => {}
                    }
                }
            }
        }
    };

    let mut cur_token: Option<i64> = {
        let tx_cur = ev_tx.clone();
        manager
            .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                let _ = tx_cur.send(InternalEvent::RefreshSession);
                Ok(())
            }))
            .ok()
    };

    let mut active_session: Option<GlobalSystemMediaTransportControlsSession> = None;
    let mut session_tokens: (Option<i64>, Option<i64>, Option<i64>) = (None, None, None);
    let mut track_rev: u64 = 0;
    let mut last_track_key = String::new();
    let mut last_art_hash: u64 = 0;
    let mut cached_art: Option<Arc<DecodedBitmap>> = None;
    let wic_factory: Option<IWICImagingFactory> =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() };

    let _ = ev_tx.send(InternalEvent::RefreshSession);

    let detach_session =
        |sess: &Option<GlobalSystemMediaTransportControlsSession>,
         tokens: &mut (Option<i64>, Option<i64>, Option<i64>)| {
            if let Some(ref s) = *sess {
                if let Some(t) = tokens.0.take() {
                    let _ = s.RemoveMediaPropertiesChanged(t);
                }
                if let Some(t) = tokens.1.take() {
                    let _ = s.RemovePlaybackInfoChanged(t);
                }
                if let Some(t) = tokens.2.take() {
                    let _ = s.RemoveTimelinePropertiesChanged(t);
                }
            } else {
                *tokens = (None, None, None);
            }
        };

    while let Ok(first_ev) = ev_rx.recv() {
        // Coalesce burst refresh events from WinRT so a rapid track switch triggers one IPC roundtrip
        let mut need_session = false;
        let mut need_media = false;
        let mut need_playback = false;
        let mut need_timeline = false;
        let mut shutdown = false;
        let mut commands = Vec::new();

        let mut push_ev = |ev: InternalEvent| match ev {
            InternalEvent::RefreshSession => need_session = true,
            InternalEvent::RefreshMedia => need_media = true,
            InternalEvent::RefreshPlayback => need_playback = true,
            InternalEvent::RefreshTimeline => need_timeline = true,
            InternalEvent::Command(c) => commands.push(c),
            InternalEvent::Shutdown => shutdown = true,
        };
        push_ev(first_ev);
        while let Ok(next_ev) = ev_rx.try_recv() {
            push_ev(next_ev);
        }
        if shutdown {
            break;
        }

        if enabled && need_session {
            detach_session(&active_session, &mut session_tokens);
            active_session = manager.GetCurrentSession().ok();
            if let Some(ref session) = active_session {
                let tx1 = ev_tx.clone();
                session_tokens.0 = session
                    .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                        let _ = tx1.send(InternalEvent::RefreshMedia);
                        Ok(())
                    }))
                    .ok();
                let tx2 = ev_tx.clone();
                session_tokens.1 = session
                    .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                        let _ = tx2.send(InternalEvent::RefreshPlayback);
                        Ok(())
                    }))
                    .ok();
                let tx3 = ev_tx.clone();
                session_tokens.2 = session
                    .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                        // Drop timeline ticks inside the WinRT callback while the taskbar media
                        // flyout is closed so `alcor-smtc` stays completely asleep during playback.
                        if TIMELINE_NOTIFY.load(Ordering::Relaxed) {
                            let _ = tx3.send(InternalEvent::RefreshTimeline);
                        }
                        Ok(())
                    }))
                    .ok();
            }
            update_state(
                &active_session,
                &blocked_apps,
                &state,
                &mut track_rev,
                &mut last_track_key,
                &mut last_art_hash,
                &mut cached_art,
                wic_factory.as_ref(),
            );
            on_change();
        } else if enabled && need_media {
            update_state(
                &active_session,
                &blocked_apps,
                &state,
                &mut track_rev,
                &mut last_track_key,
                &mut last_art_hash,
                &mut cached_art,
                wic_factory.as_ref(),
            );
            on_change();
        } else if enabled && need_playback {
            if update_playback_and_timeline(&active_session, &state) {
                on_change();
            }
        } else if enabled && need_timeline {
            // Skip WinRT GetTimelineProperties() COM calls completely while the above-taskbar
            // flyout is closed (saves 60-600 RPC wakeups/min during music/video playback);
            // opening the flyout sends `MediaCommand::SyncTimeline` for instant live sync.
            if TIMELINE_NOTIFY.load(Ordering::Acquire)
                && update_timeline_only(&active_session, &state)
            {
                on_change();
            }
        }

        for cmd in commands {
            match cmd {
                MediaCommand::SetEnabled(next_enabled) => {
                    if next_enabled == enabled {
                        continue;
                    }
                    enabled = next_enabled;
                    if !enabled {
                        detach_session(&active_session, &mut session_tokens);
                        if let Some(tok) = cur_token.take() {
                            let _ = manager.RemoveCurrentSessionChanged(tok);
                        }
                        active_session = None;
                        cached_art = None;
                        last_art_hash = 0;
                        last_track_key.clear();
                        *state.write() = MediaState::default();
                    } else {
                        if cur_token.is_none() {
                            let tx_cur = ev_tx.clone();
                            cur_token = manager
                                .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                                    let _ = tx_cur.send(InternalEvent::RefreshSession);
                                    Ok(())
                                }))
                                .ok();
                        }
                        let _ = ev_tx.send(InternalEvent::RefreshSession);
                    }
                }
                MediaCommand::UpdateBlockedApps(list) => {
                    blocked_apps = list;
                    if enabled {
                        update_state(
                            &active_session,
                            &blocked_apps,
                            &state,
                            &mut track_rev,
                            &mut last_track_key,
                            &mut last_art_hash,
                            &mut cached_art,
                            wic_factory.as_ref(),
                        );
                        on_change();
                    }
                }
                MediaCommand::PlayPause => {
                    if let Some(ref s) = active_session {
                        let _ = s.TryTogglePlayPauseAsync();
                    }
                }
                MediaCommand::Previous => {
                    if let Some(ref s) = active_session {
                        let _ = s.TrySkipPreviousAsync();
                    }
                }
                MediaCommand::Next => {
                    if let Some(ref s) = active_session {
                        let _ = s.TrySkipNextAsync();
                    }
                }
                MediaCommand::ToggleRepeat => {
                    if let Some(ref s) = active_session {
                        let cur = state.read().repeat_mode;
                        let next = match cur {
                            RepeatMode::None => MediaPlaybackAutoRepeatMode::List,
                            RepeatMode::List => MediaPlaybackAutoRepeatMode::Track,
                            RepeatMode::Track => MediaPlaybackAutoRepeatMode::None,
                        };
                        let _ = s.TryChangeAutoRepeatModeAsync(next);
                    }
                }
                MediaCommand::ToggleShuffle => {
                    if let Some(ref s) = active_session {
                        let cur = state.read().shuffle_enabled;
                        let _ = s.TryChangeShuffleActiveAsync(!cur);
                    }
                }
                MediaCommand::SeekToMs(ms) => {
                    if let Some(ref s) = active_session {
                        let start_ticks = s
                            .GetTimelineProperties()
                            .ok()
                            .and_then(|tl| tl.StartTime().ok())
                            .map(|t| t.duration)
                            .unwrap_or(0);
                        // Windows TimeSpan duration in 100ns units, anchored to StartTime
                        let ticks = start_ticks.saturating_add((ms as i64).saturating_mul(10_000));
                        let ok = s
                            .TryChangePlaybackPositionAsync(ticks)
                            .and_then(|op| op.join())
                            .unwrap_or(false);
                        if ok {
                            let mut w = state.write();
                            w.position_ms = ms.min(w.duration_ms);
                            w.last_timeline_update_ms = now_unix_ms();
                        } else if let Ok(tl) = s.GetTimelineProperties() {
                            // Player rejected seek: immediately restore true timeline position
                            let start = tl.StartTime().map(|t| t.duration).unwrap_or(0);
                            let pos = tl
                                .Position()
                                .map(|t| (t.duration.saturating_sub(start) / 10_000).max(0) as u64)
                                .unwrap_or(0);
                            let mut w = state.write();
                            w.position_ms = pos;
                            w.last_timeline_update_ms = now_unix_ms();
                        }
                        on_change();
                    }
                }
                MediaCommand::SyncTimeline => {
                    if update_timeline_only(&active_session, &state) {
                        on_change();
                    }
                }
                MediaCommand::ActivatePlayer => {
                    let app_id = state.read().app_id.clone();
                    if !app_id.is_empty() {
                        activate_player_app(&app_id);
                    }
                }
            }
        }
    }

    detach_session(&active_session, &mut session_tokens);
    if let Some(tok) = cur_token.take() {
        let _ = manager.RemoveCurrentSessionChanged(tok);
    }
    // Release all WinRT/COM objects strictly BEFORE RoUninitialize/CoUninitialize.
    drop(active_session);
    drop(manager);
    drop(wic_factory);
    unsafe {
        RoUninitialize();
        CoUninitialize();
    }
}

fn update_timeline_only(
    session: &Option<GlobalSystemMediaTransportControlsSession>,
    state: &Arc<RwLock<MediaState>>,
) -> bool {
    let Some(s) = session else {
        return false;
    };
    if state.read().is_blocked {
        return false;
    }
    let Ok(tl) = s.GetTimelineProperties() else {
        return false;
    };
    let start = tl.StartTime().map(|t| t.duration).unwrap_or(0);
    let pos = tl
        .Position()
        .map(|t| (t.duration.saturating_sub(start) / 10_000).max(0) as u64)
        .unwrap_or(0);
    let end = tl
        .EndTime()
        .map(|t| (t.duration.saturating_sub(start) / 10_000).max(0) as u64)
        .unwrap_or(0);
    let mut w = state.write();
    if !w.has_session || w.is_blocked {
        return false;
    }
    w.position_ms = pos;
    w.duration_ms = end;
    w.last_timeline_update_ms = now_unix_ms();
    true
}

fn update_playback_and_timeline(
    session: &Option<GlobalSystemMediaTransportControlsSession>,
    state: &Arc<RwLock<MediaState>>,
) -> bool {
    let Some(s) = session else {
        return false;
    };
    if state.read().is_blocked {
        return false;
    }
    let playback = s.GetPlaybackInfo().ok();
    let (is_playing, can_pp, can_prev, can_next, can_seek, can_rep, can_shuf, repeat_mode, shuffle) =
        if let Some(ref pb) = playback {
            let status = pb.PlaybackStatus().ok();
            let playing =
                status == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
            let ctrls = pb.Controls().ok();
            let (pp, prev, next, seek, rep, shuf) = if let Some(c) = ctrls {
                (
                    c.IsPlayEnabled().unwrap_or(false) || c.IsPauseEnabled().unwrap_or(false),
                    c.IsPreviousEnabled().unwrap_or(false),
                    c.IsNextEnabled().unwrap_or(false),
                    c.IsPlaybackPositionEnabled().unwrap_or(false),
                    c.IsRepeatEnabled().unwrap_or(false),
                    c.IsShuffleEnabled().unwrap_or(false),
                )
            } else {
                (true, false, false, false, false, false)
            };
            let rmode = match pb.AutoRepeatMode().ok().and_then(|r| r.Value().ok()) {
                Some(MediaPlaybackAutoRepeatMode::Track) => RepeatMode::Track,
                Some(MediaPlaybackAutoRepeatMode::List) => RepeatMode::List,
                _ => RepeatMode::None,
            };
            let shuf_active = pb
                .IsShuffleActive()
                .ok()
                .and_then(|r| r.Value().ok())
                .unwrap_or(false);
            (playing, pp, prev, next, seek, rep, shuf, rmode, shuf_active)
        } else {
            return false;
        };

    let tl_opt = s.GetTimelineProperties().ok().map(|tl| {
        let start = tl.StartTime().map(|t| t.duration).unwrap_or(0);
        let pos = tl
            .Position()
            .map(|t| (t.duration.saturating_sub(start) / 10_000).max(0) as u64)
            .unwrap_or(0);
        let end = tl
            .EndTime()
            .map(|t| (t.duration.saturating_sub(start) / 10_000).max(0) as u64)
            .unwrap_or(0);
        (pos, end)
    });

    let mut w = state.write();
    if !w.has_session || w.is_blocked {
        return false;
    }
    w.is_playing = is_playing;
    w.can_play_pause = can_pp;
    w.can_previous = can_prev;
    w.can_next = can_next;
    w.can_seek = can_seek;
    w.can_repeat = can_rep;
    w.can_shuffle = can_shuf;
    w.repeat_mode = repeat_mode;
    w.shuffle_enabled = shuffle;
    if let Some((pos, end)) = tl_opt {
        w.position_ms = pos;
        w.duration_ms = end;
        w.last_timeline_update_ms = now_unix_ms();
    }
    true
}

fn update_state(
    session: &Option<GlobalSystemMediaTransportControlsSession>,
    blocked_apps: &[String],
    state: &Arc<RwLock<MediaState>>,
    track_rev: &mut u64,
    last_track_key: &mut String,
    last_art_hash: &mut u64,
    cached_art: &mut Option<Arc<DecodedBitmap>>,
    wic_factory: Option<&IWICImagingFactory>,
) {
    let Some(s) = session else {
        *state.write() = MediaState::default();
        *last_track_key = String::new();
        *cached_art = None;
        return;
    };

    let app_id = s
        .SourceAppUserModelId()
        .map(|h| h.to_string_lossy())
        .unwrap_or_default();
    let app_display_name = friendly_app_name(&app_id);

    let is_blocked = blocked_apps.iter().any(|b| {
        let pat = b.trim().to_lowercase();
        !pat.is_empty()
            && (app_id.to_lowercase().contains(&pat)
                || app_display_name.to_lowercase().contains(&pat))
    });

    if is_blocked {
        let mut st = MediaState::default();
        st.has_session = true;
        st.is_blocked = true;
        st.app_id = app_id;
        st.app_display_name = app_display_name;
        *state.write() = st;
        return;
    }

    let props = s.TryGetMediaPropertiesAsync().and_then(|op| op.join()).ok();
    let (title, artist, album) = if let Some(ref p) = props {
        (
            p.Title().map(|h| h.to_string_lossy()).unwrap_or_default(),
            p.Artist().map(|h| h.to_string_lossy()).unwrap_or_default(),
            p.AlbumTitle()
                .map(|h| h.to_string_lossy())
                .unwrap_or_default(),
        )
    } else {
        (String::new(), String::new(), String::new())
    };

    let track_key = format!("{}|{}|{}", app_id, title, artist);
    if track_key != *last_track_key {
        *last_track_key = track_key;
        *track_rev += 1;
        *cached_art = None;
        *last_art_hash = 0;
    }

    if let Some(ref p) = props {
        if let Ok(thumb) = p.Thumbnail() {
            if let Ok(stream) = thumb.OpenReadAsync().and_then(|op| op.join()) {
                if let Some(bytes) = read_stream_bytes(&stream) {
                    let h = hash_bytes(&bytes);
                    if h != *last_art_hash {
                        *last_art_hash = h;
                        *cached_art =
                            decode_image_bytes_to_pbgra(&bytes, h, wic_factory).map(Arc::new);
                    }
                }
            }
        }
    }

    let playback = s.GetPlaybackInfo().ok();
    let (is_playing, can_pp, can_prev, can_next, can_seek, can_rep, can_shuf, repeat_mode, shuffle) =
        if let Some(ref pb) = playback {
            let status = pb.PlaybackStatus().ok();
            let playing =
                status == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
            let ctrls = pb.Controls().ok();
            let (pp, prev, next, seek, rep, shuf) = if let Some(c) = ctrls {
                (
                    c.IsPlayEnabled().unwrap_or(false) || c.IsPauseEnabled().unwrap_or(false),
                    c.IsPreviousEnabled().unwrap_or(false),
                    c.IsNextEnabled().unwrap_or(false),
                    c.IsPlaybackPositionEnabled().unwrap_or(false),
                    c.IsRepeatEnabled().unwrap_or(false),
                    c.IsShuffleEnabled().unwrap_or(false),
                )
            } else {
                (true, false, false, false, false, false)
            };

            let rmode = match pb.AutoRepeatMode().ok().and_then(|r| r.Value().ok()) {
                Some(MediaPlaybackAutoRepeatMode::Track) => RepeatMode::Track,
                Some(MediaPlaybackAutoRepeatMode::List) => RepeatMode::List,
                _ => RepeatMode::None,
            };
            let shuf_active = pb
                .IsShuffleActive()
                .ok()
                .and_then(|r| r.Value().ok())
                .unwrap_or(false);

            (playing, pp, prev, next, seek, rep, shuf, rmode, shuf_active)
        } else {
            (
                false,
                false,
                false,
                false,
                false,
                false,
                false,
                RepeatMode::None,
                false,
            )
        };

    let (pos_ms, dur_ms) = if let Ok(tl) = s.GetTimelineProperties() {
        let start = tl.StartTime().map(|t| t.duration).unwrap_or(0);
        let pos = tl
            .Position()
            .map(|t| (t.duration.saturating_sub(start) / 10_000).max(0) as u64)
            .unwrap_or(0);
        let end = tl
            .EndTime()
            .map(|t| (t.duration.saturating_sub(start) / 10_000).max(0) as u64)
            .unwrap_or(0);
        (pos, end)
    } else {
        (0, 0)
    };

    *state.write() = MediaState {
        has_session: true,
        is_blocked: false,
        title,
        artist,
        album,
        app_id,
        app_display_name,
        is_playing,
        can_play_pause: can_pp,
        can_previous: can_prev,
        can_next: can_next,
        can_seek,
        can_repeat: can_rep,
        can_shuffle: can_shuf,
        repeat_mode,
        shuffle_enabled: shuffle,
        position_ms: pos_ms,
        duration_ms: dur_ms,
        last_timeline_update_ms: now_unix_ms(),
        artwork: cached_art.clone(),
        track_revision: *track_rev,
    };
}

fn read_stream_bytes(
    stream: &windows::Storage::Streams::IRandomAccessStreamWithContentType,
) -> Option<Vec<u8>> {
    let size_u64 = stream.Size().ok()?;
    if size_u64 == 0 || size_u64 > 16 * 1024 * 1024 {
        return None;
    }
    let size = size_u64 as u32;
    let buf = Buffer::Create(size).ok()?;
    let read_buf = stream
        .ReadAsync(&buf, size, InputStreamOptions::ReadAhead)
        .ok()?
        .join()
        .ok()?;
    let len = read_buf.Length().ok()? as usize;
    let reader = windows::Storage::Streams::DataReader::FromBuffer(&read_buf).ok()?;
    let mut bytes = vec![0u8; len];
    reader.ReadBytes(&mut bytes).ok()?;
    Some(bytes)
}

fn decode_image_bytes_to_pbgra(
    bytes: &[u8],
    hash: u64,
    cached_factory: Option<&IWICImagingFactory>,
) -> Option<DecodedBitmap> {
    unsafe {
        let owned_factory;
        let factory: &IWICImagingFactory = match cached_factory {
            Some(f) => f,
            None => {
                owned_factory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
                &owned_factory
            }
        };
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || w > 4096 || h > 4096 {
            return None;
        }
        // Downscale large cover art (e.g. 1600x1600 = 10MB) to max 192px so RAM stays <= 144KB
        // and software bitmap blitting stays instant with crisp Fant filtering!
        const MAX_DIM: u32 = 192;
        let (out_w, out_h, source): (u32, u32, IWICBitmapSource) = if w > MAX_DIM || h > MAX_DIM {
            let scale = (MAX_DIM as f32 / w.max(h) as f32).min(1.0);
            let nw = ((w as f32 * scale).round() as u32).max(1);
            let nh = ((h as f32 * scale).round() as u32).max(1);
            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&frame, nw, nh, WICBitmapInterpolationModeFant)
                .ok()?;
            (nw, nh, scaler.cast().ok()?)
        } else {
            (w, h, frame.cast().ok()?)
        };
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )
            .ok()?;
        let stride = out_w * 4;
        let mut pixels = vec![0u8; (stride * out_h) as usize];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut pixels)
            .ok()?;
        Some(DecodedBitmap {
            width: out_w,
            height: out_h,
            pixels,
            hash,
        })
    }
}

fn friendly_app_name(app_id: &str) -> String {
    let lower = app_id.to_lowercase();
    if lower.contains("qqmusic") {
        "QQ 音乐".to_string()
    } else if lower.contains("cloudmusic") {
        "网易云音乐".to_string()
    } else if lower.contains("spotify") {
        "Spotify".to_string()
    } else if lower.contains("applemusic") || lower.contains("apple.music") {
        "Apple Music".to_string()
    } else if lower.contains("foobar2000") {
        "foobar2000".to_string()
    } else if lower.contains("msedge") {
        "Microsoft Edge".to_string()
    } else if lower.contains("chrome") {
        "Google Chrome".to_string()
    } else if let Some(stem) = app_id.split('!').next() {
        stem.trim_end_matches(".exe").to_string()
    } else {
        app_id.to_string()
    }
}

fn activate_player_app(app_id: &str) {
    let exe_needle = app_id.split('!').next().unwrap_or(app_id).to_lowercase();

    // First try finding an existing visible window matching the executable name
    struct FindCtx {
        needle: String,
        self_pid: u32,
        top_app: HWND,
        found: HWND,
    }

    let mut ctx = FindCtx {
        needle: exe_needle.clone(),
        self_pid: unsafe { GetCurrentProcessId() },
        top_app: HWND(std::ptr::null_mut()),
        found: HWND(std::ptr::null_mut()),
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam.0 as *mut FindCtx);
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex & WS_EX_TOOLWINDOW.0) != 0 {
                return BOOL(1);
            }
            if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                if !owner.0.is_null() {
                    return BOOL(1);
                }
            }
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return BOOL(1);
            }

            let is_iconic = IsIconic(hwnd).as_bool();
            if !is_iconic {
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    if (rc.right - rc.left) < 120 || (rc.bottom - rc.top) < 80 {
                        return BOOL(1);
                    }
                }
            }

            let mut cls_buf = [0u16; 64];
            let cls_len = GetClassNameW(hwnd, &mut cls_buf);
            if cls_len > 0 {
                let cls = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
                if matches!(
                    cls.as_str(),
                    "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "Progman"
                        | "WorkerW"
                        | "NotifyIconOverflowWindow"
                        | "TopLevelWindowForOverflowXamlIsland"
                        | "Windows.UI.Core.CoreWindow"
                ) {
                    return BOOL(1);
                }
            }

            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == ctx.self_pid {
                return BOOL(1);
            }

            if ctx.top_app.0.is_null() && !is_iconic {
                ctx.top_app = hwnd;
            }

            if ctx.found.0.is_null() {
                if let Ok(proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                    let mut buf = [0u16; 520];
                    let mut len = buf.len() as u32;
                    let ok = QueryFullProcessImageNameW(
                        proc,
                        PROCESS_NAME_WIN32,
                        PWSTR(buf.as_mut_ptr()),
                        &mut len,
                    )
                    .is_ok();
                    let _ = windows::Win32::Foundation::CloseHandle(proc);
                    if ok && len > 0 {
                        let full = String::from_utf16_lossy(&buf[..len as usize]);
                        let base = full.rsplit('\\').next().unwrap_or(&full).to_lowercase();
                        let target_base = ctx.needle.trim_end_matches(".exe");
                        if base.contains(target_base) {
                            ctx.found = hwnd;
                        }
                    }
                }
            }

            if !ctx.found.0.is_null() && (!ctx.top_app.0.is_null() || is_iconic) {
                return BOOL(0);
            }
            BOOL(1)
        }
    }

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut _ as isize));
        if !ctx.found.0.is_null() {
            let fg = GetForegroundWindow();
            let is_iconic = IsIconic(ctx.found).as_bool();
            if !is_iconic && (fg == ctx.found || ctx.top_app == ctx.found) {
                // Toggle behavior: clicking the taskbar player while the player is already
                // the active/topmost normal window minimizes it (even though Shell_TrayWnd
                // briefly takes focus on click).
                let _ = ShowWindow(ctx.found, SW_MINIMIZE);
            } else {
                if is_iconic {
                    let _ = ShowWindow(ctx.found, SW_RESTORE);
                }
                let _ = SetForegroundWindow(ctx.found);
            }
            return;
        }

        // Fallback: if UWP AUMID (contains '!'), activate via IApplicationActivationManager
        if app_id.contains('!') {
            if let Ok(mgr) = CoCreateInstance::<_, IApplicationActivationManager>(
                &ApplicationActivationManager,
                None,
                CLSCTX_INPROC_SERVER,
            ) {
                let h_aumid = HSTRING::from(app_id);
                let _ = mgr.ActivateApplication(PCWSTR(h_aumid.as_ptr()), PCWSTR::null(), AO_NONE);
            }
        }
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
