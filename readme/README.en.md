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

Built upon the open-source [Argus](https://github.com/Ray-lea/Argus) project, Alcor brings everyday Windows desktop and system utilities together in one lightweight native app: customizable desktop and taskbar hardware monitors, taskbar media playback and per-app audio control, on-demand hardware screen recording, Instant Replay, and HDR screenshots, lock-key indicators, window pinning and opacity control, process rules and core affinity, diagnostic recording for unexpected reboots or game stutters, and optional local AI assistant integration.

---

<a id="desktop-monitors"></a>
## Desktop Monitors: Three Styles, Frosted or Transparent

Alcor offers **Standard Mode**, **Minimal Grid**, and **Minimal Single-Row Strip** desktop overlays—switchable anytime in the editor or cycled via hotkey, supporting both **Toggle** and **Hold to peek** (`hold to show, release to hide`) triggers. Overlays stay on top with click-through enabled by default, and each style stores its own position, layout, frosted acrylic backdrop, and pure transparency independently.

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

- **Three-State Gaming Features Switch (Off by Default)**: Choose **Off / Show here only / Show everywhere** under **Settings → General &amp; appearance → Gaming features**. When off, FPS capture, RTSS polling, and game-only controls stay disabled and hidden for distraction-free everyday use; enabling it unlocks no-injection FPS telemetry, optional RTSS metrics, multi-GPU grouping, and automatic game preset switching.
- **Multi-GPU &amp; Presets**: Pick individual GPUs in Windows Task Manager order, save unlimited layout presets, and optionally switch presets automatically when a game launches.

---

<a id="visual-canvas-designer"></a>
## Visual Canvas Designer: Arrange Desktop Tiles Visually

All three desktop monitor styles are integrated into a standalone editor window that renders real local hardware values directly inside the canvas and updates the live overlay in real time. Grid modes snap and rearrange tiles automatically with corner resizing and column toggles; Single-Row Strip mode pairs a live horizontal preview with a vertical group list supporting drag reordering for groups and metrics, a divider toggle, and a standalone **Time** group.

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
<img src="../docs/images/taskbar-monitor.gif" width="100%" alt="Alcor Taskbar Hardware Monitor Live Editor and Hover Card">
</td>
<td width="48%" valign="middle">
<h3>Taskbar Hardware Monitor Enhancements</h3>
<p>Extends taskbar monitoring with laptop battery power flyouts, pure transparency, secondary taskbar docking, and live visual layout editing.</p>
<ul>
<li><b>Battery Power &amp; Health Flyout</b>: Displays live battery charge and wattage on laptops—hover to view remaining runtime and battery health, with compact two-line layout for non-curve metrics.</li>
<li><b>Pure Transparency &amp; Secondary Displays</b>: Dial backdrop opacity down to pure transparency, dock on primary or secondary taskbars, and drag directly on the taskbar to adjust offset.</li>
<li><b>Media Player Avoidance &amp; Multi-GPU Clarity</b>: Automatically takes opposite sides when paired with Taskbar Media Player, and clearly labels <code>GPU 0 / GPU 1</code> with drag reordering in the standalone editor.</li>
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
<li><b>Scrubbing, Secondary Taskbar &amp; Per-Side Offsets</b>: Scrub the progress bar directly in the flyout, dock on primary or secondary taskbars, and fine-tune left/right offsets independently.</li>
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
<img src="../docs/images/recording-replay.gif" width="100%" alt="Alcor Hardware Recording Audio Settings, 3s Countdown and Corner Badge">
</td>
<td width="48%" valign="middle">
<h3>Hardware Recording, Instant Replay &amp; Audio System</h3>
<p>Manual recording and background Instant Replay share a single GPU hardware encoder pipeline to keep CPU load low. Pause and resume manual recordings anytime, tune replay buffers from <code>15–600 s</code>, and mux MP4 files in the background.</p>
<ul>
<li><b>Clean Audio &amp; Bluetooth HFP Fix</b>: Captures microphones using the console role first so Bluetooth headsets stay in high-quality stereo instead of switching to HFP hands-free mode; smooth soft-limiting and low-latency drift correction eliminate clipping and A/V desync.</li>
<li><b>Dedicated Audio Controls &amp; Dual-Track MP4</b>: Expand <b>Audio settings</b> to pick system output and microphone devices, adjust live recording volume and mic gain on the fly (without changing Windows master volume), enable a lightweight local <b>Noise gate</b>, <b>Voice auto-ducking</b>, or <b>Dual independent AAC tracks</b>.</li>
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
<h3>Per-App Controls &amp; Hybrid Core Affinity</h3>
<p>Mute or firewall-block individual applications directly, and apply hybrid CPU core rules automatically whenever programs launch.</p>
<ul>
<li><b>Hybrid Core Assignment</b>: On processors with distinct core classes, assign Performance, Efficiency, Low-Power, or custom logical cores automatically on app launch.</li>
<li><b>Per-App Mute &amp; Firewall Blocking</b>: Mute any app or create paired outbound + inbound Windows Firewall block rules from the process context menu (with built-in core OS and Alcor protection plus active firewall-disabled detection).</li>
<li><b>Activity Badges &amp; Connection Filters</b>: Shows live audio and network status icons beside process names (7 independently toggleable badges); <b>Connections</b> supports a <b>Listening only</b> filter, tiered port exposure labels, and a centralized <b>Blocked apps</b> manager.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/process-rules.gif" width="100%" alt="Alcor Per-App Controls, Hybrid Core Affinity and Listening Filter">
</td>
</tr>
</table>

<a id="fault-and-stutter-diagnostics"></a>
<a id="ai-assistant-access-mcp"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/diagnostics.gif" width="100%" alt="Alcor Fault Trace, System Stutter Trace, Sleep History and ZIP Export">
</td>
<td width="48%" valign="middle">
<h3>Diagnostics: Stutter Trace, Fault Capture, Sleep &amp; Battery Health</h3>
<p>Brings Fault Trace, Stutter Trace, and Sleep History together under the <b>System</b> tab alongside long-term laptop battery health charts—all opt-in with zero overhead while off.</p>
<ul>
<li><b>System-Wide Stutter Trace (with Spike Waveforms)</b>: Captures unresponsive foreground apps (≥ 2 s), GPU driver resets (<code>TDR 4101</code>), USB/Bluetooth disconnects, optional admin Deep Driver DPC spikes (<code>.sys</code> attribution), and manual marks with inline spike waveform charts; integrates per-frame Game Stutter tracing when Gaming Features is enabled.</li>
<li><b>Fault Trace &amp; Resource Leak Detection</b>: Keeps a rolling log of temperatures, power, and load, locks pre-reboot records with driver/BIOS change diffs, watches RAM/VRAM/kernel memory leaks, and exports redacted ZIP bundles with AI analysis prompts.</li>
<li><b>Sleep History &amp; Battery Health Trends</b>: Reads Windows sleep/Modern Standby sessions, wake sources, and drain rates on demand; laptops get long-term battery health charts under <b>Performance → Battery → Details</b> plus a gentle AC underpowered drain notice.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>AI Assistant Access (MCP) Tiered Write Controls</h3>
<p>Enable local MCP under <b>Settings → Permissions &amp; system</b> with Alcor's opt-in two-tier write permissions and built-in system process safeguards.</p>
<ul>
<li><b>Two-Tier Opt-In Permissions</b>: Read-only by default; component/recording control and process-rule/game-list edits each require a separate opt-in toggle, while destructive actions like killing processes or stopping services stay unavailable.</li>
<li><b>Protected Core Processes</b>: Even when write toggles are enabled, core Windows system processes and Alcor itself remain strictly protected on the backend.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/mcp.gif" width="100%" alt="Alcor Gaming Features Switch and Two-Tier MCP Permissions">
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
<h3>Unified Notifications, Lock Keys &amp; Hardware Alerts</h3>
<p>Lock-key indicators, recording/replay/screenshot notices, hardware alerts, and battery drain warnings share one lightweight Windows 11 frosted popup style that stays clear without stealing window focus.</p>
<ul>
<li><b>Clear Lock-Key Feedback</b>: Shows instant status for <b>Caps Lock, Num Lock, Scroll Lock, and Insert</b>—handy for keyboards without LED indicators.</li>
<li><b>Non-Overlapping Stacking</b>: Multiple simultaneous alerts stack vertically while updates on the same channel refresh in place.</li>
<li><b>Fullscreen Silence &amp; Decoupled Hardware Alerts</b>: Configure anchor, duration, and <b>Hide in fullscreen</b> per feature; <b>Components → Thresholds</b> adds independent CPU/GPU overheat and high memory alerts.</li>
</ul>
</td>
</tr>
</table>

---

## Everyday Polish

<table>
<tr>
<td width="50%" valign="top"><b>Laptop Battery Adaptation</b><br>Automatically adjusts sampling and animation cadence between AC and battery power, supports automatic per-game power plan switching (with Windows 11 three-tier power mode fallback), and can pause Instant Replay, sleep FPS monitoring, or alert on high battery drain when unplugged.</td>
<td width="50%" valign="top"><b>Wi-Fi Link &amp; Memory Die Specs</b><br><b>Performance → Network</b> displays Wi-Fi signal strength, band/channel, generation, and negotiated link rates when on Wi-Fi; Memory details show die vendor and XMP/EXPO specs on readable systems.</td>
</tr>
<tr>
<td width="50%" valign="top"><b>On-Demand Storage Cleanup</b><br>Expand the storage card under <b>General &amp; appearance</b> to inspect how much space replay caches, fault logs, and stutter records use in <code>data/</code> and clean selectively without touching configs.</td>
<td width="50%" valign="top"><b>One-Click Config Backup</b><br>Export settings, thresholds, process rules, game lists, monitor presets, and UI preferences into one file to restore your setup quickly after a fresh install or PC switch.</td>
</tr>
</table>

---

## Requirements, Permissions &amp; Default Hotkeys

### Requirements &amp; Permission Scope

| Area | Details |
|---|---|
| **Platform** | Windows 10 / Windows 11 (64-bit `x86_64`), portable single-folder distribution—extract and run |
| **Hardware Recording &amp; Replay** | Requires a GPU and driver with hardware encoding support (NVIDIA NVENC, AMD AMF, or Intel QSV; excludes entry-level cards without an encoder block) |
| **Standard User Rights** | Desktop &amp; taskbar monitors, no-injection FPS capture, recording/Instant Replay &amp; audio mixing, HDR screenshots, taskbar media &amp; per-app audio control, standard process/window control, standard fault/stutter tracing, sleep history &amp; battery health, read-only / opt-in MCP |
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
<sub>Minimal Single-Row Strip Live Canvas</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-replay.png" width="420" alt="Alcor Dark Theme Recording Audio Settings"><br>
<sub>Recording Audio Settings (Noise Gate, Voice Ducking &amp; Dual Tracks)</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-stutter.png" width="420" alt="Alcor Dark Theme System Stutter Trace"><br>
<sub>System Diagnostics &amp; Stutter Trace</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-mcp.png" width="420" alt="Alcor Dark Theme Two-Tier MCP"><br>
<sub>Two-Tier Opt-In MCP Write Permissions</sub>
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
