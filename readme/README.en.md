<div align="center">

<img src="../resources/logo.svg" width="112" height="112" alt="Alcor Logo">

# Alcor

**Lightweight, low-power native Windows system monitor, modular desktop HUD, hardware instant replay, and quick screenshot utility**

![Version](https://img.shields.io/badge/Version-v1.0.2-2f80ed)
![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/Language-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/License-AGPL--3.0--or--later-A42E2B)

[简体中文](../README.md) · **English**

</div>

<br>

Alcor is refactored from the open-source [Argus](https://github.com/Ray-lea/Argus) project and draws taskbar interaction inspiration from [FluentFlyout](https://github.com/unchihugo/FluentFlyout). Built natively with **Rust, Windows NT APIs, and GPUI / DirectComposition rendering**, it brings together full hardware monitoring, a modular drag-and-drop desktop HUD, dual-engine FPS telemetry, three-vendor hardware Instant Replay, zero-idle Quick Screenshot, and smart AC/battery power policies.

<p align="center">
  <img src="../docs/images/processes-en.png" width="840" alt="Alcor Main Window — Native Process & System Monitor">
</p>

## ✨ Key Features

<table>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/desk-designer-en.png" width="390" alt="Alcor Modular Desktop Monitor Layout Designer">
<br><br>
<b>Modular Desktop Monitor Layout Designer</b><br>
Build your own floating HUD on a visual snap-to-grid canvas: mix grouped numbers (1–4 columns), live curves for any metric, and large KPI tiles with drag-to-arrange, corner resize, 4-way canvas expansion, 30-step undo (<code>Ctrl+Z</code>), font scaling (65%–180%), spacing control, and transparent text contrast shadows.
</td>
<td width="50%" valign="top">
<img src="../docs/images/desktop-hud-en.png" width="390" alt="Alcor Desktop Monitor HUD & Dual-Engine FPS">
<br><br>
<b>Desktop HUD & Dual-Engine Game FPS</b><br>
Tracks CPU, multi-GPU, memory, disk, network, system, and game FPS with glass or pure-transparent styling, click-through, and position lock. Built-in zero-injection <b>ETW</b> tracks FPS and <b>1% Low</b> safely alongside anti-cheat, while optional on-demand <b>RTSS</b> integration adds frame time, <b>0.1% Low</b>, and graphics API with automatic fallback to ETW.
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/components-replay-en.png" width="390" alt="Three-Vendor Hardware Instant Replay">
<br><br>
<b>Three-Vendor Hardware Instant Replay</b><br>
Powered by NVIDIA NVENC, AMD AMF, and Intel QSV (AV1 priority with HEVC / H.264 fallback). Supports native resolution, high frame rates, adaptive bitrates, auto SDR tone-mapping or native 10-bit HDR, microphone mixing, smart RAM/disk buffering, and per-app folder organization.
</td>
<td width="50%" valign="top">
<img src="../docs/images/components-screenshot-en.png" width="390" alt="Zero-Idle Quick Screenshot with HDR Support">
<br><br>
<b>Zero-Idle Quick Screenshot (HDR Ready)</b><br>
Uses zero background resources while idle and captures lossless PNG screenshots on demand (default <code>Ctrl+F9</code>). Supports cursor-screen, primary, or specific-monitor capture, automatic portrait rotation, native 16-bit HDR PNG & clipboard copy, per-app folder sorting, and customizable save toasts.
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/components-media-en.png" width="390" alt="Taskbar Media Widget & Lock Keys Flyout">
<br><br>
<b>Taskbar Monitor, Media Widget & Lock Key Flyouts</b><br>
Native taskbar hardware ticker and media controller (inspired by <a href="https://github.com/unchihugo/FluentFlyout">FluentFlyout</a>) featuring track marquee, seek bar, and customizable hover/click actions, alongside Caps / Num / Scroll Lock status popups with unified position and duration controls.
</td>
<td width="50%" valign="top">
<img src="../docs/images/settings-power-en.png" width="390" alt="AC & Battery Power Policies">
<br><br>
<b>Smart AC / Battery Power Policies</b><br>
Automatically distinguishes AC and battery power (or locks to either policy): slows background polling, sleeps idle FPS/RTSS engines, caps chart and overlay animations at 60 FPS on battery, and lets you choose how Instant Replay responds when unplugging.
</td>
</tr>
</table>

<details>
<summary>View more dark-mode screenshots (Per-core performance / Desktop monitor setup)</summary>
<br>
<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/performance-en.png" width="390" alt="Hardware Performance & Per-Core Graphs">
<br><sub>Per-core performance charts & hardware telemetry</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/components-desktop-en.png" width="390" alt="Desktop Monitor Configuration & Ordering">
<br><sub>Desktop monitor canvas setup, scaling & live order preview</sub>
</td>
</tr>
</table>
</details>

### More Highlights

<table>
<tr>
<td width="33%" valign="top"><b>Native Monitoring Base (from <a href="https://github.com/Ray-lea/Argus">Argus</a>)</b><br>Retains full native process management, per-core performance graphs, services, startup items, network connections, and taskbar monitoring with per-device toggles and drag-reordering.</td>
<td width="33%" valign="top"><b>Multi-Monitor & Rotated Display Ready</b><br>Both replay and screenshots preserve portrait, rotated, and ultrawide orientations; primary display switches seamlessly update recording targets and trim consecutive replay saves cleanly.</td>
<td width="33%" valign="top"><b>Conflict Guardrails & Fullscreen Polish</b><br>Inline hotkey conflict detection checks duplicates and OS bindings; global hotkeys work smoothly in fullscreen games while widgets avoid overlapping taskbar icons and native popups.</td>
</tr>
<tr>
<td width="33%" valign="top"><b>System Specs & Log Shortcuts</b><br>Inspect motherboard, CPU, RAM, GPUs, displays, and storage on demand on the <b>System</b> page with one-click copy, plus quick links to common Windows log folders.</td>
<td width="33%" valign="top"><b>Bilingual UI & First-Run Guide</b><br>Full Simplified Chinese and English support with a guided onboarding flow covering permissions, kernel sensors, RTSS integration, and core components.</td>
<td width="33%" valign="top"><b>Portable & One-Click Hot Updates</b><br>Extract and run anywhere with settings, logs, and replay cache kept inside the app folder, built-in silent self-updates, and a clean uninstall script.</td>
</tr>
</table>

## 🎨 Light & Dark Theme Gallery

Alcor supports instant switching between System, Light, and Dark themes (Dark mode is shown above; Light mode previews for Processes, Performance, System specs, and Settings are shown below):

<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/processes-light-en.png" width="390" alt="Alcor Light Theme — Processes">
<br><sub>Light Theme · Processes & Live Summary</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/performance-light-en.png" width="390" alt="Alcor Light Theme — Performance">
<br><sub>Light Theme · Per-Core Performance Graphs</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="../docs/images/system-light-en.png" width="390" alt="Alcor Light Theme — System Hardware & Logs">
<br><sub>Light Theme · Hardware Specs & System Logs</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="../docs/images/settings-light-en.png" width="390" alt="Alcor Light Theme — Settings">
<br><sub>Light Theme · Appearance, Navigation & Permissions</sub>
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

Alcor is built on the following open-source projects:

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
