# Changelog

[简体中文](zh-CN.md) · **English**

User-visible changes in each Alcor release. Versions follow [Semantic Versioning](https://semver.org/). Alcor is refactored from [Argus](https://github.com/Ray-lea/Argus) (v0.8.0); earlier upstream history is maintained in the upstream repository.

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
