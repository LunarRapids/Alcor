<div align="center">

<img src="../resources/logo.svg" width="100" height="100" alt="Alcor Logo">

# Alcor

![Version](https://img.shields.io/badge/Version-v1.1.0-009498)
![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/Native-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/License-AGPL--3.0-A42E2B)

[简体中文](../README.md) | **English** | [Changelog](../changelog/en-US.md) | [Download Latest](https://github.com/LunarRapids/Alcor/releases/latest)

</div>

<br>

Built upon the open-source [Argus](https://github.com/Ray-lea/Argus) project, Alcor packs everyday Windows desktop utilities into one lightweight native app: freely arrange desktop and taskbar hardware monitors, control taskbar music playback and per-app audio, capture hardware-accelerated screen recordings, Instant Replay clips, and HDR screenshots, see crisp lock-key notifications, pin any window with adjustable opacity, assign CPU cores and priorities automatically, preserve full crash or game-stutter diagnostics, and optionally connect local AI assistants via MCP.

<p align="center">
  <a href="#desktop-monitors">Desktop Monitors</a> |
  <a href="#visual-canvas-designer">Canvas Designer</a> |
  <a href="#taskbar-hardware-monitor">Taskbar Monitor</a> |
  <a href="#taskbar-media-player">Media Player</a> |
  <a href="#hardware-recording-and-instant-replay">Recording &amp; Replay</a> |
  <a href="#hdr-quick-screenshot">HDR Screenshot</a> |
  <a href="#window-pinning-and-opacity">Window Control</a> |
  <a href="#process-rules-and-core-affinity">Core Affinity</a> |
  <a href="#fault-and-stutter-diagnostics">Diagnostics</a> |
  <a href="#ai-assistant-access-mcp">AI MCP</a> |
  <a href="#notifications-and-lock-keys">Notifications</a>
</p>

---

<a id="desktop-monitors"></a>
## Desktop Monitors: Three Styles, Frosted or Pure Transparent

Tired of bulky overlays that get in your way? Alcor gives you **Standard Grid**, **Minimal Grid**, and **Minimal Single-Row Strip** desktop monitors—always on top and click-through by default so you never misclick mid-game or while working. Unlock at the top whenever you want to move them; each style remembers its own spot, layout, and opacity independently, and flips effortlessly between **Acrylic** and **Pure Transparent**.

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-standard.gif" width="100%" alt="Alcor Standard Grid Desktop Monitor"><br>
<b>Standard Grid</b><br>
<sub>Full labels and live curves at a glance</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-minimal-grid.gif" width="100%" alt="Alcor Minimal Grid Desktop Monitor"><br>
<b>Minimal Grid</b><br>
<sub>Just crisp icons and numbers—compact and clean</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/hud-minimal-strip.gif" width="100%" alt="Alcor Minimal Single-Row Strip Desktop Monitor"><br>
<b>Minimal Single-Row Strip</b><br>
<sub>A slim edge-hugging bar that stays out of your view</sub>
</td>
</tr>
</table>

- **Zero-Injection FPS**: Built-in native ETW plays nicely with anti-cheat systems; hook up RTSS anytime if you also want frametime, low-percentile drops, and graphics API readouts.
- **Multi-GPU & Unlimited Presets**: Pick metrics independently per GPU in Task Manager order, save as many presets as you like, and swap automatically when launching games.

---

<a id="visual-canvas-designer"></a>
## Visual Canvas Designer: Arrange Every Block Like Lego

Every desktop style comes with its own visual canvas—just drag what you want right where you want it. In grid mode, cards snap cleanly out of each other's way, resize from the corner, and adapt to any column count; in single-row strip mode, simply click any hardware group in the live preview above and tick or reorder metrics on the right.

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/designer-standard.gif" width="100%" alt="Alcor Standard Grid Canvas Designer"><br>
<b>Standard Grid Designer</b><br>
<sub>Drag, snap cleanly, and resize from the corner</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/designer-minimal-grid.gif" width="100%" alt="Alcor Minimal Grid Canvas Designer"><br>
<b>Minimal Grid Designer</b><br>
<sub>Place compact tiles freely and switch columns</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="../docs/images/designer-minimal-strip.gif" width="100%" alt="Alcor Minimal Strip Live Preview Editor"><br>
<b>Minimal Strip Editor</b><br>
<sub>Click the live strip above, customize on the right</sub>
</td>
</tr>
</table>

---

<a id="taskbar-hardware-monitor"></a>
<a id="taskbar-media-player"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/taskbar-monitor.gif" width="100%" alt="Alcor Taskbar Hardware Monitor styles, background opacity, and hover flyout">
</td>
<td width="48%" valign="middle">
<h3>Taskbar Hardware Monitor</h3>
<p>Sits right inside your Windows taskbar with four clean looks—<b>Labels, Curves, Capsules, and Figures</b>. Non-curve stats like uptime and battery remaining automatically stack into tidy two-line tiles.</p>
<ul>
<li><b>Fade the Backdrop, Not the Numbers</b>: Dial the background all the way down to transparent while keeping every digit sharp.</li>
<li><b>Hover for the Full Picture</b>: Hover over the taskbar to pop open a frosted flyout with live laptop charge/discharge wattage, remaining battery time, and health.</li>
<li><b>Any Display, Smart Color Alerts</b>: Dock on your primary or secondary taskbar and let high temps or heavy load light up automatically.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>Taskbar Media Player</h3>
<p>Lives right on your taskbar too—always <b>staying on the opposite side of the hardware monitor and swapping sides cleanly without ever colliding</b>, hiding automatically when nothing is playing.</p>
<ul>
<li><b>Control Just the Music App's Volume</b>: Hover to open the media card and scroll or drag to adjust that player's own volume without touching Windows master volume.</li>
<li><b>Route One App to Headphones or Speakers</b>: Switch just the active player to another output device right from the flyout—when the player closes, it resets back to default automatically.</li>
<li><b>Effortless Playback Controls</b>: Long song titles trim cleanly with ellipsis so the app badge never gets clipped, plus seekbar scrubbing and secondary display docking.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/taskbar-media.gif" width="100%" alt="Alcor Taskbar Media Player side swapping, per-app volume, and output device switching">
</td>
</tr>
</table>

<a id="hardware-recording-and-instant-replay"></a>
<a id="hdr-quick-screenshot"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/recording-replay.gif" width="100%" alt="Alcor hardware recording 3-second transparent countdown, anti-capture timer badge, and Instant Replay">
</td>
<td width="48%" valign="middle">
<h3>Hardware Recording &amp; Instant Replay</h3>
<p>Manual screen recording and background Instant Replay share one GPU hardware encoder—smooth on your CPU, and you can pause or resume recordings anytime without breaking replay buffering.</p>
<ul>
<li><b>Clean 3-Second Transparent Countdown</b>: Counts down right in the center with no opaque box, adapts to Windows Light/Dark mode, stays invisible in the final video, and cancels instantly if you press the hotkey again.</li>
<li><b>Eyes-Only Corner Timer</b>: Shows recording time and pause status to you, while staying completely hidden from the captured video.</li>
<li><b>Smooth Controls &amp; Lag-Free Saves</b>: Pick standard FPS tiers, slide bitrate smoothly (or apply the recommended value in one click), and save Instant Replay MP4s asynchronously in the background.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>HDR Quick Screenshot</h3>
<p>Sits quietly with zero background overhead—hit your shortcut anytime to grab a lossless PNG of your screen.</p>
<ul>
<li><b>No More Washed-Out HDR Screenshots</b>: Automatically tone-maps Windows HDR into vivid, natural colors ready to share—or keep native HDR PNGs whenever you want full editing headroom.</li>
<li><b>Paste &amp; Share Immediately</b>: Optionally copy straight to your clipboard, sort files automatically into per-app folders, and click the toast to jump right to the file.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/hdr-screenshot.gif" width="100%" alt="Alcor Ctrl+F11 HDR quick screenshot tone-mapping comparison and notification">
</td>
</tr>
</table>

<a id="window-pinning-and-opacity"></a>
<a id="process-rules-and-core-affinity"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/window-control.gif" width="100%" alt="Alcor crosshair window picker, temporary details drawer, window pinning, and live opacity slider">
</td>
<td width="48%" valign="middle">
<h3>Window Pinning &amp; Opacity Control</h3>
<p>Want a reference note pinned on top, or a game guide floating semi-transparent in the corner? Pick a process or drag the top crosshair straight onto any window.</p>
<ul>
<li><b>Pin &amp; Adjust Opacity Smoothly</b>: Pin on top, slide opacity smoothly with zero stutter, or reset back to normal in one click.</li>
<li><b>Quick Peek Without Messing Up Your Layout</b>: Picking a window with the crosshair pops open the details drawer temporarily and keeps your collapsed preference intact once closed; toggle the top vitals strip anytime.</li>
<li><b>Safe &amp; Auto-Restoring</b>: Pinned windows never trap Alcor underneath, and everything resets automatically when you exit or hit restore from the tray.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>Process Rules &amp; Hybrid Core Affinity</h3>
<p>Set up rules for your favorite games and apps once—every time they launch, Alcor automatically applies their priority, Efficiency Mode, and CPU core affinity.</p>
<ul>
<li><b>Built for Hybrid &amp; Multi-CCD CPUs</b>: Works seamlessly with <b>Intel hybrid P/E/LP-E cores</b> and <b>AMD Ryzen multi-CCD / X3D / heterogeneous cores</b>—keep games on performance cores and send browsers or background tools to efficiency cores.</li>
<li><b>Custom Logical Cores &amp; Instant Apply</b>: Beyond one-click P/E presets, open the custom core picker right inside any rule to toggle individual logical threads and apply immediately to running processes.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/process-rules.gif" width="100%" alt="Alcor process automation rules, Efficiency Mode, and hybrid CPU core affinity">
</td>
</tr>
</table>

<a id="fault-and-stutter-diagnostics"></a>
<a id="ai-assistant-access-mcp"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/diagnostics.gif" width="100%" alt="Alcor Fault Trace, Game Stutter Trace, Deep Driver Trace, and desensitized diagnostic ZIP export">
</td>
<td width="48%" valign="middle">
<h3>Fault Trace, Game Stutter Trace &amp; Leak Detection</h3>
<p>Hit by a sudden BSOD or mysterious game hitches every few minutes? Turn on tracing under <b>System</b> to quietly keep context in the background and export a ready-to-inspect ZIP pack in one click.</p>
<ul>
<li><b>Preserve Crash Evidence</b>: Automatically locks pre-reboot temps, power, and load after an unexpected restart, compares driver/BIOS changes between boots, and bundles crash dumps and Windows error logs.</li>
<li><b>Track Down Game Stutters</b>: Watches frametimes in RAM and snapshots spikes automatically; when you need deeper proof, turn on admin <b>Deep Driver Trace</b> to pinpoint the exact <code>.sys</code> driver causing DPC/ISR latency spikes.</li>
<li><b>Spot Slow Memory Leaks</b>: Watches handles, RAM, VRAM, and kernel nonpaged pool growth (with on-demand Top 5 driver pool tags)—every exported ZIP redacts personal paths and includes a ready-to-paste AI prompt.</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>AI Assistant Access (MCP)</h3>
<p>Turn on <code>alcor --mcp</code> under <b>Settings → Privileges &amp; System</b> so your local AI assistant can read live hardware stats, process info, and trace logs to help troubleshoot or tweak layouts.</p>
<ul>
<li><b>You Decide What It Can Touch</b>: Separate opt-in switches for <b>Allow component &amp; media controls</b> and <b>Allow process rules &amp; game lists</b>—read-only by default, with no dangerous kill-process or stop-service endpoints exposed.</li>
<li><b>Core Processes Stay Locked Down</b>: Even when toggles are enabled, critical Windows system processes and Alcor itself stay hardcoded off-limits in the backend.</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/mcp.gif" width="100%" alt="Alcor MCP two-tier permissions and live local AI assistant demo with core process protection">
</td>
</tr>
</table>

<a id="notifications-and-lock-keys"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="../docs/images/notifications.gif" width="100%" alt="Alcor lock-key flyouts and collision-free vertically stacked Acrylic notifications">
</td>
<td width="48%" valign="middle">
<h3>Unified System Notifications &amp; Lock-Key Flyouts</h3>
<p>Lock-key indicators plus recording, replay, screenshot, and high-drain alerts all share one crisp, focus-free Windows 11 Acrylic toast system.</p>
<ul>
<li><b>Instant Lock-Key Cues</b>: Toggle <b>Caps Lock, Num Lock, Scroll Lock, or Insert</b> to see a clean padlock flyout without ever stealing focus from games or typing.</li>
<li><b>Never Overlapping</b>: Multiple alerts at the same anchor stack neatly one under another, while repeat updates refresh in place.</li>
<li><b>Pick Your Spot &amp; Timing</b>: Customize screen anchor and duration per feature, with automatic click-through quiet mode over fullscreen games.</li>
</ul>
</td>
</tr>
</table>

---

## More Handy Details

<table>
<tr>
<td width="33.3%" valign="top"><b>Smarter Laptop Battery Life</b><br>Automatically adjusts refresh pace on AC vs. battery, can pause Instant Replay or sleep FPS tracking on battery, and hides battery options cleanly on desktops.</td>
<td width="33.3%" valign="top"><b>One-Click Local Space Cleaner</b><br>Expand under <b>General &amp; Appearance</b> to scan how much space replay cache, fault logs, and stutter traces take inside <code>data/</code> and clear items individually.</td>
<td width="33.3%" valign="top"><b>Back Up Everything in Seconds</b><br>Bundle all settings, thresholds, process rules, game lists, desktop monitor presets, and UI preferences into one file for painless reinstalls or new PCs.</td>
</tr>
</table>

---

## Technical Specifications & Compatibility

| Category | Supported Scope & Specifications | Privileges & Notes |
|---|---|---|
| **OS & Architecture** | Windows 10 (1903+) / Windows 11, 64-bit (`x86_64`) only | Portable single-executable deployment; no external runtime required |
| **Desktop & Taskbar Monitors** | CPU, multi-GPU (in Task Manager order), RAM, Disk, Network, Battery wattage & runtime; Standard Grid, Minimal Grid, Minimal Strip; Taskbar Labels, Curves, Capsules, Figures | Standard user supported; select kernel temperature/package-power sensors require the optional privileged service; desktop overlays remain always-on-top |
| **Game FPS Engine** | Native zero-injection ETW; optional RTSS shared-memory reader for frametime, 0.1% Low, and graphics API | Standard user supported; zero DLL injection or game hooking |
| **Hardware Recording & Replay** | **NVIDIA NVENC**: GTX 10/16, RTX 20/30/40/50 (H.264/HEVC; AV1 on RTX 40/50; excludes encoderless GT 1030/MX)<br>**AMD AMF**: Radeon RX 5000/6000/7000/9000 & RDNA iGPUs (H.264/HEVC; AV1 on RX 7000/9000; excludes encoderless RX 6400/6500 XT)<br>**Intel QSV**: 11th-Gen+ Core iGPUs, Arc A/B series (H.264/HEVC; AV1 on Arc & Core Ultra) | Requires GPU drivers with hardware encoding; supports WASAPI loopback system audio, mic mix, display picker, 3s transparent countdown, anti-capture badge, and pause/resume |
| **Quick Screenshot** | Lossless PNG, native 16-bit HDR PNG (with cICP metadata) and automatic SDR tone-mapping, clipboard copy, per-app folder archive | Zero idle background polling; single-frame capture on hotkey only |
| **Taskbar Media & Audio** | Windows SMTC playback control, secondary display docking, smart opposite-side placement, per-app media volume, and per-app audio output routing | Core Audio queried only while the flyout is open; per-app output routes reset automatically on app/Alcor exit |
| **Window Control & Process Rules** | Topmost pinning, 20%–100% live opacity, 3-layer anti-deadlock; Intel 12th-Gen+ hybrid & AMD multi-CCD/X3D affinity, custom logical cores, priority, and Efficiency Mode | Standard privileges for same-privilege targets; Administrator required for elevated targets |
| **Fault, Stutter & Leak Diagnostics** | Circular hardware sampling, abnormal-reboot incident lock, boot config diff, RAM frametime ring, handle/RAM/VRAM/nonpaged-pool (Top 5 driver pool tags) leak detection, redacted ZIP export | Standard features run without elevation; Deep Driver Trace (kernel DPC/ISR `.sys` attribution) requires Administrator |
| **Local Telemetry & MCP** | Read-only shared memory (`Local\AlcorTelemetryV1`); local `alcor --mcp` protocol with read-only diagnostics and two-tier opt-in controls | Disabled by default; backend hardcodes protection for Windows core processes and Alcor itself |

### Default Global Hotkeys (All Customizable or Clearable)

| Action | Default Shortcut | Notes |
|---|---|---|
| Toggle Desktop Monitor | <kbd>Ctrl</kbd> + <kbd>I</kbd> | Show or hide desktop overlays globally |
| Start / Stop Screen Recording | <kbd>Ctrl</kbd> + <kbd>F9</kbd> | Uses 3s transparent centered countdown by default; press again to cancel |
| Pause / Resume Recording | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F9</kbd> | Active only during manual screen recording |
| Toggle Instant Replay | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F10</kbd> | Works alongside per-game auto-toggle and battery policies |
| Save Instant Replay Clip | <kbd>Ctrl</kbd> + <kbd>F10</kbd> | Fully asynchronous background MP4 muxing |
| Quick Screenshot | <kbd>Ctrl</kbd> + <kbd>F11</kbd> | Lossless PNG with auto SDR tone-mapping or native 16-bit HDR |
| Mark Stutter / Mark Game Entered | `Unbound` | Left blank by default; bind under **System → Game Stutter Trace** |

### Factory Default Parameters

| Module | Factory Defaults |
|---|---|
| **Desktop Monitors** | Always-on-top & click-through locked by default; `12`-column initial canvas (expandable up to `32` columns); independent saved positions & opacity per layout |
| **Recording & Instant Replay** | Off by default; `60 FPS`, native resolution, auto bitrate, system audio on, mic off, 3s transparent centered countdown & top-right anti-capture badge on; Replay buffer `300 s`, `1024 MB` RAM budget, `3 s` disk segments |
| **Quick Screenshot** | Auto SDR tone-mapping enabled (lossless PNG), single-frame on-demand capture |
| **Window Control** | Live opacity range `20%–100%`; modified windows auto-restore on exit |
| **Notifications & Lock Keys** | `2.0 s` default toast duration at top-center; lock-key flyout at bottom-center |
| **Fault & Game Stutter Trace** | Off by default; Fault Trace `2 s` sampling interval & `128 MB` rolling cap; Stutter Trace `80 ms` trigger threshold & `30 min` Deep Driver Trace cap |
| **MCP & Local Telemetry** | Disabled by default; MCP starts read-only with both write-permission switches off |

---

## Portable Layout & Cleanup

Download the portable archive from [Releases](https://github.com/LunarRapids/Alcor/releases/latest), extract to any writable folder, and run `alcor.exe`. All settings, caches, and traces stay inside the adjacent `data/` directory.

```text
Alcor-x64/
├── alcor.exe               # Main executable (supports in-app updates)
├── uninstall-alcor.bat     # Full cleanup script (startup, service, Task Manager replacement, ETW, local data)
└── data/
    ├── settings.json       # Settings, presets, process rules, and game lists
    ├── preferences.json    # Column widths, sort state, and UI preferences
    ├── cache/              # Instant Replay disk segments and staging temp files
    ├── fault-trace/        # Fault Trace rings, heartbeats, config diffs, and locked incidents
    └── stutter-trace/      # Per-game stutter events and Deep Driver Trace records
```

---

## Quick Reference

<details>
<summary>Dark Theme Interface Preview (2×2 Static Captures)</summary>
<br>
<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-minimal.png" width="420" alt="Alcor Dark Theme Minimal Strip Designer"><br>
<sub>Minimal Mode Single-Row Strip Designer</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-replay.png" width="420" alt="Alcor Dark Theme Recording & Replay"><br>
<sub>Recording &amp; Replay with 3s Countdown &amp; Continuous Bitrate</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-stutter.png" width="420" alt="Alcor Dark Theme Game Stutter Trace"><br>
<sub>Unified System Sidebar &amp; Game Stutter Trace</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/dark-preview-mcp.png" width="420" alt="Alcor Dark Theme AI Assistant Access MCP"><br>
<sub>Privileges &amp; System Two-Tier MCP Permissions</sub>
</td>
</tr>
</table>
</details>

<details>
<summary>Build from Source</summary>
<br>

Requirements: Windows 10/11 x64, Rust 1.85+ (`stable-x86_64-pc-windows-msvc`), and Node.js.

```powershell
git clone https://github.com/LunarRapids/Alcor.git
cd Alcor
node scripts/build.mjs
```

The release binary is written to `target\release\alcor.exe`.

</details>

---

## Credits & License

- Extended from the open-source [Argus](https://github.com/Ray-lea/Argus) project.
- Taskbar media flyout design inspired by [FluentFlyout](https://github.com/unchihugo/FluentFlyout).
- Licensed under **GNU Affero General Public License v3.0 or later (AGPL-3.0-or-later)**. See [LICENSE](../LICENSE) and [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt).
