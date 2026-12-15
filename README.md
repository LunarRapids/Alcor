<div align="center">

<img src="resources/logo.svg" width="112" height="112" alt="Alcor 标志">

# Alcor

**基于 Argus 重构的轻量、低功耗 Windows 系统监控、桌面浮窗与即时回放工具**

![Version](https://img.shields.io/badge/版本-v1.0.1-2f80ed)
![Platform](https://img.shields.io/badge/平台-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/语言-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/许可证-AGPL--3.0--or--later-A42E2B)

**简体中文** · [English](readme/README.en.md)

</div>

<br>

Alcor 基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 重构，融合 [FluentFlyout](https://github.com/unchihugo/FluentFlyout) 部分组件交互与 Xbox Game Bar 风格性能浮窗，全部采用 **Rust + Windows NT 原生接口、GPUI / DirectComposition 原生渲染、PawnIO 内核传感器与 NVIDIA、AMD、Intel 硬件编码（NVENC / AMF / QSV）** 构建。

<p align="center">
  <img src="docs/images/processes.png" width="840" alt="Alcor 主界面 — 进程与系统监控">
</p>

## ✨ 核心功能

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/images/desktop-hud.png" width="390" alt="Alcor 桌面悬浮监控">
<br><br>
<b>桌面悬浮监控（Xbox Game Bar 风格）</b><br>
独立重构的性能浮窗，覆盖 CPU、多显卡、内存、磁盘、网络、系统与游戏帧率；支持分组拖拽排序、实时曲线开关、纯透明或毛玻璃外观、鼠标穿透、自由缩放与阈值变色提醒。
</td>
<td width="50%" valign="top">
<img src="docs/images/performance.png" width="390" alt="全硬件性能与游戏帧率监测">
<br><br>
<b>全硬件监测底座与游戏帧率（继承自 <a href="https://github.com/Ray-lea/Argus">Argus</a>）</b><br>
保留完整的进程管理、分核性能曲线、服务、启动项、网络连接与任务栏监控，并支持免注入采集游戏 <b>FPS</b> 与 <b>1% Low</b> 帧率，不干扰反作弊。
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/images/components-desktop.png" width="390" alt="模块化组件与硬件即时回放">
<br><br>
<b>模块化组件定制与硬件即时回放</b><br>
多显卡、多磁盘与多网卡可按需勾选并实时同步至桌面与任务栏组件；内置三厂商硬件编码即时回放，支持多分辨率、高帧率、HDR 与自适应码率，流畅低开销。
</td>
<td width="50%" valign="top">
<img src="docs/images/components-media.png" width="390" alt="任务栏媒体组件与锁定键提示">
<br><br>
<b>任务栏媒体组件与锁定键提示（参考 <a href="https://github.com/unchihugo/FluentFlyout">FluentFlyout</a>）</b><br>
任务栏原生媒体控制器与悬浮控制卡片，支持曲目滚动、进度条拖拽及自定义点击/悬停交互；同时提供 Caps / Num / Scroll Lock 状态浮窗与回放状态提示。
</td>
</tr>
</table>

### 更多特性

<table>
<tr>
<td width="33%" valign="top"><b>多屏与旋转屏回放适配</b><br>支持竖屏、旋转屏与宽屏比例；切换主显示器时自动切换录制目标并收起桌面浮窗，连续保存回放自动从上次切点续录。</td>
<td width="33%" valign="top"><b>低功耗与续航优化</b><br>窗口隐藏、桌面静止或熄屏时自动降低资源与显存占用；笔记本切换电池或合盖时智能降频与暂停录制，兼顾性能与续航。</td>
<td width="33%" valign="top"><b>硬件概况与日志入口</b><br>在「系统」页按需查看主板、处理器、内存、显卡、显示器与存储规格并一键复制，集成常用 Windows 系统日志目录快捷入口。</td>
</tr>
<tr>
<td width="33%" valign="top"><b>全屏兼容与防重叠</b><br>全局快捷键兼容全屏游戏，浮窗置顶与任务栏防重叠协调，不遮挡系统弹窗与任务栏图标。</td>
<td width="33%" valign="top"><b>中英双语与首次引导</b><br>完整支持简体中文与英文界面，初次启动提供分步权限与特色功能引导，开箱即可完成常用配置。</td>
<td width="33%" valign="top"><b>绿色便携与一键热更新</b><br>免安装解压即用，配置、日志与缓存集中保存在程序目录内，支持应用内一键静默更新，并附带一键彻底卸载脚本。</td>
</tr>
</table>

## 🎨 浅色与深色主题预览

Alcor 支持跟随系统、浅色与深色主题实时切换（上方展示深色模式，下方展示浅色模式下的进程、分核性能、系统硬件概况与设置页面）：

<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/processes-light.png" width="390" alt="Alcor 浅色主题 — 进程管理">
<br><sub>浅色主题 · 进程管理与实时概览</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/performance-light.png" width="390" alt="Alcor 浅色主题 — 分核性能监控">
<br><sub>浅色主题 · 性能页与分核曲线</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/system-light.png" width="390" alt="Alcor 浅色主题 — 系统硬件信息与日志">
<br><sub>浅色主题 · 硬件概况与系统日志入口</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/settings-light.png" width="390" alt="Alcor 浅色主题 — 常规与外观设置">
<br><sub>浅色主题 · 外观、导航与权限设置</sub>
</td>
</tr>
</table>

## 📦 下载与使用

在仓库 **Releases** 页面下载最新压缩包 `Alcor-x64.zip`，解压至任意目录双击 `alcor.exe` 即可使用：

| 文件 | 说明 |
| --- | --- |
| `alcor.exe` | Alcor 主程序（x64 绿色免安装版，支持应用内热更新） |
| `uninstall-alcor.bat` | 一键彻底卸载脚本，清理进程、服务、计划任务与快捷方式 |

> [!TIP]
> 内核温度/功耗采集与游戏帧率监测可在「设置 → 权限与系统」中按需开启特权服务。

## 💻 系统要求

- **操作系统**：Windows 10 22H2 及以上 / Windows 11（64 位）
- **显卡**：支持 DirectX 11 的显示适配器

### 即时回放硬件支持

即时回放仅在具备独立硬件编码器的显卡上启用（优先使用 **AV1**，其次自动回落至 **HEVC / H.264**，不使用高占用的 CPU 软编）：

| 厂商 | 编码接口 | 支持范围与 AV1 优先型号 | 不支持的常见型号 |
| --- | --- | --- | --- |
| **NVIDIA** | `NVENC` | GeForce GTX / RTX 系列；**RTX 40 / 50** 系列优先 **AV1** | `GT 710 / 730 / 1030`、`MX` 系列等无 NVENC 显卡 |
| **AMD** | `AMF` | Radeon RX 独显与锐龙核显；**RX 7000 / 9000** 与 **780M / 880M / 890M** 优先 **AV1** | `RX 6400`、`RX 6500` 等无硬件编码型号 |
| **Intel** | `QSV` | 第 6 代酷睿及之后核显与独显；**Arc 独显与 Core Ultra 核显**优先 **AV1** | 第 5 代酷睿及更早期老旧核显 |

## ⌨️ 默认快捷键

| 操作 | 按键 |
| --- | --- |
| 显示 / 隐藏主窗口 | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Esc</kbd>（可在设置开启） |
| 开关桌面悬浮监控 | <kbd>Ctrl</kbd>+<kbd>I</kbd> |
| 开启 / 关闭即时回放 | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F10</kbd> |
| 保存即时回放片段 | <kbd>Ctrl</kbd>+<kbd>F10</kbd> |
| 搜索进程 / 暂停刷新 | <kbd>Ctrl</kbd>+<kbd>F</kbd> / 按住 <kbd>Ctrl</kbd> |

## 🔧 从源码构建

需要 `stable-x86_64-pc-windows-msvc`（Rust 1.100.0+）与 Visual Studio Build Tools（C++ 桌面开发及 Windows SDK）。

```powershell
# 开发构建
cargo build -p alcor --bin alcor

# 发布构建
cargo build --release -p alcor-service --bins
cargo build --release -p alcor --bin alcor
```

## 🙏 致谢

Alcor 基于以下开源项目构建：

| 项目 | 用途 |
| --- | --- |
| [Argus](https://github.com/Ray-lea/Argus) | Windows NT 原生监控底座、GPUI 界面与特权服务架构 |
| [FluentFlyout](https://github.com/unchihugo/FluentFlyout) | 任务栏媒体组件与锁定键浮窗交互参考 |
| [GPUI Kit](https://gpui-kit.com/) | 原生桌面组件、窗口、表格与曲线 |
| [windows-rs](https://github.com/microsoft/windows-rs) | Win32 / WinRT / DXGI / Media Foundation 原生绑定 |
| [PawnIO](https://pawnio.eu/) | 按需内核传感器驱动支持 |

完整第三方组件与许可证声明见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。

## 📄 许可证

本项目基于 Argus 二次开发，依据 [GNU Affero General Public License v3.0 or later](LICENSE)（`AGPL-3.0-or-later`）开源发布。
