<div align="center">

<img src="../resources/logo.svg" width="100" height="100" alt="Alcor Logo">

# Alcor

![Version](https://img.shields.io/badge/Version-v1.2.0-009498)
![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/Native-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/License-AGPL--3.0-A42E2B)

[简体中文](../README.md) | **English** | [Changelog](../changelog/en-US.md) | [Download Latest](https://github.com/LunarRapids/Alcor/releases/latest)

</div>

<br>

Built upon the open-source [Argus](https://github.com/Ray-lea/Argus) project, Alcor brings everyday Windows system management, hardware telemetry, media controls, and diagnostics together in one lightweight native app: customizable desktop and taskbar hardware monitors with dedicated visual editors, taskbar media playback and per-app audio switching, hardware screen recording and Instant Replay with a full audio mixing pipeline, HDR screenshots, full touchscreen parity, structured process search and CPU Core Map, standalone Process Rules, per-app mute and firewall blocking, window pinning and opacity, system-wide stutter tracing, fault capture, sleep/wake history, battery health trends, an opt-in Gaming Features toggle, and optional local AI assistant (MCP) integration.

---

<a id="desktop-monitors"></a>
## Desktop Monitors &amp; Standalone Visual Editor

Alcor offers **Standard Mode**, **Minimal Grid**, and **Minimal Single-Row Strip** desktop overlays—switchable from the editor toolbar or cycled via hotkey, supporting both **Toggle** and **Hold to peek** (`hold to show, release to hide`) triggers. Overlays stay on top with click-through enabled by default, and each style stores its own position, layout, frosted acrylic backdrop, and pure transparency independently.

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-standard.gif" width="100%" alt="Alcor Standard Mode Desktop Monitor"><br>
<b>Standard Mode</b><br>
<sub>Compact left-column readings paired with live curves</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-minimal-grid.gif" width="100%" alt="Alcor Minimal Grid Desktop Monitor"><br>
<b>Minimal Grid</b><br>
<sub>Colored hardware icons and compact values without labels</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-minimal-strip.gif" width="100%" alt="Alcor Minimal Single-Row Strip Desktop Monitor"><br>
<b>Minimal Single-Row Strip</b><br>
<sub>Slim horizontal bar that hugs the screen edge</sub>
</td>
</tr>
</table>

<a id="visual-canvas-designer"></a>
### Standalone Desktop Monitor Editor: Live Readings, Per-Tab Undo &amp; Safe Rollback

The Components page displays a live miniature preview hero card that opens the dedicated **Edit Desktop Monitor** window (**Layout &amp; tiles**, **Appearance &amp; typography**, **Window &amp; hotkeys**) with live WYSIWYG updates on the real floating overlay:

- **Visual Assembly with Real Readings**: Grid modes feature snap-to-grid collision avoidance, corner resizing, column toggles, and `50%–150%` canvas zoom. Single-Row Strip mode pairs a live horizontal preview bar with a vertical group list supporting whole-row live-lift drag reordering, displaying real local hardware values directly inside the canvas.
- **Per-Tab Undo, Unified Save &amp; Auto-Revert**: Every tab maintains its own undo/redo history (`Ctrl+Z` / `Ctrl+Y`), while the titlebar provides unified **Save** (`Ctrl+S`) and **Save as…** controls. Closing with unsaved edits prompts to keep editing, discard (automatically reverting the live overlay and settings), or save.
- **Three-State Gaming Features Switch (Off by Default)**: Choose **Off / Show here only / Show everywhere** under **Settings → General &amp; appearance → Gaming features**. When off, FPS capture, RTSS polling, and game-only controls stay completely disabled and hidden for zero background overhead; turning it on restores default FPS tiles only if the layout was unmodified (leaving custom layouts untouched) and enables no-injection ETW FPS capture, optional RTSS metrics, multi-GPU grouping, and automatic game preset switching.

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/designer-standard.gif" width="100%" alt="Alcor Standard Mode Canvas Designer"><br>
<b>Standard Mode Designer</b><br>
<sub>Auto-reflow dragging and smooth tile resizing</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/designer-minimal-grid.gif" width="100%" alt="Alcor Minimal Grid Canvas Designer"><br>
<b>Minimal Grid Designer</b><br>
<sub>Compact tile placement with flexible columns</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/designer-minimal-strip.gif" width="100%" alt="Alcor Single-Row Strip Live Editor"><br>
<b>Single-Row Strip Editor</b><br>
<sub>Live horizontal preview with vertical live-lift reordering</sub>
</td>
</tr>
</table>

---

<a id="taskbar-hardware-monitor"></a>
<a id="taskbar-media-player"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/taskbar-monitor.gif" width="100%" alt="Alcor Taskbar Hardware Monitor Styles and Hover Card">
</td>
<td width="48%" valign="middle">
<h3>Taskbar Hardware Monitor</h3>
<p>Embeds directly into the Windows taskbar with <b>Labels, Two-row curves, Curves, Capsules, and Large figures</b> styles (defaulting to Curves with CPU, Memory, GPU, Disk, and Network readings) and a dedicated three-tab <b>Edit Taskbar Monitor</b> window.</p>
<ul>
<li><b>Full-Card Drag &amp; Categorized Picker</b>: Reorder active devices with mouse or touch by dragging the full two-line card; multi-GPU systems clearly show <code>GPU 0 / GPU 1</code> with model subtitles. The right column provides graph/backdrop/divider toggles and a collapsible Add Device list, backed by unified Save and unsaved-close rollback.</li>
<li><b>Interactive On-Taskbar Offset &amp; Secondary Displays</b>: Dock on primary or secondary taskbars, drag directly on the taskbar with mouse or touch to tune offsets, stack non-curve metrics into compact two-line tiles, and dial backdrop opacity down to pure transparency.</li>
<li><b>Hover Detail Card &amp; Threshold Colors</b>: Hover to inspect live details—including laptop charge/discharge wattage, remaining runtime, and battery health—with automatic threshold color warnings.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>Taskbar Media Player</h3>
<p>Sits on the taskbar to show what is playing, <b>automatically swapping sides with Taskbar Monitor</b> on the same display so the two never overlap. Can auto-hide when nothing is playing.</p>
<ul>
<li><b>Per-App Media Volume</b>: Hover to open the flyout and adjust the active media player's own volume without changing the system master volume.</li>
<li><b>Per-App Output Switching</b>: Route just the active player to headphones or speakers right from the card; it automatically restores the Windows default when the app closes.</li>
<li><b>Clean Long Titles &amp; Per-Side Offsets</b>: Truncates long track titles with ellipses before crowding the source app name; supports seekbar scrubbing, secondary taskbar docking, and symmetric left/right offset adjustment.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/taskbar-media.gif" width="100%" alt="Alcor Taskbar Media Player Smart Swap and Per-App Audio">
</td>
</tr>
</table>

<a id="hardware-recording-and-instant-replay"></a>
<a id="hdr-quick-screenshot"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/recording-replay.gif" width="100%" alt="Alcor Hardware Recording, 3s Countdown and Instant Replay">
</td>
<td width="48%" valign="middle">
<h3>Hardware Recording, Instant Replay &amp; Audio System</h3>
<p>Manual recording and background Instant Replay share a single GPU hardware encoder pipeline to keep CPU load low. Pause and resume manual recordings anytime, tune replay buffers from <code>15–600 s</code>, and mux MP4 files in the background.</p>
<ul>
<li><b>Clean Audio &amp; Bluetooth HFP Fix</b>: Captures microphones using the console role first so Bluetooth headsets stay in high-quality stereo instead of switching to HFP hands-free mode; smooth soft-limiting and low-latency drift correction eliminate clipping and A/V desync.</li>
<li><b>Dedicated Audio Controls &amp; Dual-Track MP4</b>: Expand the collapsible <b>Audio settings</b> card to pick system output and microphone devices, adjust live recording volume and mic gain on the fly (without changing Windows master volume), enable a lightweight local <b>Noise gate</b>, <b>Voice auto-ducking</b>, or <b>Dual independent AAC tracks</b> (separate system &amp; mic tracks in MP4).</li>
<li><b>Recording Mic Mute Hotkey &amp; Excluded HUD</b>: Bind a global hotkey to mute only the recording/replay microphone stream (never muting Windows' system mic) with a live mute icon inside the capture-excluded corner timer badge, plus a 3-second centered frameless countdown.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>HDR Quick Screenshot</h3>
<p>Uses no capture or GPU resources while idle—press the hotkey to capture the current screen as a lossless PNG.</p>
<ul>
<li><b>Natural Colors Under HDR</b>: Automatically maps Windows HDR screens into balanced standard colors instead of washed-out gray, or saves native HDR PNGs when needed for editing.</li>
<li><b>Ready to Paste &amp; Organized</b>: Optionally copies directly to the clipboard and sorts captures into folders by foreground app; click the toast to open the file location.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/hdr-screenshot.gif" width="100%" alt="Alcor HDR Quick Screenshot and Save Notification">
</td>
</tr>
</table>

<a id="window-pinning-and-opacity"></a>
<a id="process-rules-and-core-affinity"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/window-control.gif" width="100%" alt="Alcor Crosshair Window Picker, Pinning and Opacity Control">
</td>
<td width="48%" valign="middle">
<h3>Window Pinning &amp; Opacity Control</h3>
<p>Keep a reference window on top or make any guide semi-transparent by selecting it in Processes or dragging the top crosshair onto the target window.</p>
<ul>
<li><b>Pin &amp; Adjust Opacity</b>: Pin standard windows on top, tune opacity smoothly, and restore defaults in one click (subject to Windows privilege boundaries).</li>
<li><b>Ephemeral Details Drawer</b>: Even when the details pane is collapsed, crosshair picking opens it temporarily without altering your saved preference; the top overview bar can also be toggled off.</li>
<li><b>Safe Topmost &amp; Auto-Restore</b>: Pinned windows will not trap Alcor underneath; modified windows are automatically restored on exit or anytime via the tray menu.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>Process Search, CPU Core Map &amp; Per-App Controls</h3>
<p>Powerful process browsing, persistent rules, and per-app network/audio controls that apply automatically whenever programs launch.</p>
<ul>
<li><b>Structured Field Search &amp; Core Map</b>: Search with structured field suggestions and a <b>Featured</b> filter, view process user names, and open the visual <b>CPU Core Map</b> right from a process context menu to assign exact logical cores live.</li>
<li><b>Standalone Process Rules &amp; Hybrid Affinity</b>: Manage persistent priority, efficiency mode, and hybrid P-Core / E-Core / LP-E / custom core affinity rules in a dedicated <b>Process Rules</b> window and apply immediately to running apps.</li>
<li><b>Per-App Mute, Firewall Blocking &amp; Listening Filter</b>: Mute any app or create paired outbound + inbound Windows Firewall block rules from the context menu (with built-in core OS and Alcor protection), toggle 7 activity badges beside names, and filter <b>Connections</b> by <b>Listening only</b> or manage <b>Blocked apps</b>.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/process-rules.gif" width="100%" alt="Alcor Process Rules and Core Affinity">
</td>
</tr>
</table>

<a id="fault-and-stutter-diagnostics"></a>
<a id="ai-assistant-access-mcp"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/diagnostics.gif" width="100%" alt="Alcor Fault Trace, System Stutter Trace and Sanitized ZIP Export">
</td>
<td width="48%" valign="middle">
<h3>Diagnostics: Stutter Trace, Fault Capture, Sleep &amp; Battery Health</h3>
<p>Unified under the <b>System</b> tab with four on-demand views—Hardware Info, Fault Trace, Stutter Trace, and Sleep &amp; Wake—with zero background overhead while off.</p>
<ul>
<li><b>System-Wide Stutter Trace (with Spike Waveforms)</b>: Captures unresponsive foreground apps (≥ 2 s), GPU driver resets (<code>TDR 4101</code>), USB/Bluetooth disconnects, optional admin Deep Driver DPC spikes (<code>.sys</code> attribution), and manual marks with inline spike waveform charts; integrates per-frame Game Stutter tracing when Gaming Features is enabled.</li>
<li><b>Fault Trace &amp; Resource Leak Detection</b>: Keeps a rolling log of temperatures, power, and load, locks pre-reboot records with driver/BIOS change diffs, watches RAM/VRAM/handle/kernel pool leaks, and exports redacted ZIP bundles with AI analysis prompts.</li>
<li><b>Sleep &amp; Wake History + Battery Health Trends</b>: Reads Windows sleep/Modern Standby sessions, wake sources, and drain rates on demand; laptops get Overview/Details tabs under <b>Performance → Battery</b> with AC underpowered drain notices and long-term battery health charts.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>AI Assistant Access (MCP)</h3>
<p>Enable local MCP under <b>Settings → Permissions &amp; system</b> (using the unified collapsible card layout) so local AI assistants can read live hardware telemetry, process status, and stutter logs to assist with troubleshooting or monitor configuration.</p>
<ul>
<li><b>Granular Opt-In Permissions</b>: Read-only by default; component/media control and process-rule/game-list edits each require a separate opt-in toggle, while destructive actions like killing processes or stopping services stay unavailable.</li>
<li><b>Protected Core Processes</b>: Even when write toggles are enabled, core Windows system processes and Alcor itself remain strictly protected on the backend.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/mcp.gif" width="100%" alt="Alcor Two-Tier MCP Permissions and Protection">
</td>
</tr>
</table>

<a id="notifications-and-lock-keys"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/notifications.gif" width="100%" alt="Alcor Lock Keys and Collision-Free Notifications">
</td>
<td width="48%" valign="middle">
<h3>Unified Notifications, Lock Keys &amp; Threshold Alerts</h3>
<p>Lock-key indicators, recording/replay/screenshot notices, hardware alerts, and battery drain warnings share one lightweight Windows 11 frosted popup style that stays clear without stealing window focus.</p>
<ul>
<li><b>Clear Lock-Key Feedback</b>: Shows instant status for <b>Caps Lock, Num Lock, Scroll Lock, and Insert</b>—handy for keyboards without LED indicators.</li>
<li><b>Non-Overlapping Stacking</b>: Multiple simultaneous alerts stack vertically while updates on the same channel refresh in place.</li>
<li><b>Fullscreen Silence &amp; Decoupled Hardware Alerts</b>: Configure anchor, duration, and <b>Hide in fullscreen</b> per feature; <b>Components → Thresholds</b> uses the collapsible card standard and separates reading color thresholds from independent CPU/GPU overheat and high memory alerts.</li>
</ul>
</td>
</tr>
</table>

---

## Everyday Polish

<table>
<tr>
<td width="33.3%" valign="top"><b>Rail Hardware Models &amp; Clickable Status Bar</b><br>The <b>Performance</b> sidebar displays single-line hardware model names, and status bar readings jump directly to their device pages; includes NPU and next-gen sensor support.</td>
<td width="33.3%" valign="top"><b>Global Non-Blocking Hotkey Conflict Checks</b><br>Checks every hotkey across Alcor (show/hide, monitor, recording, mic mute, screenshot, stutter mark) for internal duplicates or external OS conflicts without blocking saves.</td>
<td width="33.3%" valign="top"><b>Unified Collapsible Cards &amp; Data Cleanup</b><br>Large composite cards stay neatly collapsed by default and auto-expand on search hits; scan and selectively clean replay, fault, and stutter caches in <code>data/</code> while preserving configs.</td>
</tr>
<tr>
<td width="33.3%" valign="top"><b>Laptop Battery Adaptation</b><br>Automatically adjusts sampling and animation cadence between AC and battery power, with options to pause Instant Replay or sleep FPS monitoring on battery and Windows 11 three-tier power mode fallback.</td>
<td width="33.3%" valign="top"><b>Full Windows Touch Parity</b><br>Complete touch support across the main window, tables, drag controls, taskbar widgets, standalone editors, and overlays—tap, long-press, scrolling, dragging, and crosshair picking match mouse behavior.</td>
<td width="33.3%" valign="top"><b>One-Click Config Backup</b><br>Export settings, thresholds, process rules, game lists, monitor presets, and UI preferences into one file to restore your setup quickly after a fresh install or PC switch.</td>
</tr>
<tr>
<td width="33.3%" valign="top"><b>Wi-Fi Link &amp; Memory Die Specs</b><br><b>Performance → Network</b> displays Wi-Fi signal strength, band/channel, generation, and negotiated link rates when on Wi-Fi; Memory details show die vendor and XMP/EXPO specs on readable systems.</td>
<td width="33.3%" valign="top"><b>Tiered Port Exposure Labels</b><br><b>Connections</b> clearly labels TCP listeners (<b>Exposed / Local only</b>) and fixed UDP ports, pairing cleanly with the <b>Listening only</b> filter to inspect open local services.</td>
<td width="33.3%" valign="top"><b>Exact On-Demand Hardware Polling</b><br>Desktop and taskbar monitors poll only the hardware sensors required by currently active cards, letting unused discrete GPUs and sensors enter low-power sleep.</td>
</tr>
</table>

---

## Requirements, Permissions &amp; Default Hotkeys

### Requirements &amp; Permission Scope

| Area | Details |
|---|---|
| **Platform** | Windows 10 / Windows 11 (64-bit `x86_64`), portable single-folder distribution—extract and run |
| **Hardware Recording &amp; Replay** | Requires a GPU and driver with hardware encoding support (NVIDIA NVENC, AMD AMF, or Intel QSV; excludes entry-level cards without an encoder block) |
| **Standard User Rights** | Desktop &amp; taskbar monitors and editors, no-injection FPS capture, recording/Instant Replay &amp; audio mixing, HDR screenshots, taskbar media &amp; per-app audio control, standard process/window control &amp; core affinity, standard fault/stutter tracing, sleep history &amp; battery health, read-only / opt-in MCP |
| **Optional Components / Admin** | Select CPU temperature &amp; package power sensors require the privileged service and **PawnIO**; extended frame-time / low-FPS metrics optionally use **RTSS**; per-app firewall blocking, controlling elevated windows, replacing Task Manager, and Deep Driver Trace require administrator rights |

### Default Hotkeys (all customizable or clearable in UI)

| Action | Default Hotkey | Notes |
|---|---|---|
| Show / Hide Desktop Monitor | <kbd>Ctrl</kbd> + <kbd>I</kbd> | Supports both **Toggle** and **Hold to peek** trigger modes |
| Cycle Desktop Monitor Style | `Unbound` | Optional; bind under Desktop Monitor Editor → **Window &amp; hotkeys** |
| Start / Stop Screen Recording | <kbd>Ctrl</kbd> + <kbd>F9</kbd> | Shows a 3-second centered transparent countdown by default; press again to cancel |
| Pause / Resume Recording | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F9</kbd> | Active while manual screen recording is running |
| Mute Recording Microphone | `Unbound` | Mutes only the recording/replay mic stream without changing Windows system mic state |
| Toggle Instant Replay | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F10</kbd> | Works alongside game auto-trigger and battery policies |
| Save Instant Replay Clip | <kbd>Ctrl</kbd> + <kbd>F10</kbd> | Muxes buffered footage to MP4 in the background |
| Quick Screenshot | <kbd>Ctrl</kbd> + <kbd>F11</kbd> | Saves lossless PNG with automatic HDR color mapping or native HDR |
| Mark Stutter / Mark Game Start | `Unbound` | Optional; bind under **System → Stutter Trace** (**Mark Game Start** shows when Gaming Features is enabled) |

---

## Download, Usage &amp; Uninstall

1. Download `Alcor-x64.zip` from [Releases](https://github.com/LunarRapids/Alcor/releases/latest), extract it to any writable folder, and run `alcor.exe` (supports in-app updates).
2. All settings, presets, caches, battery health logs, and trace records are stored in the adjacent `data/` directory.
3. To uninstall, run `uninstall-alcor.bat` in the app folder to stop processes and remove startup entries, privileged services, and Task Manager replacement. **Your `data/` folder, recorded videos, and screenshots are preserved by default**—delete `data/` manually if you want a full reset.

---

## Reference

<details>
<summary>Dark Theme Interface Preview (2×2 Static Gallery)</summary>
<br>
<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-minimal.png" width="420" alt="Alcor Dark Theme Minimal Strip Designer"><br>
<sub>Minimal Single-Row Strip Live Editor</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-replay.png" width="420" alt="Alcor Dark Theme Recording and Replay"><br>
<sub>Recording, Instant Replay &amp; Audio Settings</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-stutter.png" width="420" alt="Alcor Dark Theme System Stutter Trace"><br>
<sub>System Diagnostics &amp; Stutter Trace</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-mcp.png" width="420" alt="Alcor Dark Theme Two-Tier MCP"><br>
<sub>Two-Tier Opt-In MCP Permissions</sub>
</td>
</tr>
</table>
</details>

<details>
<summary>Advanced &amp; Developer Notes (Local Interfaces / Build from Source)</summary>
<br>

- **Local Telemetry Shared Memory**: Optional read-only shared memory interface (`Local\AlcorTelemetryV1`) under **Settings → Permissions &amp; system** for local integrations.
- **Local MCP Command**: Once enabled in settings, connect stdio MCP clients via `alcor.exe --mcp`.
- **Build from Source**: Requires Windows 10 / 11 x64, Rust 1.85+ (`stable-x86_64-pc-windows-msvc`), and Node.js.

```powershell
git clone https://github.com/LunarRapids/Alcor.git
cd Alcor
node scripts/build.mjs
```

The release executable is written to `target\release\alcor.exe`.

</details>

---

## Credits &amp; License

- Extended from the open-source [Argus](https://github.com/Ray-lea/Argus) project.
- Taskbar media flyout layout inspired by [FluentFlyout](https://github.com/unchihugo/FluentFlyout).
- Licensed under **GNU Affero General Public License v3.0 or later (AGPL-3.0-or-later)**. See [LICENSE](../LICENSE) and [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt).
