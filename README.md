<div align="center">

<img src="resources/logo.svg" width="112" height="112" alt="Alcor 标志">

# Alcor

**轻量、低功耗的 Windows 原生系统监控、自由拼装性能浮窗、即时回放与快捷截图工具**

![Version](https://img.shields.io/badge/版本-v1.0.3-2f80ed)
![Platform](https://img.shields.io/badge/平台-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/语言-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/许可证-AGPL--3.0--or--later-A42E2B)

**简体中文** · [English](readme/README.en.md)

</div>

<br>

Alcor 是基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 制作的功能拓展版任务管理器，采用 **Rust + Windows NT 原生接口与 GPUI / DirectComposition 渲染** 构建。在低系统资源占用的基础上，重点拓展了自由拼装桌面监控、双引擎游戏帧率、硬件即时回放、智能电源与续航策略、混合架构核心绑定等能力。

<p align="center">
  <img src="docs/images/processes-light.png" width="840" alt="Alcor 主界面 — 进程与系统监控">
</p>

## ✨ 核心功能

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/images/desk-designer-light.png" width="390" alt="Alcor 桌面监控自由拼装面板">
<br><br>
<b>自由拼装桌面监控与预设</b><br>
内置可视化网格拼装面板，支持分组数字、全指标实时曲线与大数字磁贴任意拖拽、缩放并磁吸拼接，可保存多套预设并按游戏自动切换。
</td>
<td width="50%" valign="top">
<img src="docs/images/desktop-hud.png" width="390" alt="Alcor 桌面悬浮监控与双引擎帧率">
<br><br>
<b>桌面悬浮监控与双引擎游戏帧率</b><br>
覆盖 CPU、多显卡、内存、磁盘、网络、电池功率与游戏帧率。默认仅在游戏时采集，内置免注入 <b>ETW</b> 兼容反作弊，亦支持接入 <b>RTSS</b>。
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/images/components-replay-light.png" width="390" alt="硬件级即时回放">
<br><br>
<b>硬件级即时回放</b><br>
原生调用 NVIDIA NVENC / AMD AMF / Intel QSV 硬件编码，可自由调节回放视频质量，并支持按游戏自动启停。
</td>
<td width="50%" valign="top">
<img src="docs/images/components-screenshot-light.png" width="390" alt="零后台占用快捷截图">
<br><br>
<b>零后台占用快捷截图（支持 HDR）</b><br>
平时无后台常驻资源开销，按下快捷键即时截取无损 PNG 原图，支持原生 16-bit HDR 截图与剪贴板写入。
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/images/components-media-light.png" width="390" alt="任务栏媒体组件与锁定键浮窗">
<br><br>
<b>任务栏监控、媒体组件与锁定键浮窗</b><br>
集成任务栏原生硬件与电池读数、媒体控制组件（参考 <a href="https://github.com/unchihugo/FluentFlyout">FluentFlyout</a>），同步提供 Caps / Num / Scroll Lock 状态浮窗。
</td>
<td width="50%" valign="top">
<img src="docs/images/settings-power-light.png" width="390" alt="智能电源与续航策略">
<br><br>
<b>智能电源与续航策略</b><br>
自动识别外接电源与电池供电调节自身运行策略，支持按游戏自动切换电源计划与离电高耗电进程提醒，兼顾体验与续航。
</td>
</tr>
</table>

<details>
<summary>查看更多浅色界面截图（分核性能 / 桌面监控预设 / 系统概况 / 设置）</summary>
<br>
<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/performance-light.png" width="390" alt="Alcor 浅色主题 — 分核性能监控">
<br><sub>浅色主题 · 性能页与分核曲线</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/components-desktop-light.png" width="390" alt="Alcor 浅色主题 — 桌面监控预设与画布配置">
<br><sub>浅色主题 · 桌面监控预设与画布配置</sub>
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
</details>

### 更多特性

<table>
<tr>
<td width="33%" valign="top"><b>全硬件监控底座（继承自 <a href="https://github.com/Ray-lea/Argus">Argus</a>）</b><br>完整保留原生进程管理、分核性能曲线、服务、启动项、网络连接与任务栏监控，多显卡按系统任务管理器顺序独立展示。</td>
<td width="33%" valign="top"><b>混合架构核心绑定与进程规则</b><br>支持按进程规则自动设置优先级、效率模式及性能核 / 能效核 / 低功耗核绑定，自动保护系统关键进程。</td>
<td width="33%" valign="top"><b>交互细节与防冲突护栏</b><br>快捷键支持自动检测重复与系统占用，全屏游戏兼容全局快捷键，浮窗与任务栏组件智能避让系统弹窗与任务栏图标。</td>
</tr>
<tr>
<td width="33%" valign="top"><b>硬件概况与日志入口</b><br>在「系统」页按需查看主板、处理器、内存、显卡、电池健康度、显示器与存储规格并一键复制，集成常用 Windows 系统日志目录快捷入口。</td>
<td width="33%" valign="top"><b>本地数据开放与一键迁移</b><br>可选向本机其他软件或副屏工具开放实时硬件与帧率数据，并支持一键导出与导入全部设置、规则与预设。</td>
<td width="33%" valign="top"><b>绿色便携与一键更新</b><br>免安装解压即用，配置、日志与缓存集中保存在程序目录内，支持应用内一键更新，并附带一键彻底卸载脚本。</td>
</tr>
</table>

## 🎨 浅色与深色主题预览

Alcor 支持跟随系统、浅色与深色主题实时切换（上方展示浅色模式，下方展示深色模式下的进程、分核性能、自由拼装面板与电源设置页面）：

<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/processes.png" width="390" alt="Alcor 深色主题 — 进程管理">
<br><sub>深色主题 · 进程管理与实时概览</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/performance.png" width="390" alt="Alcor 深色主题 — 分核性能监控">
<br><sub>深色主题 · 性能页与分核曲线</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/desk-designer.png" width="390" alt="Alcor 深色主题 — 桌面监控自由拼装面板">
<br><sub>深色主题 · 桌面监控自由拼装面板</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/settings-power.png" width="390" alt="Alcor 深色主题 — 电源与续航设置">
<br><sub>深色主题 · 电源与续航策略</sub>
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
> 内核温度/功耗采集、免注入帧率监测以及可选的 RTSS 帧率接入均可在「设置 → 权限与系统」中按需开启。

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
| 轮换桌面监控预设 | 未绑定（可在组件设置绑定） |
| 快捷截图（保存全屏 PNG） | <kbd>Ctrl</kbd>+<kbd>F9</kbd> |
| 开启 / 关闭即时回放 | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F10</kbd> |
| 保存即时回放片段 | <kbd>Ctrl</kbd>+<kbd>F10</kbd> |
| 拼装面板撤销上一步 | <kbd>Ctrl</kbd>+<kbd>Z</kbd> |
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

Alcor 基于 [Argus](https://github.com/Ray-lea/Argus) 构建，融入 [FluentFlyout](https://github.com/unchihugo/FluentFlyout) 组件设计与原生浮窗交互，并采用以下开源项目：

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
