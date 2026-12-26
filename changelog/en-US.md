# Changelog

[简体中文](zh-CN.md) · **English**

User-visible changes in each Alcor release. Versions follow [Semantic Versioning](https://semver.org/). Alcor is refactored from [Argus](https://github.com/Ray-lea/Argus) (v0.8.0); earlier upstream history is maintained in the upstream repository.

## [1.1.0](https://github.com/LunarRapids/Alcor/compare/v1.0.3...v1.1.0) - 2026-12-26

### Features

- **Desktop Monitor Minimal Mode (Free Grid + Single-Row Strip)**: Added a fully independent Minimal Mode that hides redundant text labels and keeps colored hardware icons with unit readings (showing GPU VRAM in used GB). Supports Free Grid and compact Single-Row Strip forms, fixed tabular column slots to eliminate strip jitter, separate saved positions, independent appearance/presets, and optional vertical group dividers. Desktop overlays stay always-on-top by default with Lock position & click-through moved right to the top card for quick unlocking.
- **Screen Recording 3-Second Transparent Centered Countdown**: Added a default-on, capture-excluded 3-second enlarged transparent countdown before manual screen recording (no opaque box, automatically switches ink color with Windows Light/Dark mode, cancellable mid-countdown by pressing the hotkey again, and suppresses redundant start toasts).
- **Layout Designer Canvas Zoom & Minimal Strip Editor**: Added `50%–150%` canvas zoom controls, one-click Fit-to-View, and `Ctrl+Wheel` smooth zooming to the Layout Designer. Opening the designer in Minimal Mode automatically switches to Minimal editing with a live Single-Row Strip preview, group reordering rail, and per-group metric toggles.
- **Fault Trace & Game Stutter Trace**: Upgraded the System page with a unified three-section navigation rail (Hardware Info / Fault Trace / Game Stutter Trace) and consistent top-settings / bottom-export card ordering, storing all archives strictly under `data/` beside `alcor.exe`. Covers bounded rolling telemetry, automatic pre-crash incident locking with config diffing, 75-second in-memory frame-time stutter capture, periodic stutter detection, optional admin deep driver DPC/ISR tracing (resolving kernel addresses to `.sys` driver names with standalone spike summaries), and sanitized ZIP diagnostic packs bundled with active resource leak snapshots, top kernel pool tags, and AI analysis prompts.
- **Process Window Control & Extended Resource Leak Alerts**: Added a top-right Performance Overview Strip toggle on Processes (off initially, left of Details) and ephemeral Details drawer opening from crosshair picking or explicit inspection without overwriting a closed preference. Supports non-blocking window pinning, smooth `20%–100%` opacity sliders, and tray restore-all. Resource leak alerts now also detect private committed memory, dedicated VRAM, and kernel nonpaged pool leaks (shown on both Processes and Performance → Memory with on-demand Top 5 driver pool tags).
- **Secondary Monitor Taskbar Docking & On-Demand Per-App Media Audio**: Supports docking both Taskbar Monitor and Taskbar Media Player on Windows 11 secondary taskbars (auto-swapping sides when sharing a display, independent across displays), plus on-demand per-app media volume control and temporary per-app audio output device routing in the hover flyout (automatically resetting to system default when the media app exits).
- **Collapsible Local Data Cleaner, Concise What's New & Redesigned About Hero**: Added a collapsed-by-default `data/` local storage cleaner in Settings → General & appearance (asynchronously scanning only when expanded, with a stacked usage bar, one-click clean-all, and read-only protection for config files and active capture buffers); added a concise current-version-only What's New summary modal for upgraded users (skipped for first-time onboarding); streamlined the About hero card to display the active graphics renderer inline.
- **Unified Controls, Motion & Two-Tier Opt-In MCP**: Upgraded sliders across the UI to smooth Fluent controls with click-to-type numeric entry; unified high-contrast sliding segmented controls, smooth height-folding cards, and aligned button sizing across all pages; optimized curve-less taskbar duration cards (uptime and battery remaining) into compact two-line tiles; added live Windows system accent sync, configurable tray middle-click shortcuts, and two-tier opt-in MCP controls.

### Fixes

- **Fixed lost audio in manual screen recordings**: Rebuilt the live muxer audio timeline scheduler with strictly monotonic frame indexing, silence gap bridging, pause-aware timestamps, and trailing padding so manual recordings preserve full audio.
- **Fixed incomplete multi-monitor hardware inventory**: Switched monitor enumeration to Windows CCD active display paths (`QueryDisplayConfig`) so all physical monitors report cleanly alongside BIOS version, power plan, HAGS status, and GPU driver versions.
- **Fixed deep driver trace activation & Taskbar Media Flyout polish**: Preferred manifest ETW sessions for network monitoring to free global system logger slots, fixed `EVENT_TRACE_SYSTEM_LOGGER_MODE` privilege and buffer setup (`Win32 error 1450`), and dimmed the entire Deep Driver Trace card when stutter tracing is off or unelevated; scoped Taskbar Monitor opacity strictly to card and capsule backgrounds; kept the flyout source app badge crisp while fading long song titles first and aligning audio rows cleanly.
- **Fixed Minimal Mode position isolation, onboarding consistency & UI polish**: Isolated saved coordinates across Standard, Minimal Grid, and Minimal Strip modes; standardized all onboarding feature toggles (all factory OFF by default); removed the white outer border on designer confirmation dialogs, hid "Only while plugged in" on battery-less desktop PCs, and standardized fixed-decimal formatting across live readouts.
- **Fixed all process rows flashing green when restoring from minimized**: Preserved process first-seen timestamps, tree expansion state, and icon cache across empty minimized snapshots so existing processes are never misflagged as newly started on restore.

### Performance

- **High-refresh chart wakeup & laptop battery power optimization**: Refined chart redraw throttling and redundant paint pruning, reducing chart tick frequency by ~47%, main-process CPU usage by ~50%, CPU cycle cost by ~35%, and private working set by ~9 MB on 160 Hz displays in Performance → CPU; replaced polling with event-driven background audio listening, stopped Taskbar Monitor and Media Player timers completely when disabled or when the display turns off (zero wakeups), and relaxed fullscreen/seekbar/topmost timers on battery to preserve laptop runtime.

## [1.0.4](https://github.com/LunarRapids/Alcor/compare/v1.0.3...v1.0.4) - 2026-12-24

### Features

- **Recording & Replay (single-encoder dual fan-out)**: Upgraded Instant Replay to Recording & Replay with continuous hardware-encoded screen recording (`Ctrl+F9` to start/stop & save, `Ctrl+Shift+F9` to pause/resume). Shares one DXGI + hardware encoder pipeline when used alongside Instant Replay, skips capture/encoding while paused with gapless A/V timestamps, and prefixes outputs with `Record_` vs `Replay_`.
- **Capture-excluded corner recording badge & safe display policies**: Added a click-through, topmost corner timer badge (Top-Right by default, 4 corners or off, hidden from screen recording and screenshots via `WDA_EXCLUDEFROMCAPTURE`). Both Recording and Replay default to the Primary display with manual physical monitor selection plus toggles for system audio, microphone, and cursor; display mode or monitor switches automatically finalize and save active recordings with zero footage loss.
- **Alcor-native read-only MCP access**: Re-integrated pure Alcor MCP as a single compact card under Settings → Permissions & system, exposing live hardware telemetry, multi-GPU status, battery watts/health, ETW/RTSS FPS, recording/replay status, processes, services, and startup items with strict privacy guardrails and zero idle overhead when off.
- **Upgraded tray menu & quick panel**: Added Start/Stop Recording (with live timer), Pause/Resume Recording, Toggle/Save Instant Replay, Quick Screenshot, and Cycle Desktop Monitor Preset directly into both the tray right-click menu and quick panel without stealing main-window focus.
- **Process & port diagnostics**: Added Check File Locks and Go to Service shortcuts to the Processes context menu, and added `:port` exact-port filtering to the Connections search box.
- **Coupled left/right taskbar position swap**: Both Taskbar Monitor and Taskbar Media Player now offer Left side / Right side placement in Components settings and their right-click quick panels, enforcing opposite sides so changing either immediately swaps the other while respecting the Windows 11 Widgets button.

### Fixes

- **Fixed fullscreen game hotkey failure & input freeze during replay save**: Switched to kernel `RegisterHotKey` primary + non-consuming `WH_KEYBOARD_LL` fallback with 300 ms deduplication and off-thread async hotkey execution, resolving `Ctrl+F10` failures and mouse/keyboard freezes in games such as League of Legends. Default Quick Screenshot hotkey moved to `Ctrl+F11` (migrated automatically from `< 1.0.4` configs).
- **Fixed taskbar battery hover card, animation & click navigation**: Restored hover highlight animation, hover detail flyout (charge curve, signed watts, remaining runtime, health %, and busiest power-load apps), and left-click jump to Performance → Battery for all taskbar battery metrics.
- **Collision-free stacking notifications & instant save feedback**: Rebuilt floating status notifications with per-channel in-place updates, vertical stacking, and lock-key/badge avoidance; saving replay/recording now gives immediate feedback and updates in place, and Screenshot/Recording/Replay failures all show concise human-readable reasons.
- **Fixed taskbar media player overlapping tray icons after repeated fullscreen gaming**: Deferred layout updates during fullscreen instead of dropping them, added a 3.5 s post-fullscreen/display-change settle pass, compared against real Win32 window bounds, and measured visible `TrayNotifyWnd` children so the player never overlaps tray icons or overflow chevrons.
- **Unified status pills & removed unused background history writes**: Standardized status badges, buttons, icons, and monospace fonts across Kernel Sensors, RTSS, Local Telemetry API, and MCP cards, and stopped unused background history disk recording.

## [1.0.3](https://github.com/LunarRapids/Alcor/compare/v1.0.2...v1.0.3) - 2026-12-19

### Features

- **Unified game recognition & rules**: FPS telemetry now defaults to active games only so wallpapers and desktop apps do not cause false readings. Added customizable game whitelist and ignore lists editable from Settings, Desktop Monitor, Instant Replay, or the Processes right-click menu, with a built-in `.exe` file picker.
- **Unlimited monitor presets & auto-switching**: Added a dedicated Monitor Presets card supporting unlimited saved layouts, rename, duplicate, delete, JSON export/import, preset-cycle hotkey, and automatic game/desktop preset switching with four-corner edge anchoring across tall and wide layouts.
- **All-in-one Layout Designer & unified multi-GPU cards**: Folded Desktop Monitor reading selection, multi-device options, and within-group ordering directly into the Layout Designer's Groups tab with live preview. Multi-GPU systems now list each GPU as an independent collapsible `GPU 0 · <Model>`, `GPU 1 · <Model>` section matching Windows Task Manager order and full adapter names across All curves, Groups, and KPI tiles. Opening the designer works anytime by automatically pausing and restoring the floating monitor.
- **Dedicated Battery group, charge/discharge power & remaining runtime**: On battery-equipped devices, both Desktop Monitor and Taskbar Monitor now offer a dedicated Battery group with live charge level, signed charge/discharge power (`+64.8 W` / `-16.4 W`), power curve, estimated remaining runtime, and unified dynamic charge/discharge status coloring; hidden automatically on systems without a battery.
- **Frame-time stutter thresholds, hybrid CPU affinity & game auto power plans**: Added Frame Time to Components → Thresholds (33 ms default critical alert, fully editable) with amber/red spike highlighting on the frametime curve; added hybrid CPU core affinity rules (P-Core, E-Core, LP-E, combinations, and custom cores with critical system process protection); added Game Auto Power Plan switching under Settings → Power & battery.
- **One-click full configuration backup & migration**: Added full configuration export and import under Settings → General & appearance, bundling settings, thresholds, process rules, game lists, monitor presets, and UI preferences into a single JSON file with automatic pre-import local backup and missing-path fallback.
- **Game-triggered Instant Replay & navigation defaults**: Added game-based automatic start/stop for Instant Replay (honoring battery power policy and manual in-game stops), added Open Folder buttons next to Replay and Screenshot directories, and added Default Startup Page under Settings (defaults to Processes and also applies when reopening from tray).
- **Idle FPS hiding, battery drain alerts & local telemetry API**: Added idle behavior options for FPS-only cards (Always show / Hide and shrink / Hide only, keep position), an optional high battery drain background process toast under Settings → Power & battery, and an optional Local telemetry shared memory API under Settings → Permissions & system.

### Fixes

- Fixed missing Desktop Monitor primary GPU telemetry on multi-GPU systems and aligned GPU display names with Windows Task Manager via PnP device friendly names.
- Fixed wide taskbar battery power card sizing and aligned taskbar battery/power dynamic coloring with Desktop Monitor; unified CPU affinity dropdown wording and updated About page open-source credits.
- Fixed FPS, 1% / 0.1% Low, and average frame rate jitter and non-game false spikes by switching RTSS to per-frame ring-buffer percentiles with loading-stall filtering.
- Simplified Desktop Monitor Window Behavior into two clear switches (Always on top, Lock position & click-through), aligned all popup stay durations (0.5–5.0 s, default 2.0 s), and grouped the preset-cycle hotkey into the bottom Hotkeys card.

### Performance

- Removed unused History and Watch UI code, unified the offline build feature flag, and switched game auto-detection to zero-wakeup idle waiting to further reduce binary size and idle power draw.

## [1.0.2](https://github.com/LunarRapids/Alcor/compare/v1.0.1...v1.0.2) - 2026-12-15

### Features

- **Modular Desktop Monitor Layout Designer**: Added a visual 12-column snap-grid designer supporting 1–4 column grouped numbers, standalone all-metric live curves, KPI tiles, 4-way canvas expansion, 30-step undo (`Ctrl+Z`), font scaling (65%–180%), configurable module spacing (0–24 px), and pure-transparent text contrast shadows.
- **Optional RTSS FPS telemetry**: Integrated under Settings → Permissions & system with silent on-demand launch on AC, hidden tray icon, auto-exit on idle/battery, frame time / 0.1% Low / average FPS / graphics API readings, and automatic seamless fallback to native ETW.
- **Zero-idle Quick Screenshot**: Default `Ctrl+F9` with zero idle overhead; captures lossless PNG screenshots with cursor/primary/specific display targeting, automatic portrait rotation, auto SDR tone-mapping or native 16-bit HDR PNG & HDR clipboard copy, per-app folder sorting, and customizable save toasts.
- **Smart AC / battery power policies**: Added Settings → Power & battery with automatic or manually locked policies covering background/hardware power save, idle FPS/RTSS sleep, 60 FPS battery animation caps, and configurable Instant Replay battery handling.
- **Per-app archiving & UX polish**: Added optional per-app subfolders for Instant Replay and Quick Screenshot, unified popup position/duration controls, inline hotkey conflict detection, clearer monitor drag-reordering previews, and sensible initial sort defaults.

### Fixes

- Completed internal unification of helper executables and scheduled tasks to `Alcor` without carrying legacy `argus-*` transition code (upgrading from `v1.0.0 / v1.0.1` requires disabling **Replace Task Manager** / **Run as administrator** or running `uninstall-alcor.bat` and manually overwriting `alcor.exe`; normal auto-updates apply from `v1.0.2` onward). Also fixed portable `data/` resolution from protected copies and preserved `v1.0.1` Desktop Monitor selections on migration.
- Fixed pure-transparent theme switching, rounded corner artifacts, app icon edge cases, and trimmed dead code to reduce binary size and power draw.

## [1.0.1](https://github.com/LunarRapids/Alcor/compare/v1.0.0...v1.0.1) - 2026-12-14

### Features

- **Automatic primary display switch handling**: Seamlessly restarts Instant Replay on the new primary display with its native GPU, aspect ratio, and orientation while automatically closing Desktop Monitor.

### Fixes & Performance

- Fixed the in-app auto-update freeze on a `findstr` command window by switching to native Win32 silent hot-swap.
- Reworked Instant Replay capture and hardware encoding to fix stutter, dropped frames, rotated/portrait stretching, and low audio volume; consecutive saves now start from the previous cut point.
- Fixed game keyboard stalls after saving replay, missing Windows volume OSD, `Alt+Tab` issues, and taskbar widget overlap.
- Broadly optimized idle power, VRAM pooling, per-monitor GPU binding, and battery life.

## [1.0.0](https://github.com/LunarRapids/Alcor/releases/tag/v1.0.0) - 2026-12-12

- Initial Alcor release refactored from [Argus](https://github.com/Ray-lea/Argus), featuring the floating Desktop Monitor HUD, three-vendor hardware Instant Replay, taskbar monitor & media widget, lock-key flyouts, and portable hot updates.
