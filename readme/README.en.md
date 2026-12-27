<div align="center">

<img src="../resources/logo.svg" width="100" height="100" alt="Alcor Logo">

# Alcor

![Version](https://img.shields.io/badge/Version-v1.1.1-009498)
![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/Native-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/License-AGPL--3.0-A42E2B)

[简体中文](../README.md) | **English** | [Changelog](../changelog/en-US.md) | [Download Latest](https://github.com/LunarRapids/Alcor/releases/latest)

</div>

<br>

Built upon the open-source [Argus](https://github.com/Ray-lea/Argus) project, Alcor brings everyday Windows desktop and system utilities together in one lightweight native app: customizable desktop and taskbar hardware monitors, taskbar media playback and per-app audio control, on-demand hardware screen recording, Instant Replay, and HDR screenshots, lock-key indicators, window pinning and opacity control, process rules and core affinity, diagnostic recording for unexpected reboots or game stutters, and optional local AI assistant integration.

---

<a id="desktop-monitors"></a>
## Desktop Monitors: Three Styles, Frosted or Transparent

Alcor offers **Standard Grid**, **Minimal Grid**, and **Minimal Single-Row Strip** desktop overlays. They stay on top with click-through enabled by default so they do not interfere with work or gameplay. Unlock from the top card whenever you want to reposition them; each style saves its own coordinates, layout, and opacity independently, and switches cleanly between frosted acrylic and pure transparency.

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-standard.gif" width="100%" alt="Alcor Standard Grid Desktop Monitor"><br>
<b>Standard Grid</b><br>
<sub>Labels and live curves with full detail</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-minimal-grid.gif" width="100%" alt="Alcor Minimal Grid Desktop Monitor"><br>
<b>Minimal Grid</b><br>
<sub>Icons and readings only, compact and tidy</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-minimal-strip.gif" width="100%" alt="Alcor Minimal Single-Row Strip Desktop Monitor"><br>
<b>Minimal Single-Row Strip</b><br>
<sub>Slim horizontal bar that hugs the screen edge</sub>
</td>
</tr>
</table>

- **No-Injection FPS Monitoring**: Uses Windows' built-in frame telemetry without injecting DLLs into game processes. Optionally connects to RTSS if you also want frame-time curves, low-percentile FPS, or graphics API details.
- **Multi-GPU & Presets**: Pick individual GPUs in the same order as Task Manager, save multiple layout presets, and optionally switch presets automatically when a game launches.

---

<a id="visual-canvas-designer"></a>
## Visual Canvas Designer: Arrange Every Tile Visually

All three desktop monitor styles come with a visual editor. In grid modes, dragged tiles snap and rearrange automatically while the bottom-right handle resizes tiles and column counts. In Single-Row Strip mode, click any hardware group in the live top preview to toggle and reorder its metrics on the right.

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/designer-standard.gif" width="100%" alt="Alcor Standard Grid Canvas Designer"><br>
<b>Standard Grid Designer</b><br>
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
<sub>Click a group above to configure metrics on the right</sub>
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
<p>Embeds directly into the Windows taskbar with <b>Labels, Curves, Capsules, and Large Figures</b> styles. Non-curve metrics like uptime and battery remaining automatically stack into compact two-line tiles to save space.</p>
<ul>
<li><b>Adjustable Background Opacity</b>: Dial the backdrop down to full transparency while keeping readings crisp and legible.</li>
<li><b>Hover Detail Card</b>: Hover to open a detail card showing live charge/discharge wattage, remaining battery time, and battery health on laptops.</li>
<li><b>Secondary Displays &amp; Threshold Alerts</b>: Dock on either the primary or a secondary taskbar, with automatic color alerts when temperatures or load rise past your thresholds.</li>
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
<li><b>Clean Long Titles</b>: Truncates long track titles with ellipses before crowding the source app name; supports seekbar scrubbing and secondary taskbar docking.</li>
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
<h3>Hardware Recording &amp; Instant Replay</h3>
<p>Manual recording and background Instant Replay share a single GPU hardware encoder pipeline to keep CPU overhead low. Pause and resume manual recordings at any time without interrupting Instant Replay.</p>
<ul>
<li><b>3-Second Centered Transparent Countdown</b>: Displays a clean, frameless centered countdown that adapts to system Light/Dark mode and is excluded from the recorded video; press the hotkey again to cancel.</li>
<li><b>Capture-Excluded Corner Badge</b>: Shows live recording duration and pause state in the corner for you, without appearing in the final video.</li>
<li><b>Background MP4 Export</b>: Pick common frame rates and custom or recommended bitrates; saved clips are muxed in the background to minimize foreground interruption.</li>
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
<p>Need to keep a reference window on top or make a guide semi-transparent in the corner? Select it from Processes or drag the top crosshair onto any target window.</p>
<ul>
<li><b>Pin &amp; Adjust Opacity</b>: Pin most standard windows on top, adjust opacity smoothly, and restore defaults in one click (subject to Windows privilege boundaries).</li>
<li><b>Ephemeral Details Drawer</b>: Even if you keep the details pane closed, crosshair picking opens it temporarily without changing your saved preference; the top overview bar can also be toggled off.</li>
<li><b>Safe Topmost &amp; Auto-Restore</b>: Pinned windows will not trap Alcor underneath; modified windows are automatically restored on exit or anytime via the tray menu.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>Process Rules &amp; Core Affinity</h3>
<p>Configure priority, efficiency mode, and CPU core affinity once per app so Alcor applies them automatically whenever those programs launch.</p>
<ul>
<li><b>Hybrid Core Presets</b>: On processors that report distinct core classes (such as Intel hybrid CPUs and heterogeneous AMD chips), assign Performance, Efficiency, or Low-Power cores directly.</li>
<li><b>Custom Core Selection</b>: On any CPU, expand the core list to pick exact logical cores manually (useful for multi-CCD / X3D setups) and optionally apply right away to already-running processes.</li>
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
<img src="../docs/images/diagnostics.gif" width="100%" alt="Alcor Fault Trace, Game Stutter Trace and Sanitized ZIP Export">
</td>
<td width="48%" valign="middle">
<h3>Fault Trace, Game Stutter Trace &amp; Resource Leak Detection</h3>
<p>When unexpected black-screen reboots or recurring game stutters happen, enable background tracing under the System tab to capture context and export a diagnostic bundle that helps narrow down the cause.</p>
<ul>
<li><b>Pre-Crash Context Capture</b>: Keeps a rolling log of temperatures, power, and load, locks pre-reboot records after an unexpected restart, compares recent driver/system/BIOS changes, and gathers related system error logs.</li>
<li><b>Stutter Snapshots &amp; Driver Tracing</b>: Tracks game frame times in memory and saves snapshots around noticeable drops; for deeper investigation, optionally run admin <b>Deep Driver Trace</b> to summarize high-latency <code>.sys</code> drivers.</li>
<li><b>Leak Monitoring &amp; Redacted Exports</b>: Watches for sustained growth in process RAM, VRAM, and kernel memory; exported ZIP bundles redact local paths and include ready-to-use AI analysis prompts.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>AI Assistant Access (MCP)</h3>
<p>Enable local MCP under <b>Settings → Permissions &amp; system</b> so local AI assistants can read live hardware telemetry, process status, and stutter logs to assist with troubleshooting or layout tweaks.</p>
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
<h3>Unified Notifications &amp; Lock Key Prompts</h3>
<p>Lock-key indicators, recording/replay/screenshot notices, and battery drain alerts share one lightweight Windows 11 frosted popup style that stays clear without stealing window focus.</p>
<ul>
<li><b>Clear Lock-Key Feedback</b>: Shows instant status for <b>Caps Lock, Num Lock, Scroll Lock, and Insert</b>—handy for keyboards without LED indicators.</li>
<li><b>Non-Overlapping Stacking</b>: Multiple simultaneous alerts stack vertically while updates on the same channel refresh in place.</li>
<li><b>Customizable Anchor &amp; Duration</b>: Configure screen position and stay duration per feature, with automatic click-through quiet mode in fullscreen games.</li>
</ul>
</td>
</tr>
</table>

---

## Everyday Polish

<table>
<tr>
<td width="33.3%" valign="top"><b>Laptop Battery Adaptation</b><br>Automatically adjusts sampling and animation cadence between AC and battery power, with options to pause Instant Replay or sleep FPS monitoring on battery; desktop PCs hide battery-only controls.</td>
<td width="33.3%" valign="top"><b>On-Demand Storage Cleanup</b><br>Expand the storage card under <b>General &amp; appearance</b> to inspect how much space replay caches, fault logs, and stutter records use in <code>data/</code> and clean selectively without touching configs.</td>
<td width="33.3%" valign="top"><b>One-Click Config Backup</b><br>Export settings, thresholds, process rules, game lists, monitor presets, and UI preferences into one file to restore your setup quickly after a fresh install or PC switch.</td>
</tr>
</table>

---

## Requirements, Permissions &amp; Default Hotkeys

### Requirements &amp; Permission Scope

| Area | Details |
|---|---|
| **Platform** | Windows 10 / Windows 11 (64-bit `x86_64`), portable single-folder distribution—extract and run |
| **Hardware Recording &amp; Replay** | Requires a GPU and driver with hardware encoding support (NVIDIA NVENC, AMD AMF, or Intel QSV; excludes entry-level cards without an encoder block) |
| **Standard User Rights** | Desktop &amp; taskbar monitors, no-injection FPS capture, recording &amp; Instant Replay, HDR screenshots, taskbar media &amp; per-app audio control, standard process/window control, standard fault/stutter tracing, read-only / opt-in MCP |
| **Optional Components / Admin** | Select CPU temperature &amp; package power sensors require the privileged service and **PawnIO**; extended frame-time / low-FPS metrics optionally use **RTSS**; controlling elevated windows, replacing Task Manager, and Deep Driver Trace require administrator rights |

### Default Hotkeys (all customizable or clearable in UI)

| Action | Default Hotkey | Notes |
|---|---|---|
| Show / Hide Desktop Monitor | <kbd>Ctrl</kbd> + <kbd>I</kbd> | Toggles desktop overlay visibility globally |
| Start / Stop Screen Recording | <kbd>Ctrl</kbd> + <kbd>F9</kbd> | Shows a 3-second centered transparent countdown by default; press again to cancel |
| Pause / Resume Recording | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F9</kbd> | Active while manual screen recording is running |
| Toggle Instant Replay | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F10</kbd> | Works alongside game auto-trigger and battery policies |
| Save Instant Replay Clip | <kbd>Ctrl</kbd> + <kbd>F10</kbd> | Muxes buffered footage to MP4 in the background |
| Quick Screenshot | <kbd>Ctrl</kbd> + <kbd>F11</kbd> | Saves lossless PNG with automatic HDR color mapping or native HDR |
| Mark Stutter / Mark Game Start | `Unbound` | Optional; bind under **System → Game Stutter Trace** |

---

## Download, Usage &amp; Uninstall

1. Download `Alcor-x64.zip` from [Releases](https://github.com/LunarRapids/Alcor/releases/latest), extract it to any writable folder, and run `alcor.exe` (supports in-app updates).
2. All settings, presets, caches, and trace logs are stored in the adjacent `data/` directory.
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
<sub>Recording &amp; Instant Replay Settings</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-stutter.png" width="420" alt="Alcor Dark Theme Game Stutter Trace"><br>
<sub>System Sidebar &amp; Game Stutter Trace</sub>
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
