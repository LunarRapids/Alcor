# Changelog

[简体中文](zh-CN.md) · **English**

User-visible changes in each Alcor release. Versions follow [Semantic Versioning](https://semver.org/). Alcor is refactored from [Argus](https://github.com/Ray-lea/Argus) (v0.8.0); earlier upstream history is maintained in the upstream repository.

## [1.2.6](https://github.com/LunarRapids/Alcor/compare/v1.2.4...v1.2.6) - 2027-01-03

### Features

- **New "Energy" Column on Processes**: Added an **Energy** column right after GPU by default (automatically enabled when upgrading from earlier versions), supporting click-to-sort, drag reordering, and hover descriptions. The header displays live system or chip power draw (`W`), while each process and group row shows its share of active energy usage (`%`) to spot power-hungry apps at a glance.
- **Independent Taskbar Monitor "Width" Settings**: Added a dedicated **Width** card under **Edit Taskbar Monitor → Appearance & format** with **Auto / Uniform** alignment and a **56–140 px card width slider** to narrow or widen cards horizontally without shrinking text. In Uniform mode, wider readings expand individually without stretching adjacent shorter cards, across all five taskbar styles.
- **Single-Preset JSON Export & Import for Monitors**: Added **Export** and **Import** buttons to the titlebar of both **Edit Desktop Monitor** and **Edit Taskbar Monitor** to share or back up individual presets as clean `.json` files (excluding machine-specific screen coordinates and taskbar offsets). Importing lets you customize the preset name, prevents overwriting existing presets, and optionally applies the preset immediately.
- **Unified Tray Status Dot & Dynamic Style Descriptions**: The description beneath **Tray icon** on the Components page now adapts to the selected style with **Metric** placed directly below it. Added a **Tray status dot** toggle showing a crisp, uniform solid circle at the top-right corner of all five visible tray icon styles in priority order: **Red (Recording) > Yellow (Instant Replay active) > Blue (Update available)**.
- **Fully Decoupled Desktop Monitor Modes & Unified Names**: Unified Desktop Monitor mode names as **Standard**, **Minimal grid**, and **Minimal strip**, with fully independent preset lists, active presets, appearance, opacity, and screen positions. The tray quick panel, tray menu, and preset shortcut cycle strictly within the active mode without crossing over (while game auto-switching still supports cross-mode presets).

### Fixes

- **Desktop Monitor Switching & Stuck-Overlay Fixes**: Fixed cases where toggling Desktop Monitor or switching modes and presets failed to apply or left the overlay stuck on screen; manually turning off an auto-opened Desktop Monitor during gameplay no longer causes it to pop back up for that session.
- **Task Manager Replacement Handover & Accurate Status**: Fixed cases where pressing `Ctrl+Shift+Esc` failed to bring up Alcor or timed out back to Windows Task Manager; Settings now accurately flags outdated or missing replacement copies with a repair option, and portable builds with Task Manager replacement enabled continue receiving updates properly.
- **Uninstalled RTSS Lock, Copy Cleanup & Multi-Monitor Fixes**: Kept the RTSS toggle strictly disabled when RTSS is not installed, stopped game-only shortcuts from appearing in Shortcuts overview when Gaming features is set to "Show here only", removed outdated History references from interface descriptions, and kept monitor overlays inside the visible work area after display hotplug or DPI changes.

### Performance

- **Lower Background Power Draw & Smarter Idle Savings**: Automatically pauses main-window updates when completely covered by another app and resumes immediately on uncover; skips unchanged tray icon and Taskbar Monitor updates; reads hardware sensors for Desktop Monitor only when displayed; slows idle SSD temperature checks when no disk I/O occurs so drives can sleep; and reduces background wakeups during recording, display-off, and lock-screen states.

## [1.2.4](https://github.com/LunarRapids/Alcor/compare/v1.2.3...v1.2.4) - 2027-01-02

### Fixes

- **Uniform Taskbar Card Widths in Curves Style**: Kept the roomier classic Standard spacing between labels and values while giving Power, CPU, GPU, Memory, and rate cards a neat, uniform width instead of uneven card lengths.
- **Consistent Taskbar Card Height at Small Text Sizes**: Choosing Extra Small or Small text sizes now scales only the text inside each card while keeping the card box at the standard Windows 11 taskbar height with even top and bottom margins.

## [1.2.3](https://github.com/LunarRapids/Alcor/compare/v1.2.2...v1.2.3) - 2027-01-02

### Fixes

- **Restored Classic Taskbar Monitor Proportions & Steady Widths**: Restored the roomier classic Standard card widths, label-to-value gaps, and unit proportions so CPU, GPU, Memory, Power, and rate cards look balanced; switching Number Format presets (Standard, Compact, Steady, Even, or Custom) now keeps card widths and horizontal spacing steady across all five taskbar styles, with clearer inline examples.
- **Symmetric Top & Bottom Taskbar Spacing**: Enforced equal top and bottom taskbar margins across all styles, text sizes, and display scales, and refined vertical centering for dual-line CJK rate labels, duration cards, progress bars, and plated layouts so text no longer crowds the top edge.
- **Collapsed Add-Device Groups & Isolated Editor States**: The Add Device accordion in the Taskbar Monitor Editor now starts all collapsed on open instead of auto-expanding NPU, keeps fold states independent when both Desktop and Taskbar editors are open, and balances expanded card padding.

## [1.2.2](https://github.com/LunarRapids/Alcor/compare/v1.2.1...v1.2.2) - 2027-01-02

### Fixes

- **Reliable Laptop Lid Wake, Lock-Screen Recovery & Instant Replay**: Improved automatic recovery after laptop lid close, Modern Standby, and lock-screen unlock so Desktop Monitor, game recognition, and Instant Replay resume cleanly without getting stuck; Instant Replay now waits until the desktop is unlocked before resuming, preventing repeated capture errors when returning from the lock screen.
- **Task Manager Replacement & Desktop Monitor Always-on-Top Stability**: Improved Task Manager replacement handover reliability during fullscreen gaming and system wakeups, and kept the Task Manager interface copy automatically in sync after updates; refined Desktop Monitor topmost handling around fullscreen games and system overlays so it reliably returns to the top after switching windows or exiting games.
- **Aligned Taskbar & Desktop Monitor Cards and Monitor Editor Polish**: Unified Taskbar Monitor card heights and vertical baselines with cleaner dual-line network and disk alignment while keeping the overflow badge size intact; fixed Desktop Monitor Minimal Grid curves, Minimal Strip baselines and preset prefixes, multi-part duration formatting, undo/redo coverage, and independent state across open editor windows.
- **Downward Card Expansion, Disabled Switches & Multi-Monitor Fixes**: Fixed collapsible cards and dropdown menus opening upward instead of downward across Settings and Components; sub-options inside Gaming Features now default to off so each can be enabled on demand, and unavailable controls such as uninstalled RTSS stay clearly dimmed and locked; also resolved edge cases in multi-monitor fullscreen detection, live full-config import, hardware overheat alerts, and Taskbar Media Player interaction.

### Performance

- **Deep Idle Power Saving & Smoother Page Navigation**: Enabled deep idle sleep in tray mode when monitors are off, skipped background media listeners when the taskbar player is disabled, and slowed taskbar updates during fullscreen sessions; moved hardware inventory, audio device listing, and recording capability checks into the background to eliminate brief pauses when switching Settings and Components pages while extending laptop battery life.

## [1.2.1](https://github.com/LunarRapids/Alcor/compare/v1.2.0...v1.2.1) - 2027-01-02

### Features

- **Five-Level Taskbar Monitor Sizing & Refined Spacing**: Restored the roomier default taskbar monitor size with uniform module heights and font proportions across CPU, GPU, Memory, Battery, Disk, and Network readings. Expanded text size to 5 levels (**Extra Small / Small / Standard / Large / Extra Large**) with clearer differences between **Compact / Standard / Loose** spacing, sharper text rendering, `0%–100%` opacity affecting only the background plate (keeping text at full clarity), and dynamic battery charging/discharging colors.
- **Auto-Open Desktop Monitor on Game & Cross-Style Preset Switching**: Added **Auto-open Desktop Monitor on game**, automatically showing Desktop Monitor when a recognized game launches, keeping it visible across brief Alt+Tab switches, and closing it when the game exits (never closing overlays manually enabled beforehand, and suppressing re-open for the current session if dismissed manually). Auto-switch presets now support choosing game and idle presets across **Standard**, **Minimal Grid**, and **Minimal Strip** with `[Standard]`, `[Grid]`, and `[Strip]` tags while keeping each style's saved screen position and anchor independent.

### Fixes

- **Eliminated Intermittent Mouse Cursor Flicker**: Fixed intermittent system cursor flicker triggered by taskbar monitor and overlay layer refreshes during everyday desktop use.
- **Desktop Monitor Preset Labels & Refresh Fixes**: Fixed missing or blank preset names in Desktop Monitor dropdowns on affected devices, resolved cross-form preset switching and deletion edge cases, and fixed auto-opened or hold-to-peek overlays occasionally delaying their first data update when woken from the tray.

### Performance

- **Lower Idle Wakeups & Better Laptop Battery Life**: Automatically paused taskbar layout checks and background polling while locked, display-off, or covered by fullscreen apps; switched idle game detection to wake immediately on window focus changes so background wakeups and repeated lookups drop sharply; kept discrete GPUs asleep when only NPU readings are monitored and skipped unused curve calculations to reduce everyday CPU usage and improve battery life.

## [1.2.0](https://github.com/LunarRapids/Alcor/compare/v1.1.3...v1.2.0) - 2026-12-31

### Features

- **Standalone Desktop & Taskbar Monitor Editors**: Upgraded Components monitor cards with live miniature previews that open dedicated three-tab **Edit Desktop Monitor** and **Edit Taskbar Monitor** windows. Changes preview live on the real overlay and taskbar with independent per-tab undo/redo (`Ctrl+Z` / `Ctrl+Y`), unified titlebar **Save** (`Ctrl+S`) and **Save as…**, and unsaved-close confirmation with automatic rollback on discard. The desktop canvas now shows real local hardware readings, adopts a more balanced default Standard Mode layout, and adds a **Hold to peek** hotkey mode; Taskbar Monitor adds full-card drag reordering, clear `GPU 0 / GPU 1` model subtitles, a collapsible Add Device picker, and direct on-taskbar offset dragging.
- **Three-State Gaming Features Switch & Unified Collapsible Cards**: Added a three-state **Gaming features** switch under **Settings → General & appearance** (**Off / Show here only / Show everywhere**, defaulting to Off on fresh installs while keeping it On automatically for existing users who already configured gaming features). When off, FPS capture and RTSS polling stop completely and game-only controls stay hidden. Standardized default-collapsed cards that auto-expand on search matches (Gaming Features, MCP, Recording Audio Settings, Threshold Colors, and Storage Cleanup), and refreshed first-run onboarding.
- **Recording & Instant Replay Audio System Upgrade**: Added a collapsible **Audio settings** card under **Components → Recording & replay** with system output and microphone pickers, live recording volume and mic gain controls (without changing Windows master volume), a local noise gate, voice auto-ducking, dual independent AAC audio tracks in MP4 recordings, and a global recording-only mic mute hotkey (synced with a mute icon inside the capture-excluded corner timer badge).
- **System-Wide Stutter Trace, Sleep History & Battery Health Trends**: Expanded **Game Stutter Trace** into system-wide **Stutter Trace**, adding automatic capture for unresponsive apps (≥ 2 s), GPU driver resets (`TDR 4101`), and USB/Bluetooth resets with inline spike waveform charts on expanded events while keeping game frametime tracking as an internal sub-toggle. Added on-demand **Sleep History** under **System**, and added Overview/Details tabs to **Performance → Battery** with long-term battery health charts and a gentle AC underpowered drain notice.
- **Global Hotkey Conflict Notices, Listening Filter & Upstream Improvements**: Added non-blocking duplicate and OS conflict notices across all global hotkeys (saving normally while highlighting conflicts in amber on the affected row and in the Shortcuts overview); added a **Listening only** filter on Connections; synced upstream Argus improvements including structured process search suggestions, process user names, visual CPU Core Map, standalone Process Rules window, Performance sidebar hardware models, clickable status bar readings, and NPU plus next-gen hardware sensor support, alongside cleaner Settings and About ordering.

### Fixes

- **Bluetooth HFP Switching, Audio Clipping & Long-Recording Drift**: Improved microphone capture so Bluetooth headsets stay in stereo instead of switching to hands-free HFP mode when recording starts, smoothed high-volume system/mic mixing to eliminate clipping, and kept long recordings in A/V sync.
- **Taskbar Monitor Initial Left/Right Placement Label**: Aligned the Components card title and preview with actual left-side placement on centered Windows 11 taskbars when Taskbar Monitor is first enabled.

### Performance

- **On-Demand Hardware Polling & Lower Idle Power Draw**: Desktop and taskbar monitors now poll only the hardware sensors needed by currently displayed cards, letting unused discrete GPUs and sensors stay asleep to lower everyday CPU/GPU load and improve laptop battery life.

## [1.1.3](https://github.com/LunarRapids/Alcor/compare/v1.1.1...v1.1.3) - 2026-12-30

### Features

- **Full Touchscreen Parity**: Added complete Windows touch input support across the main window, tables, drag controls, taskbar widgets, and overlays so tap, long-press, scrolling, dragging, and window picking match mouse interaction.
- **Per-App Mute, Firewall Network Blocking & Process Activity Badges**: Added **Mute application** and **Block network access** (paired Windows Firewall outbound + inbound rules with core OS/Alcor protection and active firewall-disabled detection) to the process context menu. Added active audio, live network traffic, muted, and blocked row badges, added **Efficiency mode**, **Audio state**, and **Network state** switches under **Settings → Processes & rules → Marks beside names** (7 toggles total, skipping background audio polling when unneeded), unified icon-only filter buttons on both Processes and Connections toolbars, and added a **Blocked apps** manager in the Connections overflow menu.
- **Unified Desktop Monitor Styles, Vertical Strip Designer & Standalone Time Group**: Replaced separate standard/minimal toggles with a single dropdown (**Standard Grid / Minimal Grid / Minimal Single-Row Strip**) plus an optional style-cycling hotkey, standardized preset name prefixes, and added a standalone **Time** group with an inline **Show seconds** toggle. Redesigned the Single-Row Strip designer with a theme-matched live horizontal preview bar on top and a vertical group reorder list below (top-to-bottom = left-to-right on the strip), featuring whole-row live-lift drag-and-drop with real-time neighbor auto-shifting for both groups and metrics, full Light/Dark theme adaptation, and an inline divider toggle.
- **Wi-Fi Link Details, Memory Die Specs & Tiered Connection Exposure**: **Performance → Network** displays Wi-Fi signal strength, band/channel, Wi-Fi generation, and negotiated link rates when on Wi-Fi (auto-hidden on Ethernet); Memory details show die vendor, JEP106 decoding, and XMP/EXPO specs when readable; **Connections** labels TCP listeners (**Exposed / Local only**) and fixed UDP ports with reduced ephemeral-port noise.
- **Unified Notification Standards, Decoupled Hardware Alerts & Media Player Offset**: Unified popup/lock-key controls with a **Hide in fullscreen** switch; split **Components → Thresholds** into **Monitor reading colors** (with aligned checkboxes on every row, dark active text, and disabled grey-out instead of collapsing) and independent **Hardware overheat & high memory alerts** (CPU temp, GPU temp, RAM); added per-side Taskbar Media Player offset sliders with full-layout tick marks and live room captions; added Windows 11 three-tier power mode fallback; redesigned the Shortcuts overview modal to dynamically reflect active bindings and Task Manager replacement state.

### Fixes

- **Window Z-Order, Filtered Group Folding & Context Menu Cleanup**: Fixed unpinned Alcor windows staying above clicked background windows; fixed Expand/Collapse in the process context menu when Muted/Blocked filters are active; streamlined the **Window** submenu by keeping pinning in the menu while retaining continuous opacity in the Details drawer.
- **Designer Close Stutter, Strip Sub-4px Spacing & Core Edge Cases**: Eliminated stutter when closing the Layout Designer and restored `0–3 px` spacing in Minimal Single-Row Strip mode; fixed Instant Replay default auto-bitrate clamping, automation capture action casing, and JEP106 memory vendor bank mappings; aligned Display descriptions across Taskbar Monitor and Taskbar Media Player and corrected player offset wording.

### Performance

- **Lower Rendering Overhead & Background Power Draw**: Optimized hot-path UI allocations, zero-allocation process badge path lookups, lock-free atomic taskbar offset syncing, and capture/telemetry caching to reduce background wakeups and everyday power consumption.

## [1.1.1](https://github.com/LunarRapids/Alcor/compare/v1.1.0...v1.1.1) - 2026-12-27

### Features

- **Startup Default Page: Last Opened Location & Full Page List**: Added "Last opened location" under Settings → General & appearance → Default startup page to restore the last visited page and sub-section (Settings, Components, and System) on launch or tray reopen, and completed the list with Settings and About in navigation order.

### Fixes

- **Eliminated Intermittent Mouse Cursor Flicker**: Unified the Desktop Monitor frosted acrylic rendering pipeline to prevent double-acrylic hardware cursor flicker, and tightened cursor hit-testing across click-through overlays, status popups, and the main window so non-interactive overlays never hijack the system cursor.
- **Stable Always-on-Top Desktop Monitor Without Flicker**: Added topmost conflict detection with automatic backoff and event-driven reassertion on foreground changes, fullscreen exits, and external window pinning; automatically yields to higher-band OS overlays to prevent rapid Z-order fighting and flicker.
- **Window Restore, Popup Auto-Hide, Solid Countdown & Overlay Fixes**: Stopped taskbar unminimize, first show, and tray flyout deep links from redirecting back to the default page; clamped right-aligned select dropdowns against measured option widths; fixed `WM_PAINT` validation (`BeginPaint`/`EndPaint`) on hidden layered DirectComposition popups to prevent stuck notifications and message-loop starvation; rendered the 3-2-1 recording countdown digit and bottom step bars in crisp 100% solid colors without blur halos; narrowed taskbar overlay Z-order checks, scoped recording badge/countdown capture-exclusion strictly to visible windows with cached styling, fixed a potential unwrap in Game Stutter Trace completion, and updated the release channel link.

### Performance

- **Lower Background Allocations & Redundant Repaints**: Added pixel-level dirty detection to layered software surfaces to skip unchanged window commits; paused taskbar marquee/seekbar timers, monitor redraws, and audio capture polling while locked or display-off, and skipped main-window recording refreshes while minimized.
- **Fewer Background Wakeups & Better Laptop Battery Life**: Filtered media timeline callbacks at the WinRT layer while the flyout is closed to keep the media thread asleep; skipped pointer shape queries and idle encoder wakeups when cursor capture is disabled; extended battery cache intervals during background DC power save and tightened drain-alert pre-filtering to reduce idle power draw.

## [1.1.0](https://github.com/LunarRapids/Alcor/compare/v1.0.3...v1.1.0) - 2026-12-26

### Features

- **Continuous Hardware Screen Recording & 3-Second Transparent Countdown**: Builds on Instant Replay with continuous screen recording (`Ctrl+F9` start/stop, `Ctrl+Shift+F9` pause/resume by default; Quick Screenshot default hotkey moved to `Ctrl+F11`), sharing one GPU hardware encoder pipeline with Instant Replay so both can run simultaneously without duplicating GPU load. Includes a capture-excluded corner timer badge, physical monitor selection, and a default-on capture-excluded 3-second enlarged transparent countdown that adapts to Light/Dark mode and cancels on hotkey re-press.
- **Desktop Monitor Minimal Mode (Free Grid + Single-Row Strip)**: Adds an independent Minimal Mode showing colored hardware icons and compact unit readings (with GPU VRAM shown in used GB) in Free Grid or Single-Row Strip forms with anti-jitter tabular widths, `0–24 px` spacing, high-contrast group dividers, and independent saved positions, appearance, and presets. Desktop overlays stay always-on-top by default, with Lock position & click-through directly in the top card.
- **Canvas Designer Zoom & Live Strip Editor**: Adds `50%–150%` canvas zoom, Fit-to-View, and `Ctrl+Wheel` zoom; Minimal Mode opens directly into the Minimal Grid designer or live Single-Row Strip preview editor with click-to-configure hardware groups.
- **Fault Trace, Game Stutter Trace & Extended Leak Detection**: Adds Fault Trace and Game Stutter Trace alongside Hardware Info under a unified three-section System navigation, storing all data under `data/`. Includes circular hardware sampling, abnormal-reboot incident locking with boot config diffing, in-memory game frametime stutter capture, optional admin Deep Driver Trace (`.sys` attribution), extended leak detection for process RAM, VRAM, and kernel nonpaged pool (Top 5 driver pool tags), and redacted ZIP diagnostic exports with AI analysis prompts.
- **Window Pinning, Opacity Control & Process Diagnostics**: Adds non-blocking UIPI-aware window pinning, smooth `20%–100%` opacity sliders, and tray restore-all; adds a Performance Overview quick toggle and ephemeral details drawer on Processes, Check file locks and Go to service context actions, and `:port` search on Connections.
- **Secondary Display Taskbar Docking, Side Swap & Per-App Media Audio**: Both Taskbar Monitor and Taskbar Media Player support Windows 11 secondary taskbars with automatic opposite-side placement; the media hover flyout adds on-demand per-app media volume control and click-to-cycle per-app audio output routing (auto-resetting on player exit).
- **Local AI Assistant Access (MCP) & Quality-of-Life Additions**: Adds local `alcor --mcp` under Settings → Permissions & system (read-only queries plus two independent opt-in write toggles, with hardcoded protection for core Windows processes and Alcor itself), an on-demand collapsed `data/` storage cleaner under General & appearance, a concise upgrade highlights modal, live Windows accent sync, click-to-type sliders, customizable tray middle-click actions, and expanded tray quick controls.

### Fixes

- **Instant Replay & HDR Screenshots**: Fixed fullscreen game hotkey failures and save freezes, lock-screen handling, and pre-export disk-space checks; improved static HDR desktop screenshot tone-mapping with `CF_DIB` clipboard fallback; upgraded status toasts to collision-free vertical stacking.
- **Taskbar, Tray & Desktop Monitor**: Fixed taskbar media player overlapping tray icons after repeated fullscreen transitions; added taskbar battery hover detail cards and compact two-line layout for non-curve metrics; fixed empty-game FPS card hiding, fractional DPI jitter, font-scale drag stutter, and all process rows flashing green when restoring from minimized.
- **System Stability & Driver Detection**: Fixed >64-core CPU topology startup crash/alignment UB, affinity-only process rule execution, incomplete multi-monitor hardware inventory, read-only portable directory startup, lock-key repeat/modifier inversion, and `uninstall-alcor.bat` Windows 11 24H2 compatibility; added non-admin PawnIO and RTSS installation detection & gating (including running portable RTSS); upgraded portable self-updates to atomic same-volume replacement.

### Performance

- **Low-Overhead Capture Encoding & High-Refresh Chart Throttling**: Switched hardware capture/encode to `OPTIMAL_SPEED` real-time presets with fast static idle gating to eliminate iGPU utilization spikes during recording and replay; refined high-refresh chart redraw throttling and redundant paint pruning to lower main-process CPU and memory usage.
- **UI Syscall Caching, Canvas Reuse & Battery Life**: Cached RTSS probing and display enumeration to eliminate per-frame UI syscalls, accelerated software Canvas rendering and reused popup canvases (reclaimed when hidden), moved background audio watching to event-driven listeners, and reduced wakeups when display-off or locked to extend laptop battery life.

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
