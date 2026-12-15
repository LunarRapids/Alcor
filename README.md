<div align="center">

<img src="resources/logo.svg" width="112" height="112" alt="Alcor 标志">

# Alcor

**轻量、低功耗的 Windows 原生系统监控、自由拼装性能浮窗、即时回放与快捷截图工具**

![Version](https://img.shields.io/badge/版本-v1.0.2-2f80ed)
![Platform](https://img.shields.io/badge/平台-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/语言-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/许可证-AGPL--3.0--or--later-A42E2B)

**简体中文** · [English](readme/README.en.md)

</div>

<br>

Alcor 基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 重构，并参考 [FluentFlyout](https://github.com/unchihugo/FluentFlyout) 的任务栏交互设计，全部采用 **Rust + Windows NT 原生接口与 GPUI / DirectComposition 渲染** 构建。集原生进程与全硬件监控、自由拼装桌面浮窗、双引擎游戏帧率监测、三厂商硬件即时回放、零后台占用快捷截图与插电/离电智能电源策略于一体，兼顾流畅观感与长效续航。

<p align="center">
  <img src="docs/images/processes.png" width="840" alt="Alcor 主界面 — 进程与系统监控">
</p>

## ✨ 核心功能

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/images/desk-designer.png" width="390" alt="Alcor 桌面监控自由拼装面板">
<br><br>
<b>自由拼装桌面监控画布</b><br>
内置可视化网格拼装面板，支持分组数字（1–4 列自由切换）、全指标实时曲线与大数字磁贴任意拖拽、缩放与磁吸避让；画布支持四向扩展与 30 步撤销（<code>Ctrl+Z</code>），并可精细调节字号缩放（65%–180%）、模块间距与纯透明文字阴影。
</td>
<td width="50%" valign="top">
<img src="docs/images/desktop-hud.png" width="390" alt="Alcor 桌面悬浮监控与双引擎帧率">
<br><br>
<b>桌面悬浮监控与双引擎游戏帧率</b><br>
覆盖 CPU、多显卡、内存、磁盘、网络、系统与游戏帧率，支持毛玻璃或纯透明外观、鼠标穿透与锁定位置。内置免注入 <b>ETW</b> 帧率与 <b>1% Low</b> 采集，兼容反作弊；亦支持按需静默接入 <b>RTSS</b> 获取帧时间、<b>0.1% Low</b> 与图形 API，未接管游戏时自动无缝回退至原生引擎。
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/images/components-replay.png" width="390" alt="三厂商硬件级即时回放">
<br><br>
<b>三厂商硬件级即时回放</b><br>
原生调用 NVIDIA NVENC / AMD AMF / Intel QSV 硬件编码（优先 AV1，自动回落 HEVC / H.264），支持原生分辨率、高帧率、自适应码率、自动 SDR 色彩映射或原生 10-bit HDR、麦克风混音、内存/硬盘智能缓冲与按应用自动分文件夹保存。
</td>
<td width="50%" valign="top">
<img src="docs/images/components-screenshot.png" width="390" alt="零后台占用快捷截图">
<br><br>
<b>零后台占用快捷截图（支持 HDR）</b><br>
平时无后台常驻资源开销，按下快捷键（默认 <code>Ctrl+F9</code>）即时截取无损 PNG 原图；支持鼠标所在屏、主屏幕或指定显示器、竖屏自动纠偏、原生 16-bit HDR 截图与剪贴板写入、按应用分目录整理及自定义保存提示条。
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/images/components-media.png" width="390" alt="任务栏媒体组件与锁定键浮窗">
<br><br>
<b>任务栏监控、媒体组件与锁定键浮窗</b><br>
集成任务栏原生硬件读数与媒体控制组件（参考 <a href="https://github.com/unchihugo/FluentFlyout">FluentFlyout</a>），支持曲目滚动、进度条拖拽与自定义点击/悬停交互；同步提供 Caps / Num / Scroll Lock 状态浮窗，可统一自定义提示位置与停留时长。
</td>
<td width="50%" valign="top">
<img src="docs/images/settings-power.png" width="390" alt="插电与离电智能电源策略">
<br><br>
<b>插电 / 离电智能电源与续航策略</b><br>
自动识别外接电源与电池供电（亦可手动固定策略）：离电时自动放缓后台与硬件采样、休眠闲置帧率监控与按需启动的 RTSS、将界面与浮窗动画平稳限帧至 60 FPS，并可自定义即时回放的离电处理方式，兼顾体验与续航。
</td>
</tr>
</table>

<details>
<summary>查看更多深色界面截图（分核性能监控 / 桌面监控配置）</summary>
<br>
<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/performance.png" width="390" alt="全硬件性能与分核曲线">
<br><sub>全硬件性能监控与分核曲线</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/components-desktop.png" width="390" alt="桌面监控组件配置与拖拽排序">
<br><sub>桌面监控画布配置、缩放与实时顺序预览</sub>
</td>
</tr>
</table>
</details>

### 更多特性

<table>
<tr>
<td width="33%" valign="top"><b>全硬件监控底座（继承自 <a href="https://github.com/Ray-lea/Argus">Argus</a>）</b><br>完整保留原生进程管理、分核性能曲线、服务、启动项、网络连接与任务栏监控，多显卡、多磁盘与多网卡均可按设备独立勾选与拖拽排序。</td>
<td width="33%" valign="top"><b>多屏与旋转屏适配</b><br>回放与截图均原生适配竖屏、旋转屏与宽屏比例；切换主显示器时自动切换录制目标并收起桌面浮窗，连续保存回放自动从上次切点续录。</td>
<td width="33%" valign="top"><b>交互细节与防冲突护栏</b><br>快捷键支持自动检测重复与系统占用；全屏游戏兼容全局快捷键，浮窗与任务栏组件智能避让系统弹窗与任务栏图标。</td>
</tr>
<tr>
<td width="33%" valign="top"><b>硬件概况与日志入口</b><br>在「系统」页按需查看主板、处理器、内存、显卡、显示器与存储规格并一键复制，集成常用 Windows 系统日志目录快捷入口。</td>
<td width="33%" valign="top"><b>中英双语与首次引导</b><br>完整支持简体中文与英文界面，初次启动提供权限、内核传感器、RTSS 接入与核心特色功能分步引导，开箱即可完成常用配置。</td>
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
