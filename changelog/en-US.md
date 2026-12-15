# Changelog

[简体中文](zh-CN.md) · **English**

User-visible changes in each Alcor release. Versions follow [Semantic Versioning](https://semver.org/). Alcor is refactored from [Argus](https://github.com/Ray-lea/Argus) (v0.8.0); earlier upstream history is maintained in the upstream repository.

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
