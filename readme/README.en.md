<div align="center">

<img src="../resources/logo.svg" width="112" height="112" alt="Alcor Logo">

# Alcor

**Lightweight, low-power Windows system monitor, desktop HUD, taskbar media widget, and hardware instant replay refactored from Argus**

![Version](https://img.shields.io/badge/Version-v1.0.1-2f80ed)
![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/Language-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/License-AGPL--3.0--or--later-A42E2B)

[简体中文](../README.md) · **English**

</div>

<br>

Alcor is refactored from the open-source [Argus](https://github.com/Ray-lea/Argus) project, combining interactive components inspired by [FluentFlyout](https://github.com/unchihugo/FluentFlyout) with an Xbox Game Bar-style performance HUD. It is built entirely with **Rust, Windows NT native APIs, GPUI / DirectComposition native rendering, PawnIO kernel sensors, and NVIDIA / AMD / Intel hardware video encoding (NVENC / AMF / QSV)**.

<p align="center">
  <img src="../docs/images/processes-en.png" width="840" alt="Alcor Main Window — Native Process & System Monitor">
</p>

## ✨ Key Features

<table>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/desktop-hud-en.png" width="390" alt="Alcor Desktop HUD">
<br><br>
<b>Desktop Monitor HUD (Xbox Game Bar Style)</b><br>
Redesigned floating overlay covering CPU, multi-GPU, memory, disk, network, system, and game FPS—with drag-reorderable groups, toggleable live charts, transparent or glass backdrops, click-through mode, resizing, and threshold alerts.
</td>
<td width="50%" valign="top">
<img src="../docs/images/performance-en.png" width="390" alt="Hardware Performance & Zero-Injection FPS">
<br><br>
<b>Native Monitoring Base & Game FPS (from <a href="https://github.com/Ray-lea/Argus">Argus</a>)</b><br>
Retains full native process management, per-core performance charts, services, startup items, network connections, and taskbar monitoring—plus zero-injection <b>FPS</b> and <b>1% Low</b> tracking compatible with anti-cheat systems.
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/components-desktop-en.png" width="390" alt="Modular Components & Hardware Instant Replay">
<br><br>
<b>Modular Telemetry & Hardware Instant Replay</b><br>
Toggle individual GPUs, disks, and network adapters with live sync to desktop and taskbar widgets. Built-in three-vendor hardware Instant Replay supports multiple resolutions, high frame rates, HDR, and adaptive bitrates with minimal overhead.
</td>
<td width="50%" valign="top">
<img src="../docs/images/components-media-en.png" width="390" alt="Taskbar Media Widget & Lock Keys Flyout">
<br><br>
<b>Taskbar Media Widget & Lock Keys Flyout (inspired by <a href="https://github.com/unchihugo/FluentFlyout">FluentFlyout</a>)</b><br>
Native taskbar media controller and floating control flyout featuring track marquee, draggable seek bar, and customizable hover/click behavior, alongside Caps / Num / Scroll Lock HUDs and replay status toasts.
</td>
</tr>
</table>

### More Highlights

<table>
<tr>
<td width="33%" valign="top"><b>Multi-Monitor & Rotated Display Ready</b><br>Preserves portrait, rotated, and ultrawide aspect ratios without stretching; seamlessly switches recording on primary display changes and trims consecutive saves from the previous cut point.</td>
<td width="33%" valign="top"><b>Low Power & Battery Friendly</b><br>Reduces CPU and GPU memory usage when hidden, idle, or screen-off, and adapts automatically when switching to battery or closing a laptop lid.</td>
<td width="33%" valign="top"><b>System Specs & Log Shortcuts</b><br>Inspect motherboard, CPU, RAM, GPUs, displays, and storage on demand on the <b>System</b> page with one-click copy, plus quick links to common Windows log folders.</td>
</tr>
<tr>
<td width="33%" valign="top"><b>Fullscreen & Taskbar Friendly</b><br>Global hotkeys work reliably in fullscreen games, while overlays and taskbar widgets avoid overlapping app icons or native Windows popups.</td>
<td width="33%" valign="top"><b>Bilingual UI & First-Run Guide</b><br>Full Simplified Chinese and English support with a guided onboarding flow to configure permissions and features in seconds.</td>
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
> Kernel temperature/power sensors and game FPS tracking can be enabled on demand under **Settings → Privileges & System**.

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
| Toggle Instant Replay | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F10</kbd> |
| Save Replay Clip | <kbd>Ctrl</kbd>+<kbd>F10</kbd> |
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
