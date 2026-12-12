<div align="center">

<img src="../resources/logo.svg" width="112" height="112" alt="Alcor Logo">

# Alcor

**Lightweight, low-power Windows system monitor, Xbox Game Bar-style overlay, taskbar media widget, and hardware instant replay refactored from Argus**

![Version](https://img.shields.io/badge/Version-v1.0.0-2f80ed)
![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/Language-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/License-AGPL--3.0--or--later-A42E2B)

[简体中文](../README.md) · **English**

</div>

<br>

Alcor is refactored from the open-source [Argus](https://github.com/Ray-lea/Argus) project, combining interactive components inspired by [FluentFlyout](https://github.com/unchihugo/FluentFlyout) with an Xbox Game Bar-style performance HUD. It is built entirely with **Rust, Windows NT native APIs, GPUI / DirectComposition native rendering, on-demand PawnIO kernel sensors, and NVIDIA / AMD / Intel hardware video encoding (NVENC / AMF / QSV)**.

<p align="center">
  <img src="../docs/images/processes-en.png" width="840" alt="Alcor Main Window — Native Process & Resource Monitor">
</p>

## ✨ Key Features

<table>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/desktop-hud-en.png" width="390" alt="Alcor Desktop HUD">
<br><br>
<b>Desktop Monitor HUD (Xbox Game Bar Style)</b><br>
Redesigned floating overlay grouped cleanly by CPU / GPU 0 / GPU 1 / Memory / Disk (split Read & Write) / Network (split Down & Up) / System / FPS. Supports drag-reordering all groups (including FPS), toggling or hiding the right-hand 60s live chart, 100% pure transparency or dark/light acrylic glass, click-through mode, edge resizing, and threshold alerts.
</td>
<td width="50%" valign="top">
<img src="../docs/images/performance-en.png" width="390" alt="Hardware Performance & Zero-Injection FPS">
<br><br>
<b>Native Monitoring Base & Zero-Injection FPS (from <a href="https://github.com/Ray-lea/Argus">Argus</a>)</b><br>
Preserves full native process management (app/tree/list views, file lock handles, process rules), per-core performance graphs, services, startup items, network connections, and the left-docked taskbar monitor—while adding an on-demand <code>DXGI / DxgKrnl Present</code> ETW session in the privileged service to capture <b>FPS</b> and <b>1% Low</b> without DLL injection or anti-cheat conflicts.
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="../docs/images/components-desktop-en.png" width="390" alt="Modular Component Customization">
<br><br>
<b>Modular Telemetry & Hardware Instant Replay</b><br>
Per-device checkboxes for multiple GPUs (iGPU + dGPU), disks, and network adapters sync live to desktop and taskbar monitors. Built-in three-vendor Instant Replay (NVENC / AMF / QSV) supports Native / 2160p / 1440p / 1080p / 720p, 30 / 60 / 120 FPS, recommended & custom bitrates, Auto SDR tone mapping or 10-bit PQ HDR, and 10–1800s RAM or disk-segment buffering.
</td>
<td width="50%" valign="top">
<img src="../docs/images/components-media-en.png" width="390" alt="Taskbar Media Widget & Lock Keys Flyout">
<br><br>
<b>Taskbar Media Widget & Lock Keys Flyout (inspired by <a href="https://github.com/unchihugo/FluentFlyout">FluentFlyout</a>)</b><br>
Native Win32 DirectComposition taskbar media controller with single-pass track-change marquee, dimmed album cover on pause, draggable seek bar, and acrylic media flyout—plus granular options to disable hover popups or left/right click window toggling, Windows 11 acrylic Lock Keys HUDs, and topmost Instant Replay status toasts.
</td>
</tr>
</table>

<table>
<tr>
<td width="50%" valign="top"><b>Ultra-Low Power & Sleep Scheduling</b><br>EcoQoS throttling for background worker threads; skips process-table scanning and chart redraws while trimming working set when hidden or minimized; sleeps cleanly on display-off or idle; automatically pauses Instant Replay GPU capture when a laptop lid closes.</td>
<td width="50%" valign="top"><b>Frame-Paced Capture on High-Refresh Displays</b><br>Waitable timer pacing keeps 30/60 FPS capture efficient on 144–240 Hz monitors, paired with an 8-frame rotating D3D11 texture ring and silence-throttled WASAPI loopback capture to avoid idle GPU wakeups.</td>
</tr>
<tr>
<td width="50%" valign="top"><b>Hardware Specs & Windows Log Shortcuts</b><br>On-demand static inspection on the <b>System</b> page for motherboard, BIOS, CPU, RAM, GPUs, displays, storage, NPU, audio, and network adapters with one-click copy (zero background polling), alongside direct links to 8 native Windows log and crash-dump directories.</td>
<td width="50%" valign="top"><b>Battery Awareness & Portable Deployment</b><br>Interactive topmost warning toast when unplugging a laptop while Instant Replay is active; low-level hotkey support for exclusive fullscreen games; settings, logs, and replay cache stay portable inside the app folder while exported clips auto-map to each machine's <code>Videos</code> folder, with one-click in-app ZIP hot-updates and a full uninstall script.</td>
</tr>
</table>

## 📦 Download & Deployment

Download `Alcor-x64.zip` from **Releases**, extract to any folder, and run `alcor.exe` directly (future updates support one-click in-app download and hot-replace):

| File | Description |
| --- | --- |
| `alcor.exe` | Standalone x64 Alcor portable executable |
| `uninstall-alcor.bat` | Cleanly removes running processes, services, scheduled tasks, shortcuts, and protected folders |

> [!TIP]
> Kernel temperature/power sensors (PawnIO) and ETW FPS monitoring can be enabled on demand under **Settings → Privileges & System**.

## 💻 System Requirements

- **OS**: Windows 10 22H2 (19045) or later / Windows 11 (x64)
- **Graphics**: DirectX 11-capable GPU adapter

### Instant Replay GPU Support List

Instant Replay is enabled strictly on adapters with dedicated hardware video encoders (prefers **AV1**, then falls back automatically to **HEVC → H.264**, never software CPU encoding):

| Vendor | Encoder API | Supported Hardware & Codec Priority | Excluded Devices (No Hardware Encoder / Legacy Driver) |
| --- | --- | --- | --- |
| **NVIDIA** | `NVENC` MFT | GeForce GTX / RTX desktop & laptop GPUs; **RTX 40 / RTX 50** prefer **AV1**, earlier supported models use **HEVC / H.264** | `GT 1030`, `GT 710`, `GT 730`, `MX110`–`MX570` (`MX1*`–`MX5*` and NVENC-less PCI device IDs `0x1D01`, `0x1D10..=0x1D56`, `0x1F97`, `0x1F98`, `0x1F9F`) |
| **AMD** | `AMF` MFT | Radeon RX discrete & integrated GPUs; **RX 7600 / 7700 / 7800 / 7900 / 9070** and **Radeon 780M / 880M / 890M** prefer **AV1**, others use **HEVC / H.264** | `RX 6400`, `RX 6500` (Navi 24 without VCN encode engine: device IDs `0x7424`, `0x743F`) |
| **Intel** | `QSV` MFT | Skylake (6th Gen Core) and newer UHD / Iris Xe / Arc iGPUs & dGPUs; **Intel Arc (Alchemist / Battlemage) & Core Ultra** (`0x56`, `0x7D`, `0x64`, `0xB0`, `0xE2`) prefer **AV1**, others use **HEVC / H.264** | Pre-Skylake legacy iGPUs (Broadwell/Haswell/Ivy Bridge PCI device ID prefixes `0x01`, `0x04`, `0x0A`, `0x0D`, `0x16`, `0x19`) |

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
cargo build -p argus --bin alcor

# Release build (Fat LTO; build embedded helper binaries first)
cargo build --release -p argus-service --bins
cargo build --release -p argus --bin alcor
```

## 🙏 Acknowledgments

Alcor stands on the shoulders of the following open-source projects:

| Project | Role |
| --- | --- |
| [Argus](https://github.com/Ray-lea/Argus) | Windows NT native collection base, GPUI interface, and privileged service architecture |
| [FluentFlyout](https://github.com/unchihugo/FluentFlyout) | Interaction & layout reference for the taskbar media widget and lock-keys flyouts |
| [GPUI Kit](https://gpui-kit.com/) | Native desktop components, windows, tables, and charts |
| [windows-rs](https://github.com/microsoft/windows-rs) | Native Win32 / WinRT / DXGI / Media Foundation bindings |
| [PawnIO](https://pawnio.eu/) | Signed kernel driver support for on-demand temperature/power telemetry |

See [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt) for complete third-party attributions and licenses.

## 📄 License

Alcor is a derivative work of Argus and is licensed under the [GNU Affero General Public License v3.0 or later](../LICENSE) (`AGPL-3.0-or-later`).
