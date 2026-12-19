<div align="center">

<img src="../resources/logo.svg" width="112" height="112" alt="Alcor Logo">

# Alcor

**Lightweight, low-power native Windows system monitor, modular desktop HUD, hardware instant replay, and quick screenshot utility**

![Version](https://img.shields.io/badge/Version-v1.0.3-2f80ed)
![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/Language-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/License-AGPL--3.0--or--later-A42E2B)

[简体中文](../README.md) · **English**

</div>

<br>

Alcor is a feature-expanded Windows Task Manager built on the open-source [Argus](https://github.com/Ray-lea/Argus) project with **Rust, Windows NT native APIs, and GPUI / DirectComposition rendering**. Keeping system overhead low, it focuses on expanding modular desktop monitoring, dual-engine game FPS telemetry, hardware instant replay, smart power and battery policies, and hybrid CPU core affinity rules.

<p align="center">
  <img src="../docs/images/processes-light-en.png" width="840" alt="Alcor Main Window — Native Process & System Monitor">
</p>

## ✨ Key Features

<table>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/desk-designer-light-en.png" width="390" alt="Alcor Modular Desktop Monitor Layout Designer">
<br><br>
<b>Modular Desktop Monitor & Presets</b><br>
Visual snap-to-grid canvas for arranging grouped numbers, live curves, and KPI tiles freely, with multiple saved presets and automatic game switching.
</td>
<td width="50%" valign="top">
<img src="../docs/images/desktop-hud-en.png" width="390" alt="Alcor Desktop Monitor HUD & Dual-Engine FPS">
<br><br>
<b>Desktop HUD & Dual-Engine Game FPS</b><br>
Covers CPU, multi-GPU, memory, disk, network, battery power, and game FPS. Tracks active games by default with zero-injection <b>ETW</b> (anti-cheat friendly) and optional <b>RTSS</b>.
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/components-replay-light-en.png" width="390" alt="Hardware Instant Replay">
<br><br>
<b>Hardware Instant Replay</b><br>
Uses native NVIDIA NVENC, AMD AMF, and Intel QSV hardware encoders with adjustable quality settings and automatic start/stop for games.
</td>
<td width="50%" valign="top">
<img src="../docs/images/components-screenshot-light-en.png" width="390" alt="Zero-Idle Quick Screenshot with HDR Support">
<br><br>
<b>Zero-Idle Quick Screenshot (HDR Ready)</b><br>
Uses zero background resources while idle and captures lossless PNG screenshots on demand, with native 16-bit HDR PNG and clipboard support.
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/components-media-light-en.png" width="390" alt="Taskbar Media Widget & Lock Keys Flyout">
<br><br>
<b>Taskbar Monitor, Media Widget & Lock Key Flyouts</b><br>
Native taskbar hardware and battery readings, media controller (inspired by <a href="https://github.com/unchihugo/FluentFlyout">FluentFlyout</a>), and Caps / Num / Scroll Lock status flyouts.
</td>
<td width="50%" valign="top">
<img src="../docs/images/settings-power-light-en.png" width="390" alt="Smart Power & Battery Policies">
<br><br>
<b>Smart Power & Battery Policies</b><br>
Automatically adapts behavior between AC and battery power, switches Windows power plans for games, and alerts on high-drain background processes on battery.
</td>
</tr>
</table>

<details>
<summary>View more light-mode screenshots (Performance / Desktop monitor presets / System / Settings)</summary>
<br>
<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/performance-light-en.png" width="390" alt="Alcor Light Theme — Per-Core Performance Graphs">
<br><sub>Light Theme · Per-Core Performance Graphs</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/components-desktop-light-en.png" width="390" alt="Alcor Light Theme — Desktop Monitor Presets & Canvas">
<br><sub>Light Theme · Desktop Monitor Presets & Canvas</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/system-light-en.png" width="390" alt="Alcor Light Theme — System Hardware & Logs">
<br><sub>Light Theme · Hardware Specs & System Logs</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/settings-light-en.png" width="390" alt="Alcor Light Theme — General & Appearance Settings">
<br><sub>Light Theme · Appearance, Navigation & Permissions</sub>
</td>
</tr>
</table>
</details>

### More Highlights

<table>
<tr>
<td width="33%" valign="top"><b>Native Monitoring Base (from <a href="https://github.com/Ray-lea/Argus">Argus</a>)</b><br>Retains full native process management, per-core performance graphs, services, startup items, network connections, and taskbar monitoring with multi-GPU cards in Windows Task Manager order.</td>
<td width="33%" valign="top"><b>Hybrid CPU Core Affinity & Process Rules</b><br>Automatically apply process priority, Eco mode, and P-Core / E-Core / LP-E core affinity per rule while protecting critical system processes.</td>
<td width="33%" valign="top"><b>Conflict Guardrails & Fullscreen Polish</b><br>Inline hotkey conflict detection checks duplicates and OS bindings; global hotkeys work smoothly in fullscreen games while widgets avoid taskbar icons and system popups.</td>
</tr>
<tr>
<td width="33%" valign="top"><b>System Specs & Log Shortcuts</b><br>Inspect motherboard, CPU, RAM, GPUs, battery health, displays, and storage on demand on the <b>System</b> page with one-click copy, plus quick links to common Windows log folders.</td>
<td width="33%" valign="top"><b>Local Telemetry API & One-Click Migration</b><br>Optionally share live hardware and FPS readings with local tools or secondary displays, and export/import all settings, rules, and presets in one click.</td>
<td width="33%" valign="top"><b>Portable & One-Click Updates</b><br>Extract and run anywhere with settings, logs, and cache kept inside the app folder, built-in updates, and a clean uninstall script.</td>
</tr>
</table>

## 🎨 Light & Dark Theme Gallery

Alcor supports instant switching between System, Light, and Dark themes (Light mode is shown above; Dark mode previews for Processes, Performance, Layout Designer, and Power settings are shown below):

<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/processes-en.png" width="390" alt="Alcor Dark Theme — Processes">
<br><sub>Dark Theme · Processes & Live Summary</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/performance-en.png" width="390" alt="Alcor Dark Theme — Per-Core Performance Graphs">
<br><sub>Dark Theme · Per-Core Performance Graphs</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/desk-designer-en.png" width="390" alt="Alcor Dark Theme — Desktop Monitor Layout Designer">
<br><sub>Dark Theme · Modular Desktop Layout Designer</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/settings-power-en.png" width="390" alt="Alcor Dark Theme — Power & Battery Settings">
<br><sub>Dark Theme · Power & Battery Policies</sub>
</td>
</tr>
</table>

## 📦 Download & Usage

Download `Alcor-x64.zip` from **Releases**, extract to any folder, and run `alcor.exe`:

| File | Description |
| --- | --- |
| `alcor.exe` | Standalone x64 portable executable (supports in-app hot updates) |
| `uninstall-alcor.bat` | One-click cleanup script for processes, services, scheduled tasks, and shortcuts |

> [!TIP]
> Kernel temperature/power sensors, zero-injection FPS tracking, and optional RTSS integration can all be enabled on demand under **Settings → Permissions & system**.

## 💻 System Requirements

- **OS**: Windows 10 22H2 or later / Windows 11 (64-bit)
- **Graphics**: DirectX 11-capable GPU

### Instant Replay Hardware Support

Instant Replay runs exclusively on dedicated hardware video encoders (prefers **AV1**, falls back automatically to **HEVC / H.264**, never CPU software encoding):

| Vendor | Encoder API | Supported Hardware & AV1 Priority | Common Excluded Models |
| --- | --- | --- | --- |
| **NVIDIA** | `NVENC` | GeForce GTX / RTX GPUs; **RTX 40 / 50** series prefer **AV1** | `GT 710 / 730 / 1030`, `MX` series (no NVENC) |
| **AMD** | `AMF` | Radeon RX dGPUs & Ryzen iGPUs; **RX 7000 / 9000** and **780M / 880M / 890M** prefer **AV1** | `RX 6400`, `RX 6500` (no hardware encode engine) |
| **Intel** | `QSV` | 6th Gen Core and newer iGPUs & dGPUs; **Intel Arc & Core Ultra** prefer **AV1** | 5th Gen Core and older legacy iGPUs |

## ⌨️ Default Shortcuts

| Action | Shortcut |
| --- | --- |
| Show / Hide Main Window | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Esc</kbd> (enable in Settings) |
| Toggle Desktop Monitor HUD | <kbd>Ctrl</kbd>+<kbd>I</kbd> |
| Cycle Desktop Monitor Presets | Unbound (customize under Components) |
| Quick Screenshot (Lossless PNG) | <kbd>Ctrl</kbd>+<kbd>F9</kbd> |
| Toggle Instant Replay | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F10</kbd> |
| Save Replay Clip | <kbd>Ctrl</kbd>+<kbd>F10</kbd> |
| Undo in Layout Designer | <kbd>Ctrl</kbd>+<kbd>Z</kbd> |
| Search Processes / Pause Refresh | <kbd>Ctrl</kbd>+<kbd>F</kbd> / Hold <kbd>Ctrl</kbd> |

## 🔧 Build from Source

Requires `stable-x86_64-pc-windows-msvc` (Rust 1.100.0+) and Visual Studio Build Tools (Desktop development with C++ & Windows SDK).

```powershell
# Development build
cargo build -p alcor --bin alcor

# Release build
cargo build --release -p alcor-service --bins
cargo build --release -p alcor --bin alcor
```

## 🙏 Acknowledgments

Alcor is built on [Argus](https://github.com/Ray-lea/Argus), incorporates [FluentFlyout](https://github.com/unchihugo/FluentFlyout) widget design and native floating interactions, and uses the following open-source projects:

| Project | Role |
| --- | --- |
| [Argus](https://github.com/Ray-lea/Argus) | Windows NT native monitoring base, GPUI interface, and privileged service architecture |
| [FluentFlyout](https://github.com/unchihugo/FluentFlyout) | Interaction reference for the taskbar media widget and lock-keys flyouts |
| [GPUI Kit](https://gpui-kit.com/) | Native desktop components, windows, tables, and charts |
| [windows-rs](https://github.com/microsoft/windows-rs) | Native Win32 / WinRT / DXGI / Media Foundation bindings |
| [PawnIO](https://pawnio.eu/) | On-demand kernel sensor driver support |

See [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt) for complete third-party attributions and licenses.

## 📄 License

Alcor is a derivative work of Argus and is licensed under the [GNU Affero General Public License v3.0 or later](../LICENSE) (`AGPL-3.0-or-later`).
